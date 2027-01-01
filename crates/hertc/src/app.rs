//! 应用编排：结构状态与 core 终端保持一致的唯一边界。

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use hertc_engine::document::{self, Documents};
use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;
use hc_proto::client::CallError;
use hc_proto::terminal::{InitialSize, RunParams};

use crate::git::probe;
use crate::integration::config::{self, InstallError};
use crate::integration::targets::{self, Availability, Environment, StatusInput, TargetPaths};
use crate::integration::{Status, Target};
use crate::overlay::integration::Row;
use crate::workspace::adopt::{
    self, is_app_space_id, is_app_tab_id, new_app_space_id, new_app_tab_id,
};
use crate::workspace::close::{self, CloseError, CloseRequest};
use crate::workspace::model::{Dir, Nav, PaneEntry, Rect, Workspace};
use crate::workspace::naming;
use crate::workspace::ops::{DropTarget, OpError, Target as StructureTarget};
use crate::workspace::state::{self, State};
use crate::workspace::sync::{self, SharedOp, SharedOpKind};
use crate::workspace::worktree;
use crate::worktree::model::WorktreeSpaceMembership;

/// 编排失败。
#[derive(Debug)]
pub enum Error {
    /// 结构文档调用失败。
    Document(document::Error),
    /// 终端调用失败。
    Terminal(CallError),
    /// 结构持久化失败。
    State(state::Error),
    /// 结构操作失败。
    Workspace(OpError),
    /// 分屏提交失败后，core 未能清理已启动的终端。
    SplitCleanup {
        source: state::Error,
        terminal: String,
        cleanup: CallError,
    },
    /// 打开 checkout 时另一个实例已写入结构，或持久化失败后清理终端失败。
    WorktreeCleanup {
        source: Option<state::Error>,
        terminal: String,
        cleanup: CallError,
    },
    /// 关闭结构失败，可能还需报告焦点恢复结果。
    Close {
        source: CloseError,
        focus: Option<Box<Error>>,
    },
    /// 结构里没有可用的 space 或 tab。
    Empty,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Document(error) => write!(f, "结构文档：{error}"),
            Error::Terminal(error) => write!(f, "终端：{error}"),
            Error::State(error) => write!(f, "结构：{error}"),
            Error::Workspace(error) => write!(f, "结构操作：{error}"),
            Error::SplitCleanup { source, terminal, cleanup } => {
                write!(f, "结构：{source}。终端 {terminal} 清理失败：{cleanup}")
            }
            Error::WorktreeCleanup { source, terminal, cleanup } => {
                if let Some(source) = source {
                    write!(f, "结构：{source}。")?;
                }
                write!(f, "终端 {terminal} 清理失败：{cleanup}")
            }
            Error::Close { source, focus } => {
                write!(f, "关闭失败：{source}")?;
                if let Some(error) = focus {
                    write!(f, "焦点恢复失败：{error}")?;
                }
                Ok(())
            }
            Error::Empty => write!(f, "结构里没有可用的 space 或 tab"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Document(error) => Some(error),
            Error::Terminal(error) => Some(error),
            Error::State(error) => Some(error),
            Error::Workspace(error) => Some(error),
            Error::SplitCleanup { source, .. } => Some(source),
            Error::WorktreeCleanup { source, cleanup, .. } => {
                Some(source.as_ref().map_or(cleanup as &dyn std::error::Error, |source| source))
            }
            Error::Close { source, .. } => Some(source),
            Error::Empty => None,
        }
    }
}

/// 一次 TUI 运行的结构与终端边界。
pub struct App<'a> {
    terminals: Terminals<'a>,
    docs: Documents<'a>,
    state: State,
    space: String,
    tab: String,
    /// 每个 space 上次停留的 tab；切回该 space 时恢复。
    last_tabs: BTreeMap<String, String>,
    /// 上一次观察到的焦点目标，用于发现焦点变化。
    observed_focus: Option<FocusTarget>,
    /// 变化前的焦点目标，`last_pane` 跳回用；不进结构文档。
    previous_focus: Option<FocusTarget>,
    /// 拖动结束时请求后台立即提交最终比例。
    sync_flush: bool,
}

/// 一个焦点目标：space、tab 与 pane。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusTarget {
    /// 所属 space。
    pub space: String,
    /// 所属 tab。
    pub tab: String,
    /// pane 标识。
    pub pane: String,
}

impl<'a> App<'a> {
    /// 打开结构：文档为空时先起一个终端并写入初始结构。
    pub async fn open(terminals: Terminals<'a>, docs: Documents<'a>) -> Result<Self, Error> {
        let empty = state::is_empty(&docs)
            .await
            .map_err(|error| Error::Document(document::Error::Call(error)))?;
        let mut adopted = None;
        if empty {
            let doc = docs.read(state::APP_DOC).await
                .map_err(|error| Error::Document(document::Error::Call(error)))?;
            if !doc.value.is_null() && sync::validate_doc(&doc.value).is_ok() {
                let list = terminals.list(false).await.map_err(Error::Terminal)?;
                let mut inventory = adopt::Inventory::from_terminals(&list.terminals);
                inventory.version = Some(doc.version);
                let structure = adopt::read(&doc.value, &inventory);
                if !structure.is_empty() {
                    let mut initial = Workspace::with_terminal("");
                    initial.spaces.clear();
                    let mut state = State::load_with(&docs, &initial).await.map_err(Error::State)?;
                    state.adopt(&docs, &structure).await.map_err(Error::State)?;
                    adopted = Some(state);
                }
            }
        }
        let state = if let Some(state) = adopted {
            state
        } else if empty {
            // 首个 space/tab 也用 app 兼容 id 与标签，app 启动后能接住同一个终端。
            let space = new_app_space_id();
            let tab = new_app_tab_id();
            let created = start(&terminals, None, None, app_labels(&space, &tab, None)).await?;
            let terminal = created.address.clone();
            let mut state = State::load_with(
                &docs,
                &Workspace::with_terminal_in(&terminal, &space, &tab),
            )
            .await
            .map_err(Error::State)?;
            // 首个 space 的 cwd 与名字都取自终端的真实起始目录。
            let label = derive_space_label(&terminals, Some(created.cwd.as_str())).await;
            if let Some(space) = state.workspace_mut().space_mut(&space) {
                space.cwd = Some(created.cwd.clone());
                space.label = label;
            }
            state
                .mutate(&docs, |workspace| {
                    if workspace.space(&space).is_some() {
                        workspace.shared_created.insert(terminal.clone(), created.created_ms);
                        sync::seed_initial(workspace);
                    }
                    Ok(())
                })
                .await
                .map_err(Error::State)?;
            if state.workspace().space(&space).is_none()
                && let Ok(doc) = docs.read(state::APP_DOC).await
                && !sync::SharedView::from_doc(&doc.value).placements().iter().any(|p| p.terminal == terminal)
                && let Ok(record) = terminals.get(&terminal).await
                && record.created_ms == created.created_ms && record.address == terminal
                && let Err(error) = terminals.kill(&terminal).await
                && !error.is_not_found()
            {
                return Err(Error::Terminal(error));
            }
            state
        } else {
            State::load(&docs, "").await.map_err(Error::State)?
        };
        let mut app = Self::from_state(terminals, docs, state);
        // 文档里一个 space 都没有时补一个，指针落到存在的 space 与 tab 上。
        app.settle().await?;
        Ok(app)
    }

    /// 从目标的结构文档准备实例内导航状态。
    pub fn from_document(
        terminals: Terminals<'a>,
        docs: Documents<'a>,
        doc: &hc_proto::doc::DocGetResult,
    ) -> Result<Self, Error> {
        let state = State::from_doc(doc).map_err(Error::State)?.ok_or(Error::Empty)?;
        let mut app = Self::from_state(terminals, docs, state);
        app.reselect()?;
        Ok(app)
    }

    fn from_state(terminals: Terminals<'a>, docs: Documents<'a>, state: State) -> Self {
        Self {
            terminals,
            docs,
            state,
            space: String::new(),
            tab: String::new(),
            last_tabs: BTreeMap::new(),
            observed_focus: None,
            previous_focus: None,
            sync_flush: false,
        }
    }

    /// 当前结构。
    pub fn workspace(&self) -> &Workspace {
        self.state.workspace()
    }

    /// 本次启动是否把改名前的结构文档迁移到了 `hertc.state`。
    pub fn migrated(&self) -> bool {
        self.state.migrated()
    }

    /// 当前 space。
    pub fn space(&self) -> &str {
        &self.space
    }

    /// 当前 tab。
    pub fn tab(&self) -> &str {
        &self.tab
    }

    /// 当前 tab 的终端地址。
    pub fn terminals_of_tab(&self) -> Vec<String> {
        self.state.workspace().tab_terminals(&self.space, &self.tab)
    }

    /// 在当前聚焦 pane 上分屏；新终端创建失败时不改结构。
    pub async fn split(&mut self, dir: Dir) -> Result<String, Error> {
        let target = self.focused_pane_target().await?;
        self.split_at(&target, dir).await
    }

