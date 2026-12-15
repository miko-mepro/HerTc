//! 关闭确认、终端终止与失败后的结构恢复。

use std::collections::{BTreeMap, BTreeSet};

use hc_proto::terminal::Terminal;
use hertc_engine::{
    document::{self, Documents},
    terminal::Terminals,
};

use crate::workspace::adopt::{self, AppStructure, Inventory, is_app_block_id, is_app_space_id, is_app_tab_id};
use crate::workspace::model::{Leaf, Node, PaneEntry, Split, Tab, Workspace};
use crate::workspace::ops::{OpError, Target};
use crate::workspace::state::{self, Error, State};
use crate::workspace::sync::{SharedMember, SharedOpKind};
use crate::workspace::worktree;
use crate::worktree::model::WorktreeSpaceMembership;

/// 关闭操作发起时的对象和成员范围。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseRequest {
    target: Target,
    panes: Vec<Target>,
    scope: Scope,
    group: BTreeMap<String, WorktreeSpaceMembership>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Space,
    Tab,
    Pane,
}

impl CloseRequest {
    /// 按当前结构捕获关闭目标及其 pane。
    pub fn from_workspace(workspace: &Workspace, target: Target) -> Result<Self, OpError> {
        Self::from_memberships(workspace, target, &worktree::explicit_memberships(workspace))
    }

    fn from_memberships(
        workspace: &Workspace,
        target: Target,
        memberships: &BTreeMap<String, WorktreeSpaceMembership>,
    ) -> Result<Self, OpError> {
        target.validate(workspace)?;
        let scope = Self::scope(workspace, &target);
        let group = if scope == Scope::Space {
            worktree::close_group(target.space_id(), memberships)
        } else {
            BTreeMap::new()
        };
        let mut request = CloseRequest {
            target,
            panes: Vec::new(),
            scope,
            group,
        };
        request.panes = if matches!(request.target, Target::Pane { .. }) && request.group.is_empty() {
            vec![request.target.clone()]
        } else {
            request
                .entries(workspace)
                .map(|entry| Target::Pane {
                    space: entry.space.to_string(),
                    tab: entry.tab.to_string(),
                    pane: entry.pane.to_string(),
                    terminal: entry.terminal.to_string(),
                    created_ms: None,
                })
                .collect()
        };
        Ok(request)
    }

    /// 界面显示的待关闭 pane 数。
    pub fn pane_count(&self) -> usize {
        self.panes.len()
    }

    /// 确认范围内的 worktree group 成员数。
    pub fn worktree_group_len(&self) -> usize {
        self.group.len()
    }

    /// 对应的 space。最后一个 tab 或 pane 被关闭时同时关闭其 space。
    pub fn space_id(&self) -> &str {
        self.target.space_id()
    }

    /// 关闭会移除整个 space 时先确认。
    pub fn needs_confirmation(&self) -> bool {
        self.scope == Scope::Space
    }

    fn scope(workspace: &Workspace, target: &Target) -> Scope {
        let last_tab = workspace
            .space(target.space_id())
            .is_some_and(|space| space.tabs.len() == 1);
        match target {
            Target::Pane { space, tab, .. }
                if workspace
                    .tab(space, tab)
                    .is_some_and(|tab| matches!(tab.tree, Node::Split(_))) =>
            {
                Scope::Pane
            }
            Target::Space(_) => Scope::Space,
            _ if last_tab => Scope::Space,
            _ => Scope::Tab,
        }
    }

    fn entries<'a>(&self, workspace: &'a Workspace) -> impl Iterator<Item = PaneEntry<'a>> {
        workspace
            .ordered_panes()
            .into_iter()
            .filter(|entry| {
                if !self.group.is_empty() {
                    return self.group.contains_key(entry.space);
                }
                match &self.target {
                    Target::Space(space) => entry.space == space,
                    Target::Tab { space, tab } => entry.space == space && entry.tab == tab,
                    Target::Pane { space, tab, pane, .. } => {
                        entry.space == space && entry.tab == tab && entry.pane == pane
                    }
                }
            })
    }

    fn validate(&self, workspace: &Workspace) -> Result<(), OpError> {
        self.target.validate(workspace)?;
        for pane in &self.panes {
            pane.validate(workspace)?;
        }
        if self.entries(workspace).count() != self.panes.len()
            || self.scope != Self::scope(workspace, &self.target)
        {
            return Err(OpError::TargetChanged(self.target.id().to_string()));
        }
        Ok(())
    }
}

