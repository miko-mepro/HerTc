//! 在保留 pane 引用的情况下删除 checkout，并重建退出的终端。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hertc_engine::{
    document::{self, Documents},
    terminal::Terminals,
};
use serde::{Deserialize, Serialize};

use crate::git::probe;
use crate::workspace::close;
use crate::workspace::model::{Space, Workspace};
use crate::workspace::ops::{OpError, Target, leaf_mut};
use crate::workspace::state::{self, Error, State};
use crate::worktree::model::{RawEntry, WorktreeSpaceMembership};
use crate::worktree::probe as git;

const TIMEOUT: Duration = Duration::from_secs(30);
const RECOVERY_DELAY_MS: u64 = 120_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeRemoval {
    checkout: WorktreeSpaceMembership,
    repo_root: String,
    space: String,
    pending_until_ms: u64,
    shutdown_panes: Vec<ShutdownPane>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ShutdownPane {
    pane: String,
    terminal: String,
    created_ms: u64,
    cwd: String,
}

impl WorktreeRemoval {
    pub(super) fn matches(&self, checkout: &WorktreeSpaceMembership) -> bool {
        self.checkout.same_checkout(checkout)
    }

    pub(crate) fn protects(&self, pane: &str, terminal: &str) -> bool {
        self.shutdown_panes
            .iter()
            .any(|item| item.pane == pane && item.terminal == terminal)
    }

    fn belongs(&self, space: &Space) -> bool {
        space
            .worktree
            .as_ref()
            .is_some_and(|member| member.same_checkout(&self.checkout))
    }

    fn error(&self, reason: impl ToString) -> Error {
        Error::Worktree {
            space: self.space.clone(),
            reason: reason.to_string(),
        }
    }
}

impl ShutdownPane {
    fn target(&self, workspace: &Workspace) -> Option<Target> {
        let entry = workspace
            .ordered_panes()
            .into_iter()
            .find(|entry| entry.pane == self.pane && entry.terminal == self.terminal)?;
        Some(Target::Pane {
            space: entry.space.to_string(),
            tab: entry.tab.to_string(),
            pane: self.pane.clone(),
            terminal: self.terminal.clone(),
            created_ms: Some(self.created_ms),
        })
    }
}

pub async fn execute(
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    space: &str,
    checkout: &WorktreeSpaceMembership,
    force: bool,
) -> Result<(), String> {
    let mut state = read_state(docs).await.map_err(|error| error.to_string())?;
    let machine = checkout.machine.as_deref();
    let facts = probe::query(terminals, &checkout.checkout_path, machine)
        .await
        .map_err(|error| error.to_string())?;
    let current = WorktreeSpaceMembership::from_facts(&facts, checkout.machine.clone());
    let entries = list(terminals, &checkout.checkout_path, machine).await?;
    let Some(main) = entries.first().and_then(|entry| entry.checkout_path.as_ref()) else {
        return Err("未取得主工作树".into());
    };
    if !current.is_linked_worktree || *main == checkout.checkout_path || entries.len() < 2 {
        return Err("主工作树或最后一个 worktree 不可删除".into());
    }
    if !current.same_checkout(checkout)
        || !entries[1..]
            .iter()
            .any(|entry| entry.checkout_path.as_ref() == Some(&checkout.checkout_path))
    {
        return Err(OpError::TargetChanged(space.to_string()).to_string());
    }
    let mut removal = state
        .mutate_checked(docs, async |workspace| {
            if workspace
                .pending_worktree_remove
                .iter()
                .any(|pending| pending.matches(checkout))
            {
                return Err(Error::Worktree {
                    space: space.to_string(),
                    reason: "checkout 正在删除或恢复终端".into(),
                });
            }
            let memberships = super::memberships(workspace, terminals, machine).await?;
            if !memberships
                .get(space)
                .is_some_and(|member| member.same_checkout(checkout))
            {
                return Err(OpError::TargetChanged(space.to_string()).into());
            }
            for candidate in &mut workspace.spaces {
                if candidate.worktree.is_none()
                    && let Some(member) = memberships.get(&candidate.id)
                    && member.same_checkout(checkout)
                {
                    candidate.worktree = Some(member.clone());
                }
            }
            let mut removal = WorktreeRemoval {
                checkout: checkout.clone(),
                repo_root: main.clone(),
                space: space.to_owned(),
                pending_until_ms: recovery_deadline(),
                shutdown_panes: Vec::new(),
            };
            removal.shutdown_panes = capture(workspace, docs, terminals, &removal).await?;
            workspace.pending_worktree_remove.push(removal.clone());
            Ok(removal)
        })
        .await
        .map_err(|error| error.to_string())?;

    if force && let Err(error) = shutdown(docs, terminals, &removal).await {
        return Err(restore_after_failure(
            &mut state,
            docs,
            terminals,
            &removal,
            error.to_string(),
        )
        .await);
    }

    let next = state
        .mutate_checked(docs, async |workspace| {
            if !workspace
                .space(space)
                .is_some_and(|space| removal.belongs(space))
            {
                return Err(OpError::TargetChanged(space.to_owned()).into());
            }
            let new = pending_mut(workspace, &removal)?;
            new.pending_until_ms = recovery_deadline();
            Ok(new.clone())
        })
        .await;
    match next {
        Ok(next) => removal = next,
        Err(error) => {
            return Err(restore_after_failure(
                &mut state,
                docs,
                terminals,
                &removal,
                error.to_string(),
            )
            .await);
        }
    }

    let result = terminals
        .exec_sh(
            &git::remove_line(&removal.repo_root, &checkout.checkout_path, force),
            Some(&removal.repo_root),
            probe::probe_env(),
            machine,
            TIMEOUT,
        )
        .await;
    let result = result.map_err(|error| format!("{error}。将复核 checkout 和终端后恢复结构"))?;
    match git::check_exit(&result) {
        Ok(()) => finish(&mut state, docs, terminals, &removal, true)
            .await
            .map(|_| ())
            .map_err(|error| {
                format!(
                    "checkout {} 已删除，清理失败：{error}",
                    checkout.checkout_path
                )
            }),
        Err(error) if !result.timed_out && result.code.is_some() => {
            Err(
                restore_after_failure(&mut state, docs, terminals, &removal, error.to_string())
                    .await,
            )
        }
        Err(error) => Err(format!("{error}。将复核 checkout 和终端后恢复结构")),
    }
}

/// 恢复结果不明的删除。重新查询 Git，只处理实际仍在或已经消失的 checkout。
pub fn needs_recovery(workspace: &Workspace) -> bool {
    workspace
        .pending_worktree_remove
        .iter()
        .any(|removal| removal.pending_until_ms <= now_ms())
}

pub async fn recover(docs: &Documents<'_>, terminals: &Terminals<'_>) -> Result<(), String> {
    let mut state = read_state(docs).await.map_err(|error| error.to_string())?;
    let mut failure = None;
    for candidate in state.workspace().pending_worktree_remove.clone() {
        if candidate.pending_until_ms > now_ms() {
            continue;
        }
        let claimed = state
            .mutate_checked(docs, async |workspace| {
                let Some(pending) = workspace
                    .pending_worktree_remove
                    .iter_mut()
                    .find(|pending| **pending == candidate)
                else {
                    return Ok(None);
                };
                pending.pending_until_ms = recovery_deadline();
                Ok(Some(pending.clone()))
            })
            .await
            .map_err(|error| error.to_string())?;
        if let Some(removal) = claimed
            && let Err(error) = recover_checkout(&mut state, docs, terminals, &removal).await
        {
            failure.get_or_insert(error);
        }
    }
    failure.map_or(Ok(()), Err)
}

async fn recover_checkout(
    state: &mut State,
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    removal: &WorktreeRemoval,
) -> Result<(), String> {
    let on = removal.checkout.machine.as_deref();
    let facts = probe::query(terminals, &removal.repo_root, on)
        .await
        .map_err(|error| error.to_string())?;
    if facts.common_dir != removal.checkout.key || facts.git_dir != facts.common_dir {
        return Err(removal.error("用于恢复的仓库归属已变化").to_string());
    }
    if facts.repo_root != removal.repo_root {
        let physical = git::resolve_checkout_path(terminals, &removal.repo_root, on)
            .await.map_err(|error| removal.error(error).to_string())?;
        if physical != facts.repo_root {
            return Err(removal.error("用于恢复的主工作树已变化").to_string());
        }
    }
    let entries = list(terminals, &removal.repo_root, on).await?;
    if entries
        .first()
        .is_none_or(|entry| entry.checkout_path.as_ref() != Some(&facts.repo_root))
    {
        return Err(removal.error("用于恢复的主工作树已变化").to_string());
    }
    let removed = !entries
        .iter()
        .any(|entry| entry.checkout_path.as_ref() == Some(&removal.checkout.checkout_path));
    if removed && entries.iter().any(|entry| entry.checkout_path.is_none()) {
        return Err(removal.error("无法复核列表中的 checkout 路径").to_string());
    }
    finish(state, docs, terminals, removal, removed)
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}

async fn read_state(docs: &Documents<'_>) -> Result<State, Error> {
    let doc = docs
        .read(state::DOC)
        .await
        .map_err(|error| Error::Document(document::Error::Call(error)))?;
    State::from_doc(&doc)?.ok_or_else(|| OpError::Empty.into())
}

async fn list(
    terminals: &Terminals<'_>,
    cwd: &str,
    on: Option<&str>,
) -> Result<Vec<RawEntry>, String> {
    git::list(terminals, cwd, on, TIMEOUT).await.map_err(|error| error.to_string())
}

fn targets(workspace: &Workspace, removal: &WorktreeRemoval) -> Vec<Target> {
    workspace
        .ordered_panes()
        .into_iter()
        .filter(|entry| {
            workspace
                .space(entry.space)
                .is_some_and(|space| removal.belongs(space))
        })
        .map(|entry| Target::Pane {
            space: entry.space.into(),
            tab: entry.tab.into(),
            pane: entry.pane.into(),
            terminal: entry.terminal.into(),
            created_ms: None,
        })
        .collect()
}

async fn capture(
    workspace: &Workspace,
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    removal: &WorktreeRemoval,
) -> Result<Vec<ShutdownPane>, Error> {
    let targets = targets(workspace, removal);
    let app = close::read_app(docs, &targets).await?;
    let mut panes = Vec::new();
    for target in targets {
        let Target::Pane { pane, terminal, .. } = &target else {
            unreachable!()
        };
        if !close::app_owns(&app, &target) || crate::workspace::adopt::is_app_block_id(pane) {
            return Err(removal.error(format!("{pane} 的 herdr-app 归属不允许在此重建终端")));
        }
        match terminals.get(terminal).await {
            Ok(record) if record.address == *terminal && record.state != "finished" => {
                if removal.shutdown_panes.iter().any(|old| {
                    old.pane == *pane
                        && old.terminal == *terminal
                        && old.created_ms != record.created_ms
                }) {
                    return Err(OpError::TargetChanged(pane.clone()).into());
                }
                panes.push(ShutdownPane {
                    pane: pane.clone(),
                    terminal: terminal.clone(),
                    created_ms: record.created_ms,
                    cwd: record.cwd,
                });
            }
            Ok(record) if record.address == *terminal => {}
            Ok(_) => return Err(OpError::TargetChanged(pane.clone()).into()),
            Err(error) if error.is_not_found() => {}
            Err(error) => return Err(Error::Terminal(error)),
        }
    }
    Ok(panes)
}

async fn shutdown(
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    removal: &WorktreeRemoval,
) -> Result<(), Error> {
    for pane in &removal.shutdown_panes {
        let workspace = read_state(docs).await?;
        let workspace = workspace.workspace();
        if !workspace.pending_worktree_remove.contains(removal) {
            return Err(removal.error("删除操作已变化"));
        }
        let Some(target) = pane.target(workspace).filter(|target| {
            workspace
                .space(target.space_id())
                .is_some_and(|space| removal.belongs(space))
        }) else {
            continue;
        };
        if workspace
            .panes()
            .iter()
            .any(|(id, terminal)| *terminal == pane.terminal && *id != pane.pane)
        {
            return Err(removal.error(format!("终端 {} 仍被其他 pane 引用", pane.terminal)));
        }
        let app = close::read_app(docs, std::slice::from_ref(&target)).await?;
        if !close::app_owns(&app, &target) {
            return Err(OpError::TargetChanged(pane.pane.clone()).into());
        }
        let Some(record) = close::terminal_record(terminals, &target, false).await? else {
            continue;
        };
        if record.state == "finished" {
            continue;
        }
        match terminals.kill(&pane.terminal).await {
            Ok(record) if record.created_ms == pane.created_ms && record.state == "finished" => {}
            result => {
                if close::terminal_record(terminals, &target, false)
                    .await?
                    .is_some_and(|record| record.state != "finished")
                {
                    let reason = result
                        .err()
                        .map_or_else(|| "终端仍在运行".into(), |error| error.to_string());
                    return Err(removal.error(format!("{}：{reason}", pane.terminal)));
                }
            }
        }
    }
    Ok(())
}

async fn finish(
    state: &mut State,
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    removal: &WorktreeRemoval,
    removed: bool,
) -> Result<Vec<String>, Error> {
    let mut removal = removal.clone();
    if removed {
        removal = state
            .mutate_checked(docs, async |workspace| {
                let additional = capture(workspace, docs, terminals, &removal).await?;
                let pending = pending_mut(workspace, &removal)?;
                for pane in additional {
                    if !pending.protects(&pane.pane, &pane.terminal) {
                        pending.shutdown_panes.push(pane);
                    }
                }
                Ok(pending.clone())
            })
            .await?;
        shutdown(docs, terminals, &removal).await?;
        state
            .mutate_checked(docs, async |workspace| {
                pending_mut(workspace, &removal)?;
                let live = capture(workspace, docs, terminals, &removal).await?;
                if !live.is_empty() {
                    return Err(removal.error("checkout 的终端已变化，等待复核后清理"));
                }
                let closed: Vec<_> = workspace
                    .spaces
                    .iter()
                    .filter(|space| removal.belongs(space))
                    .map(|space| space.id.clone())
                    .collect();
                for space in closed {
                    workspace.close_space(&space)?;
                }
                workspace.prune_adoptions();
                Ok(())
            })
            .await?;
    }

    let mut restored = Vec::new();
    for pane in &removal.shutdown_panes {
        if restore_pane(state, docs, terminals, &removal, pane).await? {
            restored.push(pane.pane.clone());
        }
    }
    state
        .mutate_checked(docs, async |workspace| {
            workspace
                .pending_worktree_remove
                .retain(|pending| pending != &removal);
            Ok(())
        })
        .await?;
    Ok(restored)
}

async fn restore_pane(
    state: &mut State,
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    removal: &WorktreeRemoval,
    pane: &ShutdownPane,
) -> Result<bool, Error> {
    state.reload(docs).await?;
    let workspace = state.workspace();
    if !workspace.pending_worktree_remove.contains(removal) {
        return Ok(false);
    }
    let Some(target) = pane.target(workspace) else {
        return Ok(false);
    };
    if !can_restore(docs, terminals, &target).await? {
        return Ok(false);
    }
    let place = |space: &Space| {
        if let Some(member) = &space.worktree
            && !removal.belongs(space)
        {
            return (member.checkout_path.clone(), member.machine.clone());
        }
        let cwd = if removal.belongs(space) {
            Some(&pane.cwd)
        } else {
            space.cwd.as_ref()
        };
        let machine = probe::machine_of(&pane.terminal).map(|(name, _)| name.to_string());
        (cwd.cloned().unwrap_or_else(|| pane.cwd.clone()), machine)
    };
    let space = workspace
        .space(target.space_id())
        .expect("pane 所属 space 存在");
    let (cwd, on) = place(space);
    let terminal = crate::app::start(
        terminals,
        Some(&cwd),
        on.as_deref(),
        std::collections::BTreeMap::new(),
    )
    .await
    .map_err(|error| removal.error(format!("{} 重建失败：{error}", pane.pane)))?;
    let result = state
        .mutate_checked(docs, async |workspace| {
            if !workspace.pending_worktree_remove.contains(removal) {
                return Ok(false);
            }
            let Some(
                ref target @ Target::Pane {
                    ref space,
                    ref tab,
                    pane: ref id,
                    ..
                },
            ) = pane.target(workspace)
            else {
                return Ok(false);
            };
            if workspace.space(space).map(&place) != Some((cwd.clone(), on.clone())) {
                return Err(OpError::TargetChanged(id.clone()).into());
            }
            if !can_restore(docs, terminals, target).await? {
                return Ok(false);
            }
            let tab = workspace.tab_mut(space, tab).expect("pane 所属 tab 存在");
            let leaf = leaf_mut(&mut tab.tree, id).expect("pane 仍存在");
            leaf.terminal.clone_from(&terminal.address);
            Ok(true)
        })
        .await;
    if !matches!(result, Ok(true)) {
        let target = Target::Pane {
            space: target.space_id().into(),
            tab: String::new(),
            pane: pane.pane.clone(),
            terminal: terminal.address,
            created_ms: Some(terminal.created_ms),
        };
        close::terminate(docs, terminals, &target)
            .await
            .map_err(|error| removal.error(error))?;
    }
    result
}

async fn can_restore(
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    target: &Target,
) -> Result<bool, Error> {
    match close::terminal_record(terminals, target, false).await {
        Ok(record) if record.as_ref().is_none_or(|record| record.state == "finished") => {
            let app = close::read_app(docs, std::slice::from_ref(target)).await?;
            Ok(close::app_owns(&app, target))
        }
        Ok(_) | Err(Error::Op(OpError::TargetChanged(_))) => Ok(false),
        Err(error) => Err(error),
    }
}

async fn restore_after_failure(
    state: &mut State,
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    removal: &WorktreeRemoval,
    reason: String,
) -> String {
    match finish(state, docs, terminals, removal, false).await {
        Ok(restored) if restored.is_empty() => reason,
        Ok(restored) => format!("{reason}。已重建 pane {} 的终端", restored.join("、")),
        Err(error) => format!("{reason}。重建终端失败：{error}"),
    }
}

fn pending_mut<'a>(
    workspace: &'a mut Workspace,
    removal: &WorktreeRemoval,
) -> Result<&'a mut WorktreeRemoval, Error> {
    workspace
        .pending_worktree_remove
        .iter_mut()
        .find(|pending| *pending == removal)
        .ok_or_else(|| removal.error("删除操作已变化"))
}

fn recovery_deadline() -> u64 {
    now_ms().saturating_add(RECOVERY_DELAY_MS)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