    /// 在指定 pane 上分屏，沿用该终端的机器与 cwd。
    pub async fn split_at(&mut self, target: &StructureTarget, dir: Dir) -> Result<String, Error> {
        let StructureTarget::Pane { pane, terminal, created_ms, .. } = target else {
            return Err(Error::Workspace(OpError::TargetChanged(target.id().to_string())));
        };
        self.refresh_target(target).await?;
        let record = self.terminals.get(terminal).await.map_err(Error::Terminal)?;
        if record.address != *terminal || created_ms.is_some_and(|created| record.created_ms != created) {
            return Err(Error::Workspace(OpError::TargetChanged(pane.clone())));
        }
        let machine = crate::command::machine_of_terminal(terminal);
        let cwd = record.foreground.as_ref()
            .map(|process| process.cwd.as_str())
            .filter(|cwd| !cwd.is_empty())
            .unwrap_or(&record.cwd);
        self.split_running_at(target, dir, RunParams {
            cwd: Some(cwd.to_string()),
            on: machine,
            rm: true,
            ..RunParams::default()
        }).await
    }

    /// 从已捕获的 pane 在同一机器和 cwd 启动临时 zoom pane。
    pub async fn split_command_at(
        &mut self,
        source: &StructureTarget,
        command: crate::command::Target,
        size: InitialSize,
    ) -> Result<String, Error> {
        self.refresh_target(source).await?;
        self.split_running_at(source, Dir::H, RunParams {
            cwd: command.cwd,
            on: command.machine,
            line: Some(command.line),
            env: command.env,
            size: Some(size),
            rm: true,
            ..RunParams::default()
        }).await
    }

    async fn split_running_at(
        &mut self,
        target: &StructureTarget,
        dir: Dir,
        params: RunParams,
    ) -> Result<String, Error> {
        let StructureTarget::Pane { space, tab, pane, .. } = target else {
            return Err(Error::Workspace(OpError::TargetChanged(target.id().to_string())));
        };
        let overlay = params.line.is_some();
        let mut params = params;
        if !overlay {
            // 普通 split 继承父 space/tab 的归属；临时命令 pane 不带这类标签。
            insert_app_labels(&mut params.labels, space, tab, params.on.as_deref());
        }
        let shared = !params.labels.is_empty();
        let created = self.terminals.run(params).await.map_err(Error::Terminal)?.terminal;
        let terminal = created.address;
        match self
            .state
            .mutate_targets(&self.docs, &self.terminals, std::slice::from_ref(target), |workspace| {
                if shared && !overlay {
                    workspace.shared_created.insert(terminal.clone(), created.created_ms);
                }
                if overlay {
                    workspace.split_overlay_at(space, tab, pane, &terminal)
                } else {
                    workspace.split_at(space, tab, pane, dir, &terminal)
                }
            })
            .await
        {
            Ok(pane) => {
                self.select_tab(tab)?;
                Ok(pane)
            }
            Err(source) => {
                // app 已按标签接住这个终端时不再结束它，否则会把已采纳的对象删掉。
                if shared && self.app_contains_terminal(&terminal).await {
                    return Err(Error::State(source));
                }
                match self.terminals.kill(&terminal).await {
                    Ok(_) => Err(Error::State(source)),
                    Err(error) if error.is_not_found() => Err(Error::State(source)),
                    Err(cleanup) => Err(Error::SplitCleanup { source, terminal, cleanup }),
                }
            }
        }
    }

    /// 在当前 space 新建 tab 并切换过去；`label` 为空时用 tab 序号。
    pub async fn new_tab(&mut self) -> Result<String, Error> {
        self.new_tab_named(None).await
    }

    /// 以指定名字新建 tab；`label` 为空时用 tab 序号。
    pub async fn new_tab_named(&mut self, label: Option<&str>) -> Result<String, Error> {
        let space = self.space.clone();
        self.new_tab_in(&space, label).await
    }

    /// 在指定 space 里新建 tab 并切换过去。
    pub async fn new_tab_in(&mut self, space: &str, label: Option<&str>) -> Result<String, Error> {
        let target = StructureTarget::Space(space.to_string());
        self.new_tab_for(&target, label).await
    }

    /// 在捕获的 space 或 tab 所属的 space 新建 tab。
    pub async fn new_tab_for(&mut self, target: &StructureTarget, label: Option<&str>) -> Result<String, Error> {
        let (StructureTarget::Space(space) | StructureTarget::Tab { space, .. }) = target else {
            return Err(Error::Workspace(OpError::TargetChanged(target.id().to_string())));
        };
        self.refresh_target(target).await?;
        let cwd = self
            .state
            .workspace()
            .space(space)
            .and_then(|space| space.cwd.clone());
        // 新 tab 沿用父 space 的 id，只生成 app 兼容的 tab id；旧本地 space 没有
        // app 归属，保持原有本地 tab id 并且不带标签。
        let app_tab = is_app_space_id(space).then(new_app_tab_id);
        let mut labels = BTreeMap::new();
        if let Some(tab_id) = app_tab.as_deref() {
            insert_app_labels(&mut labels, space, tab_id, None);
        }
        let shared = !labels.is_empty();
        let created = start(&self.terminals, cwd.as_deref(), None, labels).await?;
        let terminal = created.address;
        match self
            .state
            .mutate_targets(&self.docs, &self.terminals, std::slice::from_ref(target), |workspace| {
                if shared {
                    workspace.shared_created.insert(terminal.clone(), created.created_ms);
                }
                let (tab, pane) = workspace.new_tab_named_with_id(
                    space,
                    label,
                    &terminal,
                    app_tab.as_deref(),
                )?;
                Ok((tab, pane))
            })
            .await
        {
            Ok((tab, _)) => {
                self.select_tab(&tab)?;
                Ok(tab)
            }
            Err(error) => {
                if shared && self.app_contains_terminal(&terminal).await {
                    return Err(Error::State(error));
                }
                let _ = self.terminals.kill(&terminal).await;
                Err(Error::State(error))
            }
        }
    }

    /// 新 tab 的默认名：该 space 现有 tab 数加一。
    pub fn next_tab_label(&self) -> String {
        self.next_tab_label_in(&self.space)
    }

    /// 指定 space 里新 tab 的默认名。
    pub fn next_tab_label_in(&self, space: &str) -> String {
        self.workspace()
            .space(space)
            .map(|space| space.next_tab_label())
            .unwrap_or_else(|| "1".to_string())
    }

    /// 切换 tab，并更新所在 space。
    pub fn select_tab(&mut self, tab: &str) -> Result<(), Error> {
        for space in &self.state.workspace().spaces {
            if space.tabs.iter().any(|item| item.id == tab) {
                self.space = space.id.clone();
                self.tab = tab.to_string();
                self.last_tabs.insert(self.space.clone(), self.tab.clone());
                return Ok(());
            }
        }
        Err(Error::Workspace(OpError::TabNotFound(tab.to_string())))
    }

    /// 按序号（‶１ 起）切换当前 space 里的 tab；序号越界时不动。
    pub fn select_tab_index(&mut self, index: usize) -> Result<(), Error> {
        match self.tab_id_at(index).map(str::to_owned) {
            Some(tab) => self.select_tab(&tab),
            None => Ok(()),
        }
    }

    /// 当前 space 中序号从一开始的 tab 标识。
    pub fn tab_id_at(&self, index: usize) -> Option<&str> {
        let space = self.state.workspace().space(&self.space)?;
        space.tabs.get(index.checked_sub(1)?).map(|tab| tab.id.as_str())
    }

    /// 按序号（‶１ 起）切换 space；序号越界时不动。
    pub fn select_space_index(&mut self, index: usize) -> Result<(), Error> {
        match self.space_id_at(index).map(str::to_owned) {
            Some(space) => self.select_space(&space),
            None => Ok(()),
        }
    }

    /// 序号从一开始的 space 标识。
    pub fn space_id_at(&self, index: usize) -> Option<&str> {
        self.state.workspace().spaces.get(index.checked_sub(1)?).map(|space| space.id.as_str())
    }

    /// 切换 space，并回到该 space 上次停留的 tab。
    pub fn select_space(&mut self, space: &str) -> Result<(), Error> {
        let target = self
            .state
            .workspace()
            .space(space)
            .ok_or_else(|| OpError::SpaceNotFound(space.to_string()))
            .map_err(Error::Workspace)?;
        let remembered = self
            .last_tabs
            .get(space)
            .filter(|tab| target.tabs.iter().any(|item| &item.id == *tab))
            .cloned();
        let tab = match remembered.or_else(|| target.tabs.first().map(|tab| tab.id.clone())) {
            Some(tab) => tab,
            None => return Err(Error::Empty),
        };
        self.space = space.to_string();
        self.tab = tab.clone();
        self.last_tabs.insert(self.space.clone(), tab);
        Ok(())
    }