/// 关闭失败的终端及其实际引用状态。
#[derive(Debug)]
pub struct CloseFailure {
    terminal: String,
    reason: String,
    restored: bool,
}

/// 关闭操作失败或部分完成。
#[derive(Debug)]
pub enum CloseError {
    /// 结构读取或提交失败。
    State(Error),
    /// 结构已提交，按终止结果报告各终端及恢复情况。
    Terminals {
        closed: Vec<String>,
        failed: Vec<CloseFailure>,
        recovery: Option<Error>,
    },
}

impl std::fmt::Display for CloseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::State(error) => write!(f, "{error}"),
            Self::Terminals {
                closed,
                failed,
                recovery,
            } => {
                if !closed.is_empty() {
                    write!(f, "已关闭 {}。", closed.join("、"))?;
                }
                for failure in failed {
                    write!(f, "{}：{}", failure.terminal, failure.reason)?;
                    if failure.restored {
                        write!(f, "，已恢复引用")?;
                    }
                    write!(f, "。")?;
                }
                if let Some(error) = recovery {
                    write!(f, "恢复引用失败：{error}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for CloseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::State(error) => Some(error),
            Self::Terminals { recovery, .. } => recovery.as_ref().map(|error| error as _),
        }
    }
}

/// 记录关闭范围，并从 core 取得每个成员的终端身份。
pub async fn capture(
    workspace: &Workspace,
    terminals: &Terminals<'_>,
    target: Target,
) -> Result<CloseRequest, Error> {
    target.validate(workspace)?;
    let mut request = if CloseRequest::scope(workspace, &target) == Scope::Space {
        let memberships = worktree::close_memberships(workspace, terminals, target.space_id()).await?;
        CloseRequest::from_memberships(workspace, target, &memberships)?
    } else {
        CloseRequest::from_workspace(workspace, target)?
    };
    state::capture_terminal(terminals, &mut request.target).await?;
    for target in &mut request.panes {
        state::capture_terminal(terminals, target).await?;
    }
    Ok(request)
}

/// 先提交引用变更，再终止已确认范围内的终端。
pub async fn execute(
    state: &mut State,
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    request: &CloseRequest,
) -> Result<(), CloseError> {
    let (before, removed, shared_members) = state
        .mutate_checked(docs, async |workspace| {
            request.validate(workspace)?;
            if request.scope == Scope::Space {
                let memberships = worktree::close_memberships(workspace, terminals, request.space_id()).await?;
                if worktree::close_group(request.space_id(), &memberships) != request.group {
                    return Err(OpError::TargetChanged(request.space_id().to_string()).into());
                }
            }
            let app = read_app(docs, &request.panes).await?;
            for target in &request.panes {
                if !app_owns(&app, target) {
                    return Err(OpError::TargetChanged(target.id().to_string()).into());
                }
                terminal_record(terminals, target, true).await?;
            }
            let before = workspace.clone();
            let shared_members = collect_shared_members(&before, &request.panes);
            for member in &shared_members {
                if !workspace.pending_close.contains(member) {
                    workspace.pending_close.push(member.clone());
                }
            }
            if request.group.is_empty() {
                match &request.target {
                    Target::Space(space) => workspace.close_space(space)?,
                    Target::Tab { space, tab } => workspace.close_tab(space, tab)?,
                    Target::Pane { space, tab, pane, .. } => workspace.close_pane(space, tab, pane)?,
                };
            } else {
                for space in request.group.keys() {
                    workspace.close_space(space)?;
                }
            }
            workspace.prune_adoptions();
            Ok((before, workspace.clone(), shared_members))
        })
        .await
        .map_err(CloseError::State)?;

    let mut closed = Vec::new();
    let mut failed = Vec::new();
    let mut attempted = BTreeSet::new();
    for target in &request.panes {
        let Target::Pane { terminal, .. } = target else {
            continue;
        };
        if !attempted.insert(terminal) {
            continue;
        }
        match terminate(docs, terminals, target).await {
            Ok(()) => closed.push(terminal.clone()),
            Err(reason) => failed.push(CloseFailure {
                terminal: terminal.clone(),
                reason,
                restored: false,
            }),
        }
    }
    if failed.is_empty() {
        if let Err(error) = state
            .mutate_checked(docs, async |workspace| {
                finalize_close(workspace, &shared_members, &closed);
                Ok(())
            })
            .await
        {
            return Err(CloseError::State(error));
        }
        return Ok(());
    }
    let recovery = match state
        .mutate_checked(docs, async |workspace| {
            let app = read_app(docs, &request.panes).await?;
            let referenced: BTreeSet<_> = workspace
                .panes()
                .into_iter()
                .map(|(_, terminal)| terminal)
                .collect();
            let mut recoverable = BTreeSet::new();
            for target in &request.panes {
                let Target::Pane { terminal, .. } = target else {
                    continue;
                };
                if !failed.iter().any(|failure| failure.terminal == *terminal)
                    || referenced.contains(terminal.as_str())
                    || !app_owns(&app, target)
                {
                    continue;
                }
                match terminal_record(terminals, target, false).await {
                    Ok(Some(record)) if record.state != "finished" => {
                        recoverable.insert(terminal.clone());
                    }
                    Ok(_) | Err(Error::Op(OpError::TargetChanged(_))) => {}
                    Err(error) => return Err(error),
                }
            }
            finalize_close(workspace, &shared_members, &closed);
            Ok(restore(
                workspace,
                &before,
                &removed,
                &request.panes,
                &recoverable,
            ))
        })
        .await
    {
        Ok(restored) => {
            for failure in &mut failed {
                failure.restored = restored.contains(&failure.terminal);
            }
            None
        }
        Err(error) => Some(error),
    };
    Err(CloseError::Terminals {
        closed,
        failed,
        recovery,
    })
}

