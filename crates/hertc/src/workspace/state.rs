//! 结构文档：读取、冲突重放、收敛与两阶段关闭。

use hertc_engine::document::{self, Documents};
use hertc_engine::terminal::Terminals;
use hc_proto::client::CallError;
use hc_proto::events::event_kind;
use hc_proto::jsonrpc::error_kind;

use crate::workspace::adopt::AppStructure;
use crate::workspace::close;
use crate::workspace::model::Workspace;
use crate::workspace::ops::{OpError, Target};
use crate::workspace::sync::{self, SharedOpKind};

/// 结构文档名。
pub const DOC: &str = "hertc.state";

/// 改名前的结构文档名；只在 `hertc.state` 还没有内容时读一次。
pub const LEGACY_DOC: &str = "herdrtui.state";

/// 结构文档从旧名字迁移到新名字时状态行显示的一次性提示。
pub const MIGRATION_NOTE: &str = "结构文档已从 herdrtui.state 迁移到 hertc.state";

/// `herdr-app` 结构文档名：app 拥有的 space/tab/pane 与布局的只读来源。
pub const APP_DOC: &str = "herdr-app";

/// 冲突时「重读 → 重放 → 重试」的上限。
const MAX_ATTEMPTS: u32 = 8;

/// 结构持久化失败。
#[derive(Debug)]
pub enum Error {
    /// 文档调用失败。
    Document(document::Error),
    /// 结构操作失败。
    Op(OpError),
    /// 读取终端身份失败。
    Terminal(CallError),
    /// worktree 的归属查询或操作失败。
    Worktree { space: String, reason: String },
    /// 文档内容不是合法的结构。
    Json(serde_json::Error),
    /// 冲突重试达到上限。
    Conflict,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Document(error) => write!(f, "结构文档：{error}"),
            Error::Op(error) => write!(f, "结构操作：{error}"),
            Error::Terminal(error) => write!(f, "读取终端身份：{error}"),
            Error::Worktree { space, reason } => write!(f, "{space} 的 worktree：{reason}"),
            Error::Json(error) => write!(f, "结构内容无效：{error}"),
            Error::Conflict => write!(f, "结构文档冲突重试超限"),
        }
    }
}

impl From<OpError> for Error {
    fn from(error: OpError) -> Self {
        Error::Op(error)
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Document(error) => Some(error),
            Error::Op(error) => Some(error),
            Error::Terminal(error) => Some(error),
            Error::Json(error) => Some(error),
            Error::Worktree { .. } | Error::Conflict => None,
        }
    }
}

pub use close::CloseError;

/// 结构文档（含改名前的旧文档）里是否还没有任何结构。
pub async fn is_empty(docs: &Documents<'_>) -> Result<bool, CallError> {
    if !docs.read(DOC).await?.value.is_null() {
        return Ok(false);
    }
    Ok(docs.read(LEGACY_DOC).await?.value.is_null())
}

/// 内存结构与当前文档版本。
pub struct State {
    workspace: Workspace,
    version: u64,
    /// 本次读取是否把旧文档迁移到了 `DOC`。
    migrated: bool,
}

enum Write {
    Always,
    IfChanged,
    Skip,
}

impl State {
    pub(crate) fn from_doc(doc: &hc_proto::doc::DocGetResult) -> Result<Option<Self>, Error> {
        let Some(workspace) = workspace_from_doc(doc)? else { return Ok(None) };
        Ok(Some(Self { workspace, version: doc.version, migrated: false }))
    }

    /// 读取结构文档；`DOC` 为空而旧文档有内容时把旧内容写进 `DOC`。
    /// 两者都为空时用默认结构（版本 0）。
    pub async fn load(docs: &Documents<'_>, default_terminal: &str) -> Result<State, Error> {
        Self::load_with(docs, &Workspace::with_terminal(default_terminal)).await
    }