    /// 按顺序切到上一个或下一个 space，两端回绕。
    pub fn cycle_space(&mut self, forward: bool) -> Result<(), Error> {
        let spaces: Vec<String> = self
            .state
            .workspace()
            .spaces
            .iter()
            .map(|space| space.id.clone())
            .collect();
        if spaces.len() < 2 {
            return Ok(());
        }
        let index = spaces
            .iter()
            .position(|space| *space == self.space)
            .unwrap_or(0);
        let next = if forward {
            (index + 1) % spaces.len()
        } else {
            (index + spaces.len() - 1) % spaces.len()
        };
        self.select_space(&spaces[next])
    }

    /// 把当前 tab 前后移动一位，两端回绕；只有一项时不动。
    pub async fn move_tab(&mut self, forward: bool) -> Result<(), Error> {
        let space = self.space.clone();
        let tab = self.tab.clone();
        let target = self.tab_target();
        self.state
            .mutate_targets(&self.docs, &self.terminals, &[target], |workspace| {
                workspace.move_tab_by(&space, &tab, forward)
            })
            .await
            .map_err(Error::State)
    }

    /// 按拖动时的同级目标移动 tab，CAS 重试时按最新顺序换算位置。
    pub async fn move_tab_to(
        &mut self,
        space: &str,
        tab: &str,
        drop: &DropTarget,
    ) -> Result<(), Error> {
        let target = StructureTarget::Tab {
            space: space.to_string(),
            tab: tab.to_string(),
        };
        self.state
            .mutate_targets(&self.docs, &self.terminals, &[target], |workspace| {
                let parent = workspace
                    .space(space)
                    .ok_or_else(|| OpError::SpaceNotFound(space.to_string()))?;
                let to = drop.destination(parent.tabs.iter().map(|item| item.id.as_str()), tab)?;
                workspace.move_tab(space, tab, to)
            })
            .await
            .map(|_| ())
            .map_err(Error::State)
    }

    /// 按拖动时捕获的目标移动 space。
    pub async fn move_spaces_to(&mut self, mut spaces: Vec<String>, drop: &DropTarget) -> Result<(), Error> {
        // 在同一锚点之后逐项插入时反向处理，保持组内次序。整组只提交一次。
        if matches!(drop, DropTarget::After(_) | DropTarget::Start) {
            spaces.reverse();
        }
        let targets: Vec<_> = spaces.iter().cloned().map(StructureTarget::Space).collect();
        self.state
            .mutate_targets(&self.docs, &self.terminals, &targets, |workspace| {
                for space in &spaces {
                    workspace.move_space_to(space, drop)?;
                }
                Ok(())
            })
            .await
            .map(|_| ())
            .map_err(Error::State)
    }

    /// 在 tab 内循环切换 pane。
    pub async fn cycle_pane(&mut self, forward: bool) -> Result<(), Error> {
        let space = self.space.clone();
        let tab = self.tab.clone();
        let target = self.focused_pane_target().await?;
        self.state
            .mutate_targets(&self.docs, &self.terminals, &[target], |workspace| {
                workspace.cycle_focus(&space, &tab, forward)
            })
            .await
            .map_err(Error::State)
            .map(|_| ())
    }

    /// 与 `nav` 方向上相邻的 pane 交换位置；没有邻居时不动。
    pub async fn swap_pane(&mut self, nav: Nav, area: Rect) -> Result<(), Error> {
        let space = self.space.clone();
        let tab = self.tab.clone();
        let target = self.focused_pane_target().await?;
        self.state
            .mutate_targets(&self.docs, &self.terminals, &[target], |workspace| {
                workspace.swap_neighbor(&space, &tab, nav, area)
            })
            .await
            .map_err(Error::State)
    }

    /// 当前 tab 里的 pane，按树序。
    pub fn tab_panes(&self) -> Vec<String> {
        let Some(tab) = self.state.workspace().tab(&self.space, &self.tab) else {
            return Vec::new();
        };
        let mut panes = Vec::new();
        tab.tree.panes(&mut panes);
        panes.into_iter().map(|(pane, _)| pane.to_string()).collect()
    }

    /// 重命名当前 space。
    pub async fn rename_space(&mut self, label: &str) -> Result<(), Error> {
        let space = self.space.clone();
        self.rename_space_at(&space, label).await
    }

    /// 重命名指定 space。
    pub async fn rename_space_at(&mut self, space: &str, label: &str) -> Result<(), Error> {
        let space = space.to_string();
        let label = label.to_string();
        let target = StructureTarget::Space(space.clone());
        self.state
            .mutate_targets(&self.docs, &self.terminals, &[target], |workspace| {
                workspace.rename_space(&space, &label)?;
                if is_app_space_id(&space) {
                    workspace.adoptions.remove(&space);
                }
                Ok(())
            })
            .await
            .map_err(Error::State)
    }

    /// 重命名当前 tab。
    pub async fn rename_tab(&mut self, label: &str) -> Result<(), Error> {
        let space = self.space.clone();
        let tab = self.tab.clone();
        self.rename_tab_at(&space, &tab, label).await
    }

    /// 重命名指定 tab。
    pub async fn rename_tab_at(
        &mut self,
        space: &str,
        tab: &str,
        label: &str,
    ) -> Result<(), Error> {
        let space = space.to_string();
        let tab = tab.to_string();
        let label = label.to_string();
        let target = StructureTarget::Tab { space: space.clone(), tab: tab.clone() };
        self.state
            .mutate_targets(&self.docs, &self.terminals, &[target], |workspace| {
                workspace.rename_tab(&space, &tab, &label)?;
                if is_app_tab_id(&tab) {
                    workspace.adoptions.remove(&tab);
                }
                Ok(())
            })
            .await
            .map_err(Error::State)
    }

    /// 给聚焦 pane 一个标签；空名清除。
    pub async fn rename_pane(&mut self, label: &str) -> Result<(), Error> {
        let Some(pane) = self.focus() else {
            return Err(Error::Empty);
        };
        let space = self.space.clone();
        let tab = self.tab.clone();
        self.rename_pane_at(&space, &tab, &pane, label).await
    }

    /// 给指定 pane 一个标签；空名清除。
    pub async fn rename_pane_at(
        &mut self,
        space: &str,
        tab: &str,
        pane: &str,
        label: &str,
    ) -> Result<(), Error> {
        let target = self.pane_target(space, tab, pane).await?;
        self.rename_pane_target(&target, label).await
    }

    /// 按命名浮层打开时捕获的 pane 身份保存标签。
    pub async fn rename_pane_target(&mut self, target: &StructureTarget, label: &str) -> Result<(), Error> {
        let StructureTarget::Pane { space, tab, pane, .. } = target else {
            return Err(Error::Workspace(OpError::TargetChanged(target.id().to_string())));
        };
        self.state
            .mutate_targets(&self.docs, &self.terminals, std::slice::from_ref(target), |workspace| {
                workspace.set_pane_label(space, tab, pane, label)
            })
            .await
            .map_err(Error::State)
    }

    /// 保存菜单打开时捕获的 pane 的右键透传设置。
    pub async fn set_right_click_passthrough(
        &mut self,
        target: &StructureTarget,
        enabled: bool,
    ) -> Result<(), Error> {
        let StructureTarget::Pane { space, tab, pane, .. } = target else {
            return Err(Error::Workspace(OpError::TargetChanged(target.id().to_string())));
        };
        self.state
            .mutate_targets(&self.docs, &self.terminals, std::slice::from_ref(target), |workspace| {
                workspace.set_right_click_passthrough(space, tab, pane, enabled)
            })
            .await
            .map_err(Error::State)
    }

    /// 当前 space 的 pane 标签；没有标签时为空。
    pub fn focused_pane_label(&self) -> Option<String> {
        let pane = self.focus()?;
        self.state
            .workspace()
            .tab(&self.space, &self.tab)?
            .tree
            .pane_label(&pane)
            .map(str::to_string)
    }

    /// 把当前结构写入文档。
    pub async fn save(&mut self) -> Result<(), Error> {
        self.state
            .mutate(&self.docs, |_| Ok(()))
            .await
            .map_err(Error::State)
    }

    /// 从文档重读结构并收敛；文档为空时保持当前结构。
    pub async fn reload(&mut self) -> Result<(), Error> {
        self.state.reload(&self.docs).await.map_err(Error::State)?;
        self.settle().await
    }

    /// 应用当前连接订阅得到的结构，保留本地已经读写的更新。
    pub async fn reload_snapshot(&mut self, doc: &hc_proto::doc::DocGetResult) -> Result<(), Error> {
        if doc.version <= self.doc_version() {
            return Ok(());
        }
        self.state.apply_doc(doc).map_err(Error::State)?;
        self.settle().await
    }