fn collect_shared_members(workspace: &Workspace, targets: &[Target]) -> Vec<SharedMember> {
    let mut out = Vec::new();
    for target in targets {
        let Target::Pane { space, tab, pane, terminal, created_ms } = target else {
            continue;
        };
        if terminal.contains('/') || !is_app_space_id(space) || !is_app_tab_id(tab) {
            continue;
        }
        let Some(leaf) = workspace.tab(space, tab).and_then(|tab| tab.tree.leaf(pane)) else {
            continue;
        };
        if leaf.overlay.is_some() {
            continue;
        }
        out.push(SharedMember {
            terminal: terminal.clone(),
            created_ms: *created_ms,
            space: Some(space.clone()),
            tab: Some(tab.clone()),
            pane: Some(pane.clone()),
        });
    }
    out
}

pub(crate) fn finalize_close(workspace: &mut Workspace, members: &[SharedMember], closed: &[String]) {
    let request_terms: BTreeSet<&str> = members.iter().map(|m| m.terminal.as_str()).collect();
    workspace
        .pending_close
        .retain(|member| !request_terms.contains(member.terminal.as_str()));
    let closed_members: Vec<SharedMember> = members
        .iter()
        .filter(|member| closed.iter().any(|terminal| terminal == &member.terminal))
        .cloned()
        .collect();
    if closed_members.is_empty() {
        return;
    }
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
    let fresh: Vec<SharedMember> = closed_members
        .into_iter()
        .filter(|member| !already.contains(&member.terminal))
        .collect();
    if !fresh.is_empty() {
        workspace.push_shared_op(SharedOpKind::Close { members: fresh });
    }
}

pub(super) async fn terminate(
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    target: &Target,
) -> Result<(), String> {
    let Some(record) = get_live(terminals, target).await? else {
        return Ok(());
    };
    check_ownership(docs, target).await?;
    match terminals.kill(&record.address).await {
        Ok(ended) if ended.created_ms == record.created_ms && ended.state == "finished" => Ok(()),
        Err(error) if error.is_not_found() => Ok(()),
        result => match get_live(terminals, target).await {
            Ok(None) => Ok(()),
            Err(error) => Err(error),
            Ok(Some(_)) => Err(match result {
                Ok(_) => "终端仍在运行".to_string(),
                Err(error) => error.to_string(),
            }),
        },
    }
}

async fn get_live(terminals: &Terminals<'_>, target: &Target) -> Result<Option<Terminal>, String> {
    terminal_record(terminals, target, false)
        .await
        .map(|record| record.filter(|record| record.state != "finished"))
        .map_err(|error| error.to_string())
}