    /// 读取结构文档；两者都为空时用给定的默认结构（版本 0）。
    pub async fn load_with(docs: &Documents<'_>, default: &Workspace) -> Result<State, Error> {
        for _ in 0..MAX_ATTEMPTS {
            let doc = docs
                .read(DOC)
                .await
                .map_err(|error| Error::Document(document::Error::Call(error)))?;
            if let Some(state) = Self::from_doc(&doc)? {
                return Ok(state);
            }
            let legacy = docs
                .read(LEGACY_DOC)
                .await
                .map_err(|error| Error::Document(document::Error::Call(error)))?;
            let Some(workspace) = workspace_from_doc(&legacy)? else {
                return Ok(State {
                    workspace: default.clone(),
                    version: doc.version,
                    migrated: false,
                });
            };
            match docs.write(DOC, legacy.value, doc.version).await {
                Ok(written) => {
                    return Ok(State {
                        workspace,
                        version: written.version,
                        migrated: true,
                    });
                }
                Err(error) if error.is_kind(error_kind::CONFLICT) => continue,
                Err(error) => return Err(Error::Document(document::Error::Call(error))),
            }
        }
        Err(Error::Conflict)
    }

    /// 本次读取是否把旧文档迁移到了 `DOC`。
    pub fn migrated(&self) -> bool {
        self.migrated
    }

    /// 当前结构。
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// 本地瞬态修改；不写文档。
    pub fn workspace_mut(&mut self) -> &mut Workspace {
        &mut self.workspace
    }

    /// 最近一次成功读取或写入的版本。
    pub fn version(&self) -> u64 {
        self.version
    }