    /// 以重新连接后的文档恢复结构，保留仍有效的实例内导航位置。
    pub async fn reconnect(&mut self, terminals: Terminals<'a>, docs: Documents<'a>) -> Result<(), Error> {
        let mut refreshed = Self::open(terminals, docs).await?;
        refreshed.state.preserve_focus_from(&self.state);
        refreshed.space.clone_from(&self.space);
        refreshed.tab.clone_from(&self.tab);
        refreshed.last_tabs.clone_from(&self.last_tabs);
        refreshed.settle().await?;
        *self = refreshed;
        Ok(())
    }

    /// Git 查询完成后修正采纳的 folder 和旧文档的 cwd，同时更新自动名称。
    pub async fn apply_space_labels(
        &mut self,
        labels: &BTreeMap<String, String>,
        git: &crate::git::board::GitBoard,
    ) -> Result<bool, Error> {
        let roots: Vec<_> = self.workspace().spaces.iter()
            .filter_map(|space| git.space_root(space).map(|root| (space.clone(), root)))
            .collect();
        if labels.is_empty() && roots.is_empty() {
            return Ok(false);
        }
        self.state
            .mutate_if_changed(&self.docs, |workspace| {
                let mut changed = false;
                for (before, root) in &roots {
                    if let Some(space) = workspace.space_mut(&before.id)
                        && space == before
                    {
                        space.cwd = Some(root.clone());
                        changed = true;
                    }
                }
                Ok(workspace.apply_space_labels(labels) || changed)
            })
            .await
            .map_err(Error::State)
    }

    /// 用 app 结构收敛；返回结构是否变化。当前 space/tab 消失时切到第一个可用项。
    pub async fn adopt(
        &mut self,
        structure: &crate::workspace::adopt::AppStructure,
    ) -> Result<bool, Error> {
        let before = self.state.workspace().clone();
        self.state
            .adopt(&self.docs, structure)
            .await
            .map_err(Error::State)?;
        self.settle().await?;
        Ok(self.state.workspace() != &before)
    }

    /// 拖动或重排释放后请求后台立即提交，不受 100 ms 限频等待。
    pub fn request_sync_flush(&mut self) {
        self.sync_flush = true;
    }

    pub fn take_sync_flush(&mut self) -> bool {
        std::mem::take(&mut self.sync_flush)
    }

    /// 移除后台同步任务已确认的操作（只更新内存，不回写文档）。
    pub fn remove_resolved_shared(&mut self, resolved: &[SharedOp]) -> bool {
        self.state.workspace_mut().remove_resolved_ops(resolved)
    }

    /// 追加待同步的 where 更新；同一 terminal 的未发送项合并为最新值。
    pub async fn enqueue_where(
        &mut self,
        updates: &[(String, String, Option<String>)],
    ) -> Result<(), Error> {
        if updates.is_empty() {
            return Ok(());
        }
        self.state
            .mutate_checked(&self.docs, async |workspace| {
                workspace.queue_where(updates);
                Ok(())
            })
            .await
            .map_err(Error::State)
    }

    /// 追加共享成员清理；已排队的同一 terminal 不重复追加。
    pub async fn enqueue_shared_close(&mut self, terminals: &[String]) -> Result<(), Error> {
        if terminals.is_empty() {
            return Ok(());
        }
        self.state
            .mutate_checked(&self.docs, async |workspace| {
                let already: BTreeSet<String> = workspace
                    .pending_shared
                    .iter()
                    .filter_map(|op| match &op.kind {
                        SharedOpKind::Close { members } => Some(
                            members.iter().map(|m| m.terminal.clone()).collect::<Vec<_>>(),
                        ),
                        _ => None,
                    })
                    .flatten()
                    .collect();
                let fresh: Vec<_> = terminals
                    .iter()
                    .filter(|terminal| !already.contains(*terminal))
                    .map(|terminal| sync::SharedMember::terminal(terminal))
                    .collect();
                if !fresh.is_empty() {
                    workspace.push_shared_op(SharedOpKind::Close { members: fresh });
                }
                Ok(())
            })
            .await
            .map_err(Error::State)
    }

    pub fn pending_sync_fingerprint(&self) -> (u64, usize, usize) {
        self.state.workspace().sync_fingerprint()
    }

    pub fn is_pending_close(&self, terminal: &str) -> bool {
        self.state
            .workspace()
            .pending_close
            .iter()
            .any(|member| member.terminal == terminal)
    }

    pub fn pending_sync_counts(&self) -> (usize, usize) {
        let workspace = self.state.workspace();
        (workspace.pending_doc_ops(), workspace.pending_where_ops())
    }

    /// 当前待同步操作的简要列表，退出超时时报告。
    pub fn pending_sync_summary(&self) -> String {
        let workspace = self.state.workspace();
        workspace
            .pending_shared
            .iter()
            .map(|op| op.kind.summary())
            .collect::<Vec<_>>()
            .join("；")
    }

    /// 当前 tab 的聚焦 pane。
    pub fn focus(&self) -> Option<String> {
        self.state
            .workspace()
            .tab(&self.space, &self.tab)
            .map(|tab| tab.focus.clone())
    }

    /// 当前 tab 里某个 pane 的终端地址。
    pub fn terminal_of(&self, pane: &str) -> Option<String> {
        self.terminal_of_at(&self.space, &self.tab, pane)
    }

    /// 指定 space/tab 里某个 pane 的终端地址。
    fn terminal_of_at(&self, space: &str, tab: &str, pane: &str) -> Option<String> {
        self.workspace().tab(space, tab)?.tree.terminal(pane).map(str::to_string)
    }

    /// 当前 tab 是否 zoom。
    pub fn zoomed(&self) -> bool {
        self.state
            .workspace()
            .tab(&self.space, &self.tab)
            .map(|tab| tab.zoomed)
            .unwrap_or(false)
    }

    /// 当前读到或写入的结构文档版本。
    pub fn doc_version(&self) -> u64 {
        self.state.version()
    }

    /// 把焦点移到指定 pane。
    pub async fn focus_pane(&mut self, pane: &str) -> Result<(), Error> {
        let space = self.space.clone();
        let tab = self.tab.clone();
        self.focus_pane_at(&space, &tab, pane).await
    }

    /// 按 pane 标识聚焦：结构文档写入成功后切换到该 pane 所在的 space 与 tab。
    /// pane 不在结构里时返回 `false`，指针与结构都不动。
    pub async fn focus_pane_anywhere(&mut self, pane: &str) -> Result<bool, Error> {
        let Some((space, tab)) = self.space_tab_of(pane) else {
            return Ok(false);
        };
        self.focus_pane_at(&space, &tab, pane).await?;
        Ok(true)
    }

    /// 按捕获的归属选择导航目标。准备 endpoint 时只更新实例内的位置。
    pub async fn select_target(&mut self, target: &StructureTarget, prepare: bool) -> Result<(), Error> {
        target.validate(self.workspace()).map_err(Error::Workspace)?;
        match target {
            StructureTarget::Space(space) => self.select_space(space),
            StructureTarget::Tab { tab, .. } => self.select_tab(tab),
            StructureTarget::Pane { space, tab, pane, .. } => {
                if prepare {
                    self.state.workspace_mut().focus(space, tab, pane).map_err(Error::Workspace)?;
                } else {
                    self.write_pane_focus(target, space, tab, pane).await?;
                }
                self.select_tab(tab)
            }
        }
    }

    async fn focus_pane_at(&mut self, space: &str, tab: &str, pane: &str) -> Result<(), Error> {
        let target = self.pane_target(space, tab, pane).await?;
        self.write_pane_focus(&target, space, tab, pane).await?;
        self.space = space.to_string();
        self.tab = tab.to_string();
        self.last_tabs.insert(self.space.clone(), self.tab.clone());
        Ok(())
    }

    async fn write_pane_focus(&mut self, target: &StructureTarget, space: &str, tab: &str, pane: &str) -> Result<(), Error> {
        self.state
            .mutate_targets(&self.docs, &self.terminals, std::slice::from_ref(target), |workspace| {
                workspace.focus(space, tab, pane)
            })
            .await
            .map_err(Error::State)
    }

    /// 捕获 pane 操作使用的父级与当前终端身份。
    pub async fn pane_target(&self, space: &str, tab: &str, pane: &str) -> Result<StructureTarget, Error> {
        self.state.pane_target(&self.terminals, space, tab, pane).await.map_err(Error::State)
    }

    pub async fn focused_pane_target(&self) -> Result<StructureTarget, Error> {
        let pane = self.focus().ok_or(Error::Empty)?;
        self.pane_target(&self.space, &self.tab, &pane).await
    }

    /// 读取最新结构，并复核稍后派发的操作目标。
    pub async fn refresh_target(&mut self, target: &StructureTarget) -> Result<(), Error> {
        self.state
            .mutate_targets(&self.docs, &self.terminals, std::slice::from_ref(target), |_| Ok(()))
            .await
            .map_err(Error::State)
    }

    fn tab_target(&self) -> StructureTarget {
        StructureTarget::Tab { space: self.space.clone(), tab: self.tab.clone() }
    }

    /// 当前焦点目标。
    fn focus_target(&self) -> Option<FocusTarget> {
        Some(FocusTarget {
            space: self.space.clone(),
            tab: self.tab.clone(),
            pane: self.focus()?,
        })
    }