pub(super) async fn terminal_record(
    terminals: &Terminals<'_>,
    target: &Target,
    require_present: bool,
) -> Result<Option<Terminal>, Error> {
    let Target::Pane {
        pane,
        terminal,
        created_ms,
        ..
    } = target
    else {
        unreachable!("关闭成员为 pane")
    };
    match terminals.get(terminal).await {
        Ok(record) if record.address == *terminal && Some(record.created_ms) == *created_ms => {
            Ok(Some(record))
        }
        Err(error) if error.is_not_found() && (!require_present || created_ms.is_none()) => {
            Ok(None)
        }
        Err(error) if !error.is_not_found() => Err(Error::Terminal(error)),
        _ => Err(OpError::TargetChanged(pane.clone()).into()),
    }
}

pub(super) async fn read_app(docs: &Documents<'_>, targets: &[Target]) -> Result<AppStructure, Error> {
    let inventory = Inventory::from_addresses(targets.iter().filter_map(|target| match target {
        Target::Pane { terminal, .. } => Some(terminal.as_str()),
        _ => None,
    }));
    let doc = docs
        .read(state::APP_DOC)
        .await
        .map_err(|error| Error::Document(document::Error::Call(error)))?;
    Ok(adopt::read(&doc.value, &inventory))
}

pub(super) fn app_owns(app: &AppStructure, target: &Target) -> bool {
    let Target::Pane {
        space,
        tab,
        pane,
        terminal,
        ..
    } = target
    else {
        unreachable!("关闭成员为 pane")
    };
    for owner_space in &app.spaces {
        for owner_tab in &owner_space.tabs {
            let mut panes = Vec::new();
            owner_tab.tree.panes(&mut panes);
            if panes.iter().any(|(_, address)| *address == terminal) {
                return owner_space.id == *space
                    && owner_tab.id == *tab
                    && owner_tab.tree.terminal(pane) == Some(terminal);
            }
        }
    }
    !is_app_block_id(pane)
}

async fn check_ownership(docs: &Documents<'_>, target: &Target) -> Result<(), String> {
    let Target::Pane { terminal, .. } = target else {
        unreachable!("关闭成员为 pane")
    };
    let doc = docs
        .read(state::DOC)
        .await
        .map_err(|error| error.to_string())?;
    let workspace: Workspace =
        serde_json::from_value(doc.value).map_err(|error| error.to_string())?;
    if workspace
        .panes()
        .iter()
        .any(|(_, address)| *address == terminal)
    {
        return Err("终端已由当前结构引用".to_string());
    }
    let app = read_app(docs, std::slice::from_ref(target))
        .await
        .map_err(|error| error.to_string())?;
    if !app_owns(&app, target) {
        return Err("终端的 herdr-app 归属已变化".to_string());
    }
    Ok(())
}