    /// 读 → 重放 → 写。冲突时重读最新内容并重新应用 `change`；
    /// `change` 必须是可重放的幂等变换。
    pub async fn mutate<F, T>(&mut self, docs: &Documents<'_>, change: F) -> Result<T, Error>
    where
        F: Fn(&mut Workspace) -> Result<T, OpError>,
    {
        self.replay(docs, true, async |workspace, local| {
            preserve_focus(workspace, local);
            Ok((change(workspace)?, Write::Always))
        })
        .await
    }

    /// 读取最新结构并重放。`change` 报告无变化时只更新内存快照与版本。
    ///
    /// 前置条件：`change` 只在真正改动结构时返回 `true`。
    pub async fn mutate_if_changed<F>(
        &mut self,
        docs: &Documents<'_>,
        change: F,
    ) -> Result<bool, Error>
    where
        F: Fn(&mut Workspace) -> Result<bool, OpError>,
    {
        self.replay(docs, true, async |workspace, local| {
            preserve_focus(workspace, local);
            let changed = change(workspace)?;
            let write = if changed { Write::Always } else { Write::Skip };
            Ok((changed, write))
        })
        .await
    }

    /// 捕获 pane 的父级、终端地址与当前可取得的创建时间。
    pub async fn pane_target(
        &self,
        terminals: &Terminals<'_>,
        space: &str,
        tab: &str,
        pane: &str,
    ) -> Result<Target, Error> {
        let mut target = Target::pane(&self.workspace, space, tab, pane)?;
        capture_terminal(terminals, &mut target).await?;
        Ok(target)
    }

    /// 每次 CAS 尝试都根据最新文档和终端记录复核捕获的目标。
    pub async fn mutate_targets<F, T>(
        &mut self,
        docs: &Documents<'_>,
        terminals: &Terminals<'_>,
        targets: &[Target],
        change: F,
    ) -> Result<T, Error>
    where
        F: Fn(&mut Workspace) -> Result<T, OpError>,
    {
        self.mutate_checked(docs, async |workspace| {
            for target in targets {
                target.validate(workspace)?;
                verify_terminal(terminals, target).await?;
            }
            Ok(change(workspace)?)
        })
        .await
    }

    /// 以本轮读取的文档为准完成异步复核，再提交结构。
    pub(crate) async fn mutate_checked<F, T>(
        &mut self,
        docs: &Documents<'_>,
        change: F,
    ) -> Result<T, Error>
    where
        F: AsyncFn(&mut Workspace) -> Result<T, Error>,
    {
        self.replay(docs, true, async |workspace, local| {
            preserve_focus(workspace, local);
            let before = workspace.clone();
            let result = change(workspace).await?;
            let write = if *workspace == before { Write::Skip } else { Write::Always };
            Ok((result, write))
        })
        .await
    }

    async fn replay<F, T>(
        &mut self,
        docs: &Documents<'_>,
        record: bool,
        change: F,
    ) -> Result<T, Error>
    where
        F: AsyncFn(&mut Workspace, &Workspace) -> Result<(T, Write), Error>,
    {
        for _ in 0..MAX_ATTEMPTS {
            let doc = docs
                .read(DOC)
                .await
                .map_err(|error| Error::Document(document::Error::Call(error)))?;
            let mut workspace = workspace_from_doc(&doc)?.unwrap_or_else(|| self.workspace.clone());
            let before_change = workspace.clone();
            let (result, write) = change(&mut workspace, &self.workspace).await?;
            if record {
                sync::record_local_changes(&mut workspace, &before_change);
            }
            if matches!(write, Write::Skip) {
                self.workspace = workspace;
                self.version = doc.version;
                return Ok(result);
            }
            let value = serde_json::to_value(&workspace).map_err(Error::Json)?;
            if matches!(write, Write::IfChanged) && value == doc.value {
                self.workspace = workspace;
                self.version = doc.version;
                return Ok(result);
            }
            match docs.write(DOC, value, doc.version).await {
                Ok(written) => {
                    self.workspace = workspace;
                    self.version = written.version;
                    return Ok(result);
                }
                Err(error) if error.is_kind(error_kind::CONFLICT) => continue,
                Err(error) => return Err(Error::Document(document::Error::Call(error))),
            }
        }
        Err(Error::Conflict)
    }

    /// 合并共享结构与本地待同步操作，保留有效的本地焦点。
    pub async fn adopt(
        &mut self,
        docs: &Documents<'_>,
        structure: &AppStructure,
    ) -> Result<(), Error> {
        let memory = self.workspace.clone();
        self.replay(docs, false, async |workspace, _| {
            if let Some(version) = structure.live.version {
                if workspace.shared_version.is_some_and(|last| version < last) {
                    return Ok(((), Write::Skip));
                }
                workspace.shared_version = Some(version);
            }
            let mut addresses = std::collections::BTreeSet::new();
            for space in structure.spaces.iter().chain(&workspace.spaces) {
                for tab in &space.tabs {
                    let mut panes = Vec::new();
                    tab.tree.panes(&mut panes);
                    addresses.extend(panes.into_iter().map(|(_, terminal)| terminal));
                }
            }
            if workspace.pending_shared.is_empty() && workspace.pending_close.is_empty() {
                workspace.shared_created.retain(|terminal, _| addresses.contains(terminal.as_str()));
            }
            for address in addresses {
                if let Some(created) = structure.live.created.get(address) {
                    workspace.shared_created.entry(address.to_owned()).or_insert(*created);
                }
            }
            workspace.shared_names.clear();
            for (space, named) in structure.spaces.iter().zip(&structure.named) {
                workspace.shared_names.insert(
                    space.id.clone(),
                    if *named {
                        space.label.clone()
                    } else {
                        String::new()
                    },
                );
                for tab in &space.tabs {
                    workspace.shared_names.insert(
                        tab.id.clone(),
                        if tab.custom_label {
                            tab.label.clone()
                        } else {
                            String::new()
                        },
                    );
                }
            }
            sync::migrate_pending(workspace, structure);
            if structure.live.version != Some(0)
                && let Some(applied) = structure.apply(workspace) {
                *workspace = applied;
            }
            sync::overlay_pending(workspace);
            workspace.queue_where(&structure.live.where_updates);
            workspace.prune_adoptions();
            Ok(((), Write::IfChanged))
        })
        .await?;
        preserve_focus(&mut self.workspace, &memory);
        Ok(())
    }

    /// 追加一条或多条待同步操作；不改变本地结构。
    pub async fn enqueue_ops(
        &mut self,
        docs: &Documents<'_>,
        kinds: Vec<SharedOpKind>,
    ) -> Result<(), Error> {
        self.mutate_checked(docs, async |workspace| {
            for kind in kinds.iter().cloned() {
                workspace.push_shared_op(kind);
            }
            Ok(())
        })
        .await
    }

    /// 重读共享文档，使用最新结构与仍有效的本地焦点。
    pub async fn reload(&mut self, docs: &Documents<'_>) -> Result<(), Error> {
        let doc = docs
            .read(DOC)
            .await
            .map_err(|error| Error::Document(document::Error::Call(error)))?;
        self.apply_doc(&doc)
    }

    pub(crate) fn apply_doc(&mut self, doc: &hc_proto::doc::DocGetResult) -> Result<(), Error> {
        if let Some(workspace) = workspace_from_doc(doc)? {
            self.merge(workspace);
        }
        self.version = doc.version;
        Ok(())
    }

    /// 用外部结构收敛，同时保留仍引用同一终端的本地焦点。
    pub fn merge(&mut self, mut incoming: Workspace) {
        sync::overlay_pending(&mut incoming);
        preserve_focus(&mut incoming, &self.workspace);
        self.workspace = incoming;
    }

    /// 恢复仍指向相同 pane 和终端地址的本地焦点。
    pub(crate) fn preserve_focus_from(&mut self, previous: &State) {
        preserve_focus(&mut self.workspace, &previous.workspace);
    }
}

pub(crate) fn workspace_from_doc(doc: &hc_proto::doc::DocGetResult) -> Result<Option<Workspace>, Error> {
    if doc.value.is_null() {
        return Ok(None);
    }
    let mut workspace: Workspace = serde::Deserialize::deserialize(&doc.value).map_err(Error::Json)?;
    for space in &mut workspace.spaces {
        for tab in &mut space.tabs {
            tab.set_order(tab.order);
        }
    }
    Ok(Some(workspace))
}

pub(super) async fn capture_terminal(terminals: &Terminals<'_>, target: &mut Target) -> Result<(), Error> {
    if let Target::Pane { pane, terminal, created_ms, .. } = target
        && created_ms.is_none()
    {
        match terminals.get(terminal).await {
            Ok(record) if record.address == *terminal => *created_ms = Some(record.created_ms),
            Ok(_) => return Err(OpError::TargetChanged(pane.clone()).into()),
            Err(error) if error.is_not_found() => {}
            Err(error) => return Err(Error::Terminal(error)),
        }
    }
    Ok(())
}

async fn verify_terminal(terminals: &Terminals<'_>, target: &Target) -> Result<(), Error> {
    let Target::Pane { pane, terminal, created_ms: Some(created_ms), .. } = target else {
        return Ok(());
    };
    match terminals.get(terminal).await {
        Ok(record) if record.address == *terminal && record.created_ms == *created_ms => Ok(()),
        Err(error) if !error.is_not_found() => Err(Error::Terminal(error)),
        _ => Err(OpError::TargetChanged(pane.clone()).into()),
    }
}

fn preserve_focus(workspace: &mut Workspace, local: &Workspace) {
    // 临时 pane 的焦点与 zoom 一起服从 doc，所有实例按同一状态恢复。
    for space in &mut workspace.spaces {
        for tab in &mut space.tabs {
            if let Some(previous) = local.tab(&space.id, &tab.id)
                && ![&*tab, previous].into_iter().any(|candidate| {
                    candidate.tree.leaf(&candidate.focus).is_some_and(|leaf| leaf.overlay.is_some())
                })
            {
                tab.preserve_focus(previous);
            }
        }
    }
}

/// 只从结构里移除 pane：终端已经结束，不再调用终端接口。
pub async fn forget_pane(
    docs: &Documents<'_>,
    state: &mut State,
    space: &str,
    tab: &str,
    pane: &str,
    terminal: &str,
) -> Result<bool, Error> {
    let target = Target::Pane {
        space: space.to_string(),
        tab: tab.to_string(),
        pane: pane.to_string(),
        terminal: terminal.to_string(),
        created_ms: None,
    };
    state
        .mutate_if_changed(docs, |workspace| {
            if target.validate(workspace).is_err()
                || workspace.pending_worktree_remove.iter().any(|removal| removal.protects(pane, terminal))
            {
                return Ok(false);
            }
            workspace.close_pane(space, tab, pane)?;
            workspace.prune_adoptions();
            Ok(true)
        })
        .await
}

/// 关闭指定 pane，并按终止结果恢复仍有效的引用。
pub async fn close_pane(
    terminals: &Terminals<'_>,
    docs: &Documents<'_>,
    state: &mut State,
    space: &str,
    tab: &str,
    pane: &str,
) -> Result<(), CloseError> {
    let target = Target::pane(state.workspace(), space, tab, pane)
        .map_err(|error| CloseError::State(error.into()))?;
    let request = close::capture(state.workspace(), terminals, target)
        .await
        .map_err(CloseError::State)?;
    close::execute(state, docs, terminals, &request).await
}

/// 文档事件是否指向结构文档。
pub fn is_state_doc(event: &hc_proto::events::EventParams) -> bool {
    event.kind == event_kind::DOC
        && event
            .data
            .get("name")
            .and_then(serde_json::Value::as_str)
            == Some(DOC)
}

/// 文档事件是否指向 `herdr-app` 结构文档。
pub fn is_app_doc(event: &hc_proto::events::EventParams) -> bool {
    event.kind == event_kind::DOC
        && event
            .data
            .get("name")
            .and_then(serde_json::Value::as_str)
            == Some(APP_DOC)
}