    /// 焦点变化时把变化前的目标记为上一个焦点；焦点未变时不做任何事。
    pub fn observe_focus(&mut self) {
        let pane = self.focus();
        let unchanged = match (&self.observed_focus, &pane) {
            (Some(observed), Some(pane)) => {
                observed.space == self.space
                    && observed.tab == self.tab
                    && observed.pane == *pane
            }
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            return;
        }
        self.previous_focus = self.observed_focus.take();
        if let Some(pane) = pane {
            self.observed_focus = Some(FocusTarget {
                space: self.space.clone(),
                tab: self.tab.clone(),
                pane,
            });
        }
    }

    /// 变化前的焦点目标；从未观察到变化时为空。
    pub fn previous_focus(&self) -> Option<&FocusTarget> {
        self.previous_focus.as_ref()
    }

    /// 跳回上一个焦点 pane；无历史、目标就是当前、目标已不在结构里时不动。
    pub async fn last_pane(&mut self) -> Result<(), Error> {
        let Some(target) = self.previous_focus.clone() else {
            return Ok(());
        };
        if self.focus_target().as_ref() == Some(&target) {
            return Ok(());
        }
        if self.terminal_of_at(&target.space, &target.tab, &target.pane).is_none() {
            return Ok(());
        }
        self.focus_pane_at(&target.space, &target.tab, &target.pane).await
    }

    /// 当前 space 的 tab 数。
    pub fn tab_count(&self) -> usize {
        self.state
            .workspace()
            .space(&self.space)
            .map(|space| space.tabs.len())
            .unwrap_or(0)
    }

    /// 全部 space 的标识，按 `order` 排列。
    pub fn space_ids(&self) -> Vec<String> {
        let mut spaces: Vec<&crate::workspace::model::Space> =
            self.state.workspace().spaces.iter().collect();
        spaces.sort_by_key(|space| space.order);
        spaces.into_iter().map(|space| space.id.clone()).collect()
    }

    /// space 是否还在结构里。
    pub fn space_exists(&self, space: &str) -> bool {
        self.state.workspace().space(space).is_some()
    }

    /// 结构里全部 pane 的深度序：space、tab、pane。
    pub fn panes_in_order(&self) -> Vec<String> {
        self.state
            .workspace()
            .panes()
            .into_iter()
            .map(|(pane, _)| pane.to_string())
            .collect()
    }

    /// 在给定的 agent pane 序列里前后移动焦点并回绕。
    ///
    /// 前置条件：`agents` 按深度序排列且都还在结构里。当前焦点不在其中时，
    /// 前进取第一个、后退取最后一个。
    pub async fn focus_agent_step(&mut self, forward: bool, agents: &[String]) -> Result<(), Error> {
        if agents.is_empty() {
            return Ok(());
        }
        let current = self.focus();
        let next = match current
            .as_deref()
            .and_then(|pane| agents.iter().position(|candidate| candidate == pane))
        {
            Some(index) if forward => (index + 1) % agents.len(),
            Some(index) => (index + agents.len() - 1) % agents.len(),
            None if forward => 0,
            None => agents.len() - 1,
        };
        let target = agents[next].clone();
        self.focus_pane_anywhere(&target).await.map(|_| ())
    }

    /// 按编号聚焦给定的 agent pane 序列里的第 `index` 个；越界时不动。
    pub async fn focus_agent_index(&mut self, index: usize, agents: &[String]) -> Result<(), Error> {
        let Some(target) = agents.get(index).cloned() else {
            return Ok(());
        };
        self.focus_pane_anywhere(&target).await.map(|_| ())
    }

    /// 按方向调整聚焦 pane 相邻分割线的比例；比例不变时不写结构文档。
    pub async fn resize(&mut self, nav: Nav, area: Rect) -> Result<(), Error> {
        let space = self.space.clone();
        let tab = self.tab.clone();
        let target = self.focused_pane_target().await?;
        self.state
            .mutate_targets(&self.docs, &self.terminals, &[target], |workspace| {
                if let Some((path, ratio)) = workspace
                    .tab(&space, &tab)
                    .and_then(|tab| tab.resize_target(nav, area))
                {
                    workspace.set_ratio(&space, &tab, &path, ratio)?;
                }
                Ok(())
            })
            .await
            .map_err(Error::State)
    }

    /// 按方向移动焦点；返回新焦点。
    pub async fn navigate(&mut self, nav: Nav, area: Rect) -> Result<Option<String>, Error> {
        let space = self.space.clone();
        let tab = self.tab.clone();
        let target = self.focused_pane_target().await?;
        self.state
            .mutate_targets(&self.docs, &self.terminals, &[target], |workspace| {
                workspace.navigate(&space, &tab, nav, area)
            })
            .await
            .map_err(Error::State)
    }

    /// 切换 zoom；返回切换后的状态。单 pane 的 tab 不变。
    pub async fn toggle_zoom(&mut self) -> Result<bool, Error> {
        let target = self.focused_pane_target().await?;
        self.toggle_zoom_at(&target).await
    }

    /// 聚焦指定 pane，并切换它所属 tab 的 zoom。
    pub async fn toggle_zoom_at(&mut self, target: &StructureTarget) -> Result<bool, Error> {
        let StructureTarget::Pane { space, tab, pane, .. } = target else {
            return Err(Error::Workspace(OpError::TargetChanged(target.id().to_string())));
        };
        let zoomed = self.state
            .mutate_targets(&self.docs, &self.terminals, std::slice::from_ref(target), |workspace| {
                workspace.focus(space, tab, pane)?;
                let zoomed = workspace.tab(space, tab).expect("已复核 tab 归属").zoomed;
                workspace.set_zoom(space, tab, !zoomed)
            })
            .await
            .map_err(Error::State)?;
        self.select_tab(tab)?;
        Ok(zoomed)
    }

    /// 交换同一 tab 中捕获的两个 pane，并聚焦原先聚焦的 pane。
    pub async fn swap_with_focused_pane(
        &mut self,
        source: StructureTarget,
        target: StructureTarget,
    ) -> Result<(), Error> {
        let targets = [source, target];
        let [
            StructureTarget::Pane { space, tab, pane: source, .. },
            StructureTarget::Pane { space: target_space, tab: target_tab, pane: target, .. },
        ] = &targets else {
            return Err(Error::Workspace(OpError::TargetChanged(targets[1].id().to_string())));
        };
        if space != target_space || tab != target_tab {
            return Err(Error::Workspace(OpError::TargetChanged(target.clone())));
        }
        self.state
            .mutate_targets(&self.docs, &self.terminals, &targets, |workspace| {
                workspace.swap(space, tab, source, target)?;
                workspace.focus(space, tab, source)
            })
            .await
            .map_err(Error::State)?;
        self.select_tab(tab)
    }

    /// 设置当前 tab 的分割线比例。
    pub async fn set_ratio(&mut self, path: &[bool], ratio: f32) -> Result<(), Error> {
        let space = self.space.clone();
        let tab = self.tab.clone();
        let target = self.tab_target();
        self.state
            .mutate_targets(&self.docs, &self.terminals, &[target], |workspace| {
                workspace.set_ratio(&space, &tab, path, ratio)
            })
            .await
            .map_err(Error::State)
    }

    /// 关闭聚焦 pane：先改结构写文档，再终止终端。
    pub async fn close_focused(&mut self) -> Result<(), Error> {
        let pane = self.focus().ok_or(Error::Empty)?;
        let space = self.space.clone();
        let tab = self.tab.clone();
        self.close_pane_at(&space, &tab, &pane).await
    }

    /// 关闭指定的 pane，并终止它的终端。
    /// 终端已不在（自行退出后结构还没收敛）时只把 pane 从结构里移除。
    pub async fn close_pane_at(
        &mut self,
        space: &str,
        tab: &str,
        pane: &str,
    ) -> Result<(), Error> {
        let target = StructureTarget::pane(self.workspace(), space, tab, pane)
            .map_err(Error::Workspace)?;
        let request = self.prepare_close(target).await?;
        self.execute_close(&request).await
    }

    /// 捕获关闭目标与当前成员，以供确认和提交时复核。
    pub async fn prepare_close(&self, target: StructureTarget) -> Result<CloseRequest, Error> {
        close::capture(self.workspace(), &self.terminals, target).await.map_err(Error::State)
    }

    /// 提交已捕获的关闭请求，并把焦点留在有效结构上。
    pub async fn execute_close(&mut self, request: &CloseRequest) -> Result<(), Error> {
        let position = self.close_position();
        match close::execute(&mut self.state, &self.docs, &self.terminals, request).await {
            Ok(()) => self.settle_after_close(position).await,
            Err(CloseError::State(error)) => Err(Error::State(error)),
            Err(source) => {
                let focus = self.settle_after_close(position).await.err().map(Box::new);
                Err(Error::Close { source, focus })
            }
        }
    }