fn restore(
    workspace: &mut Workspace,
    before: &Workspace,
    removed: &Workspace,
    members: &[Target],
    recoverable: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut restored = BTreeSet::new();
    let mut panes: BTreeSet<String> = workspace
        .panes()
        .iter()
        .map(|(pane, _)| pane.to_string())
        .collect();
    let mut terminals: BTreeSet<String> = workspace
        .panes()
        .iter()
        .map(|(_, terminal)| terminal.to_string())
        .collect();
    let mut tabs: BTreeSet<String> = workspace
        .spaces
        .iter()
        .flat_map(|space| space.tabs.iter().map(|tab| tab.id.clone()))
        .collect();

    for old_space in &before.spaces {
        let kept = removed.space(&old_space.id).is_some();
        let existing = workspace
            .spaces
            .iter()
            .position(|space| space.id == old_space.id);
        if kept != existing.is_some() {
            continue;
        }
        let mut space = existing
            .map(|index| workspace.spaces[index].clone())
            .unwrap_or_else(|| {
                let mut space = old_space.clone();
                space.tabs.clear();
                space
            });
        let mut changed = false;
        for old_tab in &old_space.tabs {
            let Some(tree) = old_tab.tree.clone().retain_panes(&|leaf| {
                recoverable.contains(&leaf.terminal)
                    && !terminals.contains(&leaf.terminal)
                    && !panes.contains(&leaf.pane)
                    && members.iter().any(|target| {
                        matches!(target,
                        Target::Pane { space, tab, pane, terminal, .. }
                            if *space == old_space.id && *tab == old_tab.id
                                && *pane == leaf.pane && *terminal == leaf.terminal)
                    })
            }) else {
                continue;
            };
            if let Some(tab) = space.tabs.iter_mut().find(|tab| tab.id == old_tab.id) {
                let Some(detached) = removed.tab(&space.id, &tab.id) else {
                    continue;
                };
                let Node::Leaf(leaf) = &tree else { continue };
                if tab.tree == detached.tree {
                    tab.tree = old_tab.tree.clone();
                } else if !restore_leaf(&mut tab.tree, &old_tab.tree, leaf) {
                    continue;
                }
                if tab.focus == detached.focus {
                    tab.preserve_focus(old_tab);
                }
                if tab.zoomed == detached.zoomed {
                    tab.zoomed = old_tab.zoomed;
                }
            } else {
                if removed.tab(&space.id, &old_tab.id).is_some() || tabs.contains(&old_tab.id) {
                    continue;
                }
                let mut tab = Tab {
                    tree: tree.clone(),
                    ..old_tab.clone()
                };
                if tab.tree.terminal(&tab.focus).is_none() {
                    tab.focus = tab.tree.first_pane().unwrap_or_default().to_string();
                }
                tab.zoomed &= matches!(tab.tree, Node::Split(_));
                tabs.insert(tab.id.clone());
                space
                    .tabs
                    .insert((tab.order as usize).min(space.tabs.len()), tab);
            }
            changed = true;
            let mut restored_panes = Vec::new();
            tree.panes(&mut restored_panes);
            for (pane, terminal) in restored_panes {
                panes.insert(pane.to_string());
                terminals.insert(terminal.to_string());
                restored.insert(terminal.to_string());
            }
            if let Some(adoption) = before.adoptions.get(&old_tab.id) {
                workspace
                    .adoptions
                    .entry(old_tab.id.clone())
                    .or_insert_with(|| adoption.clone());
            }
        }
        if !changed {
            continue;
        }
        for (index, tab) in space.tabs.iter_mut().enumerate() {
            tab.set_order(index as u32);
        }
        if let Some(adoption) = before.adoptions.get(&space.id) {
            workspace
                .adoptions
                .entry(space.id.clone())
                .or_insert_with(|| adoption.clone());
        }
        match existing {
            Some(index) => workspace.spaces[index] = space,
            None => workspace
                .spaces
                .insert((space.order as usize).min(workspace.spaces.len()), space),
        }
    }
    if !restored.is_empty() {
        for (index, space) in workspace.spaces.iter_mut().enumerate() {
            space.order = index as u32;
        }
    }
    restored
}

fn restore_leaf(tree: &mut Node, before: &Node, leaf: &Leaf) -> bool {
    let Node::Split(split) = before else {
        return false;
    };
    let first = split.a.terminal(&leaf.pane).is_some();
    let (branch, sibling) = if first {
        (&split.a, &split.b)
    } else {
        (&split.b, &split.a)
    };
    if restore_leaf(tree, branch, leaf) {
        return true;
    }
    let mut siblings = Vec::new();
    sibling.panes(&mut siblings);
    for (pane, terminal) in siblings {
        if insert_beside(tree, pane, terminal, leaf, split, first) {
            return true;
        }
    }
    false
}

fn insert_beside(
    tree: &mut Node,
    pane: &str,
    terminal: &str,
    leaf: &Leaf,
    original: &Split,
    first: bool,
) -> bool {
    match tree {
        Node::Leaf(anchor) if anchor.pane == pane && anchor.terminal == terminal => {
            let anchor = Node::Leaf(anchor.clone());
            let restored = Node::Leaf(leaf.clone());
            let (a, b) = if first {
                (restored, anchor)
            } else {
                (anchor, restored)
            };
            *tree = Node::Split(Split {
                dir: original.dir,
                ratio: original.ratio,
                a: Box::new(a),
                b: Box::new(b),
            });
            true
        }
        Node::Split(split) => {
            insert_beside(&mut split.a, pane, terminal, leaf, original, first)
                || insert_beside(&mut split.b, pane, terminal, leaf, original, first)
        }
        Node::Leaf(_) => false,
    }
}