    /// 关闭终端已结束的那个 pane：它只从结构里移除，不再终止终端。
    /// `terminal` 是结束的那个终端；pane 标识会被新结构复用，只有结构仍引用它时才生效。
    /// 关闭当前 space/tab 后重选；整个 workspace 空了就开一个新的 space。
    /// 返回是否真的移除了 pane：pane 已被别的动作用走或已换终端时为 `false`。
    pub async fn close_ended_pane(&mut self, pane: &str, terminal: &str) -> Result<bool, Error> {
        let Some((space, tab)) = self.space_tab_of(pane) else {
            return Ok(false);
        };
        if self.terminal_of_at(&space, &tab, pane).as_deref() != Some(terminal) {
            return Ok(false);
        }
        let position = self.close_position();
        let removed = state::forget_pane(&self.docs, &mut self.state, &space, &tab, pane, terminal)
            .await
            .map_err(Error::State)?;
        self.settle_after_close(position).await?;
        Ok(removed)
    }

    /// core 的结束事件也覆盖当前未 attach 的临时 pane。
    pub async fn close_ended_command_pane(&mut self, terminal: &str) -> Result<bool, Error> {
        let Some(pane) = self.command_panes().find(|entry| entry.terminal == terminal)
            .map(|entry| entry.pane.to_string())
        else {
            return Ok(false);
        };
        self.close_finished_command_pane(&pane, terminal).await
    }

    /// 清理没有 TUI 连接时已退出的临时 pane。
    pub async fn reconcile_command_panes(&mut self) -> Result<(), Error> {
        let panes: Vec<_> = self.command_panes()
            .map(|entry| (entry.pane.to_string(), entry.terminal.to_string()))
            .collect();
        for (pane, terminal) in panes {
            self.close_finished_command_pane(&pane, &terminal).await?;
        }
        Ok(())
    }

    fn command_panes(&self) -> impl Iterator<Item = PaneEntry<'_>> {
        let workspace = self.workspace();
        workspace.ordered_panes().into_iter().filter(|entry| {
            workspace.tab(entry.space, entry.tab)
                .and_then(|tab| tab.tree.leaf(entry.pane))
                .is_some_and(|leaf| leaf.overlay.is_some())
        })
    }

    async fn close_finished_command_pane(&mut self, pane: &str, terminal: &str) -> Result<bool, Error> {
        match self.terminals.get(terminal).await {
            Ok(record) if record.address == terminal && record.state == "finished" => {}
            Ok(_) => return Ok(false),
            Err(error) if error.is_not_found() => {}
            Err(error) => return Err(Error::Terminal(error)),
        }
        self.close_ended_pane(pane, terminal).await
    }

    /// 关闭当前 tab，并终止其终端。
    pub async fn close_tab(&mut self) -> Result<(), Error> {
        let space = self.space.clone();
        let tab = self.tab.clone();
        self.close_tab_at(&space, &tab).await
    }

    /// 关闭指定的 tab，并终止它的终端。
    pub async fn close_tab_at(&mut self, space: &str, tab: &str) -> Result<(), Error> {
        let request = self.prepare_close(StructureTarget::Tab {
            space: space.to_string(),
            tab: tab.to_string(),
        }).await?;
        self.execute_close(&request).await
    }

    /// 新建 space：名字由当前 space 的 cwd 派生，并切换过去。
    pub async fn new_space(&mut self) -> Result<(), Error> {
        self.new_space_named(None).await
    }

    /// 以指定名字新建 space，cwd 沿用当前 space；`label` 为空时用派生名。
    pub async fn new_space_named(&mut self, label: Option<&str>) -> Result<(), Error> {
        let source = self.space.clone();
        let cwd = self.space_cwd();
        self.new_space_from(&source, cwd.as_deref(), label).await
    }

    /// 按发起时捕获的 cwd 新建 space。旧结构没有 cwd 时，从原 space 解析。
    pub async fn new_space_from(
        &mut self,
        source: &str,
        cwd: Option<&str>,
        label: Option<&str>,
    ) -> Result<(), Error> {
        let cwd = match cwd {
            Some(cwd) => Some(cwd.to_string()),
            None => {
                self.refresh_target(&StructureTarget::Space(source.to_string())).await?;
                self.workspace().space(source).and_then(|space| space.cwd.clone())
            }
        };
        let custom = label.is_some_and(|label| !label.trim().is_empty());
        let label = match label {
            Some(label) if !label.trim().is_empty() => label.trim().to_string(),
            _ => self.derive_space_label(cwd.as_deref()).await,
        };
        self.spawn_space(cwd.as_deref(), &label, None, custom)
            .await
            .map(|_| ())
    }

    /// 以给定 cwd 与名字新建 space 并切换过去；名字视为用户命名。
    pub async fn new_space_at(&mut self, cwd: Option<&str>, label: &str) -> Result<(), Error> {
        self.spawn_space(cwd, label, None, true).await.map(|_| ())
    }

    /// 新建 space 会用的名字：与 `new_space_named(None)` 同源。
    pub async fn suggested_space_label(&self) -> String {
        let cwd = self.space_cwd();
        self.derive_space_label(cwd.as_deref()).await
    }

    /// 按 `cwd` 派生 space 名：仓库根目录名，否则 cwd 目录名。
    pub async fn derive_space_label(&self, cwd: Option<&str>) -> String {
        derive_space_label(&self.terminals, cwd).await
    }

    /// 当前 space 的工作目录：同一 space 的新 pane、tab 与 space 从它开始。
    pub fn space_cwd(&self) -> Option<String> {
        self.state.workspace().space(&self.space)?.cwd.clone()
    }

    /// 取得同一 machine 各 space 的 checkout 归属，显式归属优先。
    pub async fn worktree_memberships(
        &self,
        machine: Option<&str>,
    ) -> Result<BTreeMap<String, WorktreeSpaceMembership>, Error> {
        worktree::memberships(self.workspace(), &self.terminals, machine).await.map_err(Error::State)
    }

    /// 聚焦已有 checkout，或在同一结构写入中创建 space 并保存归属。
    pub async fn open_checkout(
        &mut self,
        checkout: &WorktreeSpaceMembership,
        label: &str,
    ) -> Result<(), Error> {
        let terminals = &self.terminals;
        let existing = self.state.mutate_checked(&self.docs, async |workspace| {
            worktree::bind_checkout(workspace, terminals, checkout).await
        }).await.map_err(Error::State)?;
        if let Some(space) = existing {
            return self.select_space(&space);
        }

        let terminal = start(
            terminals,
            Some(&checkout.checkout_path),
            checkout.machine.as_deref(),
            BTreeMap::new(),
        )
        .await?;
        let address = &terminal.address;
        let outcome = self.state.mutate_checked(&self.docs, async |workspace| {
            if let Some(space) = worktree::bind_checkout(workspace, terminals, checkout).await? {
                return Ok((space, false));
            }
            let (space, _, _) = workspace.new_space(label, address, Some(&terminal.cwd));
            workspace
                .space_mut(&space)
                .expect("已创建 space")
                .worktree = Some(checkout.clone());
            // checkout 的名字由 worktree 流程选定，不随项目名改写。
            workspace
                .space_mut(&space)
                .expect("已创建 space")
                .custom_label = true;
            Ok((space, true))
        }).await;
        match outcome {
            Ok((space, true)) => self.select_space(&space),
            other => {
                if let Err(cleanup) = terminals.kill(address).await && !cleanup.is_not_found() {
                    return Err(Error::WorktreeCleanup { source: other.err(), terminal: address.clone(), cleanup });
                }
                self.select_space(&other.map_err(Error::State)?.0)
            }
        }
    }

    /// 起一个终端并写入新 space；返回 space 标识。
    async fn spawn_space(
        &mut self,
        cwd: Option<&str>,
        label: &str,
        on: Option<&str>,
        custom: bool,
    ) -> Result<String, Error> {
        // 普通新建 space 总是新的一对 app 兼容 id；跨机器运行的终端不带标签，
        // 此时沿用本地 id，避免把本地 app 的 space/tab id 发给另一台机器。
        let space = new_app_space_id();
        let tab = new_app_tab_id();
        let mut labels = BTreeMap::new();
        insert_app_labels(&mut labels, &space, &tab, on);
        let shared = !labels.is_empty();
        let ids = shared.then_some((space, tab));
        let terminal = start(&self.terminals, cwd, on, labels).await?;
        self.insert_space(
            label,
            &terminal.address,
            &terminal.cwd,
            terminal.created_ms,
            custom,
            ids,
            shared,
        )
        .await
    }

    /// 不在任何 space 的 cwd 里起一个 space：名字取自终端的起始目录。
    async fn spawn_default_space(&mut self) -> Result<(), Error> {
        let space = new_app_space_id();
        let tab = new_app_tab_id();
        let labels = app_labels(&space, &tab, None);
        let shared = !labels.is_empty();
        let terminal = start(&self.terminals, None, None, labels).await?;
        let label = derive_space_label(&self.terminals, Some(terminal.cwd.as_str())).await;
        self.insert_space(
            &label,
            &terminal.address,
            &terminal.cwd,
            terminal.created_ms,
            false,
            Some((space, tab)),
            shared,
        )
        .await
        .map(|_| ())
    }

    /// 把终端写成一个新 space 并切过去；写入失败时终止该终端。
    /// `ids` 是 app 兼容的 `(space, tab)`，没有共享标签时为 `None`（用本地 id）；
    /// `shared` 表示终端带了共享标签，这时若 app 已接住终端就不在清理时结束它。
    async fn insert_space(
        &mut self,
        label: &str,
        address: &str,
        landed: &str,
        created_ms: u64,
        custom: bool,
        ids: Option<(String, String)>,
        shared: bool,
    ) -> Result<String, Error> {
        let result = self
            .state
            .mutate(&self.docs, |workspace| {
                if shared {
                    workspace.shared_created.insert(address.to_owned(), created_ms);
                }
                let (space, tab, pane) = match ids.clone() {
                    Some((space, tab)) => {
                        workspace.new_space_with(label, address, Some(landed), space, tab)
                    }
                    None => workspace.new_space(label, address, Some(landed)),
                };
                workspace
                    .space_mut(&space)
                    .expect("刚创建的 space")
                    .custom_label = custom;
                Ok((space, tab, pane))
            })
            .await;
        match result {
            Ok((space, tab, _)) => {
                self.space = space.clone();
                self.tab = tab;
                Ok(space)
            }
            Err(error) => {
                if shared && self.app_contains_terminal(address).await {
                    return Err(Error::State(error));
                }
                let _ = self.terminals.kill(address).await;
                Err(Error::State(error))
            }
        }
    }

    /// 关闭当前 space（连带其 tab 与终端）。
    pub async fn close_space(&mut self) -> Result<(), Error> {
        let space = self.space.clone();
        self.close_space_at(&space).await
    }

    /// 关闭指定的 space（连带其 tab 与终端）。
    pub async fn close_space_at(&mut self, space: &str) -> Result<(), Error> {
        let request = self.prepare_close(StructureTarget::Space(space.to_string())).await?;
        self.execute_close(&request).await
    }

    /// 在当前 space 内前后切换 tab。
    pub fn cycle_tab(&mut self, forward: bool) -> Result<(), Error> {
        let tabs: Vec<String> = self
            .state
            .workspace()
            .space(&self.space)
            .map(|space| space.tabs.iter().map(|tab| tab.id.clone()).collect())
            .unwrap_or_default();
        if tabs.len() < 2 {
            return Ok(());
        }
        let index = tabs.iter().position(|tab| *tab == self.tab).unwrap_or(0);
        let next = if forward {
            (index + 1) % tabs.len()
        } else {
            (index + tabs.len() - 1) % tabs.len()
        };
        self.tab = tabs[next].clone();
        Ok(())
    }

    fn close_position(&self) -> (usize, usize) {
        let Some((space_index, space)) = self.workspace().spaces.iter().enumerate()
            .find(|(_, space)| space.id == self.space) else { return (0, 0) };
        let tab_index = space.tabs.iter().position(|tab| tab.id == self.tab).unwrap_or(0);
        (space_index, tab_index)
    }

    /// 当前对象被关闭时，沿关闭前的顺序选择相邻项。
    async fn settle_after_close(&mut self, (space_index, tab_index): (usize, usize)) -> Result<(), Error> {
        let workspace = self.workspace();
        if workspace.tab(&self.space, &self.tab).is_some() {
            return Ok(());
        }
        if let Some(space) = workspace.space(&self.space)
            && let Some(tab) = space.tabs.get(tab_index.saturating_sub(1).min(space.tabs.len().saturating_sub(1)))
        {
            return self.select_tab(&tab.id.clone());
        }
        if let Some(space) = workspace.spaces.get(space_index.min(workspace.spaces.len().saturating_sub(1))) {
            return self.select_space(&space.id.clone());
        }
        self.spawn_default_space().await
    }

    /// 结构收缩后把当前指针落到存在的 space 与 tab 上；结构空了就起一个新 space。
    async fn settle(&mut self) -> Result<(), Error> {
        let workspace = self.state.workspace();
        if workspace.spaces.is_empty() {
            return self.spawn_default_space().await;
        }
        if workspace.tab(&self.space, &self.tab).is_some() {
            return Ok(());
        }
        if workspace.space(&self.space).is_some_and(|space| !space.tabs.is_empty()) {
            return self.select_space(&self.space.clone());
        }
        self.reselect()
    }

    /// 把当前指针落到第一个 space 与它的第一个 tab 上。
    fn reselect(&mut self) -> Result<(), Error> {
        let workspace = self.state.workspace();
        let space = workspace.spaces.first().ok_or(Error::Empty)?;
        let tab = space.tabs.first().ok_or(Error::Empty)?;
        self.space = space.id.clone();
        self.tab = tab.id.clone();
        Ok(())
    }

    /// pane 所在的 space 与 tab。
    pub fn space_tab_of(&self, pane: &str) -> Option<(String, String)> {
        for space in &self.state.workspace().spaces {
            for tab in &space.tabs {
                let mut panes = Vec::new();
                tab.tree.panes(&mut panes);
                if panes.iter().any(|(id, _)| *id == pane) {
                    return Some((space.id.clone(), tab.id.clone()));
                }
            }
        }
        None
    }

    /// 只读核对 `herdr-app` 文档是否已接住这个终端；读取或解析失败按未接住处理。
    /// 只用于创建失败后的清理判断，不参与在线探测或创建分流。
    async fn app_contains_terminal(&self, terminal: &str) -> bool {
        let Ok(doc) = self.docs.read(state::APP_DOC).await else {
            return true;
        };
        if doc.value.is_null() {
            return false;
        }
        let inventory = adopt::Inventory::from_addresses([terminal]);
        let structure = adopt::read(&doc.value, &inventory);
        structure.spaces.iter().any(|space| {
            space.tabs.iter().any(|tab| {
                let mut panes = Vec::new();
                tab.tree.panes(&mut panes);
                panes.iter().any(|(_, address)| *address == terminal)
            })
        })
    }
}

pub(crate) async fn start(
    terminals: &Terminals<'_>,
    cwd: Option<&str>,
    on: Option<&str>,
    labels: BTreeMap<String, String>,
) -> Result<hc_proto::terminal::Terminal, Error> {
    let result = terminals
        .run(RunParams {
            rm: true,
            cwd: cwd.map(str::to_string),
            on: on.map(str::to_string),
            labels,
            ..RunParams::default()
        })
        .await
        .map_err(Error::Terminal)?;
    Ok(result.terminal)
}

/// core 终端标签：`herdr-app` 按它把终端归入同一个 space。
const SPACE_LABEL: &str = "herdr.space";
/// core 终端标签：`herdr-app` 按它把终端归入同一个 tab。
const TAB_LABEL: &str = "herdr.tab";

/// 普通新建用的共享标签：同一 core 上的本机终端，且 space/tab 都是 app 兼容 id 时
/// 才带上；旧本地 id 与跨机器终端不冒充 app 归属。
fn app_labels(space: &str, tab: &str, on: Option<&str>) -> BTreeMap<String, String> {
    let mut labels = BTreeMap::new();
    insert_app_labels(&mut labels, space, tab, on);
    labels
}

fn insert_app_labels(
    labels: &mut BTreeMap<String, String>,
    space: &str,
    tab: &str,
    on: Option<&str>,
) {
    if on.is_some() || !is_app_space_id(space) || !is_app_tab_id(tab) {
        return;
    }
    labels
        .entry(SPACE_LABEL.to_string())
        .or_insert_with(|| space.to_string());
    labels
        .entry(TAB_LABEL.to_string())
        .or_insert_with(|| tab.to_string());
}

/// 按 `cwd` 派生 space 名：仓库根目录名，取不到仓库事实时退回目录名。
async fn derive_space_label(terminals: &Terminals<'_>, cwd: Option<&str>) -> String {
    let Some(cwd) = cwd else {
        return fallback_space_label(None);
    };
    match probe::query(terminals, cwd, None).await {
        Ok(facts) => naming::project_label(Some(&facts.repo_root), Some(cwd)),
        _ => fallback_space_label(Some(cwd)),
    }
}

/// 没有仓库事实时的 space 名：无 cwd 或空路径为 `workspace`，home 目录为 `~`，
/// 否则取路径末段。规则同 herdr app 的 `fallback_label_from_cwd`。
pub fn fallback_space_label(cwd: Option<&str>) -> String {
    naming::fallback_label(cwd)
}

// ---------------------------------------------------------------------------
// integration：在目标机器上求值路径、读写配置并回填状态。
// ---------------------------------------------------------------------------

/// integration 一次 `machine.exec` 的超时；目录探测、`chmod` 与命令探测都很快。
const INTEGRATION_TIMEOUT: Duration = Duration::from_secs(30);

/// 一次 integration 操作的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntegrationResult {
    /// 操作完成；`status` 是读回的真实状态。
    Done {
        /// 读回的三档状态。
        status: Status,
        /// 状态行文案。
        message: String,
    },
    /// 操作失败；浮层里该行状态保持不变。
    Failed {
        /// 状态行文案，带文件与原因。
        message: String,
    },
}

impl IntegrationResult {
    /// 要写回浮层的状态；失败时为空。
    pub fn status(&self) -> Option<Status> {
        match self {
            IntegrationResult::Done { status, .. } => Some(*status),
            IntegrationResult::Failed { .. } => None,
        }
    }

    /// 状态行文案。
    pub fn message(&self) -> &str {
        match self {
            IntegrationResult::Done { message, .. } | IntegrationResult::Failed { message } => {
                message
            }
        }
    }

    /// 把驱动层的失败原样转成状态行文案。
    pub fn failed(error: InstallError) -> Self {
        IntegrationResult::Failed {
            message: error.to_string(),
        }
    }
}

/// 目标机器上全部内置 target 的状态与可用性；行序取 [`Target::ALL`]。
///
/// 路径与环境用一次 [`targets::ENV_SCRIPT`]，可用性用一次
/// [`targets::AVAILABILITY_SCRIPT`]；每个 target 的 asset 与配置用 `file.read`
/// 读取，文件不存在按未安装处理。
pub async fn integration_rows(
    file: &File<'_>,
    terminals: &Terminals<'_>,
    machine: Option<&str>,
    env: BTreeMap<String, String>,
) -> Result<[Row; Target::ALL.len()], String> {
    let environment = integration_environment(terminals, machine, env.clone()).await?;
    let availability = integration_availability(terminals, machine, env).await?;
    let mut rows = Vec::with_capacity(Target::ALL.len());
    for target in Target::ALL {
        let paths = environment
            .target_paths(target)
            .map_err(|error| format!("目标机器路径解析失败：{error}"))?;
        let status = integration_status(file, &paths, machine).await?;
        rows.push(Row {
            target,
            status,
            available: availability.get(target),
        });
    }
    Ok(rows.try_into().expect("all integration rows"))
}

/// 安装或更新一个 target：求值路径、读配置、合并、写回、`chmod +x`，
/// 成功后读回真实状态。
pub async fn install_integration(
    file: &File<'_>,
    terminals: &Terminals<'_>,
    machine: Option<&str>,
    target: Target,
    env: BTreeMap<String, String>,
) -> IntegrationResult {
    match install_target(file, terminals, machine, target, env).await {
        Ok(status) => IntegrationResult::Done {
            status,
            message: format!(
                "{} integration 已安装或更新，重启该 agent 生效",
                target.label()
            ),
        },
        Err(message) => IntegrationResult::Failed { message },
    }
}

/// 卸载一个 target：删本 integration 的配置条目与 asset，配置文件保留，
/// 成功后读回真实状态。
pub async fn uninstall_integration(
    file: &File<'_>,
    terminals: &Terminals<'_>,
    machine: Option<&str>,
    target: Target,
    env: BTreeMap<String, String>,
) -> IntegrationResult {
    match uninstall_target(file, terminals, machine, target, env).await {
        Ok(status) => IntegrationResult::Done {
            status,
            message: format!("{} integration 已卸载", target.label()),
        },
        Err(message) => IntegrationResult::Failed { message },
    }
}

async fn install_target(
    file: &File<'_>,
    terminals: &Terminals<'_>,
    machine: Option<&str>,
    target: Target,
    env: BTreeMap<String, String>,
) -> Result<Status, String> {
    let probe_env = env.clone();
    let paths = integration_paths(terminals, machine, target, env).await?;
    ensure_chmod(terminals, machine, probe_env, &paths.asset_path).await?;
    config::install(file, terminals, &paths, machine)
        .await
        .map_err(|error| error.to_string())?;
    integration_status(file, &paths, machine).await
}

/// 写文件之前确认目标机器的 PATH 上有 `chmod`；缺工具时按 `chmod` 失败报出文件。
async fn ensure_chmod(
    terminals: &Terminals<'_>,
    machine: Option<&str>,
    env: BTreeMap<String, String>,
    asset_path: &std::path::Path,
) -> Result<(), String> {
    let output = terminals
        .exec_sh(
            "command -v chmod",
            None,
            env,
            machine,
            INTEGRATION_TIMEOUT,
        )
        .await
        .map_err(|error| format!("machine.exec 失败：{error}"))?;
    if output.code == Some(0) {
        return Ok(());
    }
    Err(InstallError::Chmod {
        path: asset_path.display().to_string(),
        reason: "PATH 上没有 chmod".to_string(),
    }
    .to_string())
}

async fn uninstall_target(
    file: &File<'_>,
    terminals: &Terminals<'_>,
    machine: Option<&str>,
    target: Target,
    env: BTreeMap<String, String>,
) -> Result<Status, String> {
    let paths = integration_paths(terminals, machine, target, env).await?;
    config::uninstall(file, terminals, &paths, machine)
        .await
        .map_err(|error| error.to_string())?;
    integration_status(file, &paths, machine).await
}

async fn integration_paths(
    terminals: &Terminals<'_>,
    machine: Option<&str>,
    target: Target,
    env: BTreeMap<String, String>,
) -> Result<TargetPaths, String> {
    let environment = integration_environment(terminals, machine, env).await?;
    environment
        .target_paths(target)
        .map_err(|error| format!("目标机器路径解析失败：{error}"))
}

async fn integration_environment(
    terminals: &Terminals<'_>,
    machine: Option<&str>,
    env: BTreeMap<String, String>,
) -> Result<Environment, String> {
    if let Some(reason) = terminals.exec_unavailable() {
        return Err(InstallError::ExecUnavailable { reason }.to_string());
    }
    let output = terminals
        .exec_sh(
            targets::ENV_SCRIPT,
            None,
            env,
            machine,
            INTEGRATION_TIMEOUT,
        )
        .await
        .map_err(|error| format!("machine.exec 失败：{error}"))?;
    if output.code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr.trim();
        return Err(if reason.is_empty() {
            format!("求值目标机器环境失败：退出码 {:?}", output.code)
        } else {
            format!("求值目标机器环境失败：{reason}")
        });
    }
    Environment::parse(&output.stdout).map_err(|error| format!("解析目标机器环境失败：{error}"))
}

async fn integration_availability(
    terminals: &Terminals<'_>,
    machine: Option<&str>,
    env: BTreeMap<String, String>,
) -> Result<Availability, String> {
    if let Some(reason) = terminals.exec_unavailable() {
        return Err(InstallError::ExecUnavailable { reason }.to_string());
    }
    let output = terminals
        .exec_sh(
            targets::AVAILABILITY_SCRIPT,
            None,
            env,
            machine,
            INTEGRATION_TIMEOUT,
        )
        .await
        .map_err(|error| format!("machine.exec 失败：{error}"))?;
    if output.code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr.trim();
        return Err(if reason.is_empty() {
            format!("求值目标机器可用性失败：退出码 {:?}", output.code)
        } else {
            format!("求值目标机器可用性失败：{reason}")
        });
    }
    Availability::parse(&output.stdout).map_err(|error| format!("解析目标机器可用性失败：{error}"))
}

async fn integration_status(
    file: &File<'_>,
    paths: &TargetPaths,
    machine: Option<&str>,
) -> Result<Status, String> {
    let asset = read_optional_text(file, &paths.asset_path, machine).await?;
    let mut tui = Vec::new();
    for path in &paths.tui_configs {
        if let Some(text) = read_optional_text(file, path, machine).await? {
            tui.push(text);
        }
    }
    let cli = match &paths.cli_config {
        Some(path) => read_optional_text(file, path, machine).await?,
        None => None,
    };
    let mut configs = Vec::with_capacity(paths.config_paths.len());
    for path in &paths.config_paths {
        configs.push(read_optional_text(file, path, machine).await?);
    }
    let tui_refs: Vec<&str> = tui.iter().map(String::as_str).collect();
    let config_refs: Vec<Option<&str>> = configs.iter().map(Option::as_deref).collect();
    Ok(targets::status(
        paths.target,
        StatusInput {
            asset: asset.as_deref(),
            tui_configs: &tui_refs,
            cli_config: cli.as_deref(),
            configs: &config_refs,
        },
    ))
}

/// 读取一个文本文件；不存在按 `None`，其它失败带文件路径与原因。
async fn read_optional_text(
    file: &File<'_>,
    path: &std::path::Path,
    machine: Option<&str>,
) -> Result<Option<String>, String> {
    match file.read(&path.to_string_lossy(), machine).await {
        Ok(result) => Ok(Some(result.text)),
        Err(error) if error.is_kind("not_found") => Ok(None),
        Err(error) => Err(InstallError::Read {
            path: path.display().to_string(),
            reason: error.to_string(),
        }
        .to_string()),
    }
}
