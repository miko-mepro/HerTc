//! 共享 `herdr-app` 文档的本地待同步操作、原始 JSON 局部修改与升级核对。
//!
//! 本地操作先在 `hertc.state` 同次 CAS 中记录待同步操作，后台任务再在原始
//! `herdr-app` JSON 上按稳定身份应用并 CAS 提交；不把本地结构序列化回共享文档。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::workspace::adopt::{
    AppStructure, is_adopted_pane_id, is_app_pane_id, is_app_space_id, is_app_tab_id,
    new_app_node_id, new_app_pane_id,
};
use crate::workspace::model::{Dir, Leaf, Node, Space, Tab, Workspace};

/// 共享文档里一个成员的稳定身份。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedMember {
    pub terminal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
}

impl SharedMember {
    pub fn terminal(terminal: &str) -> Self {
        Self {
            terminal: terminal.to_string(),
            created_ms: None,
            space: None,
            tab: None,
            pane: None,
        }
    }
}

/// 一条待同步的普通共享操作，按 `seq` 排序重放。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SharedOp {
    pub seq: u64,
    pub kind: SharedOpKind,
}

/// 共享操作种类与重放所需的前值、目标和身份。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SharedOpKind {
    CreateSpace {
        space: String,
        tab: String,
        block: String,
        terminal: String,
        folder: Option<String>,
        name: String,
        tab_name: String,
        position: usize,
    },
    CreateTab {
        space: String,
        tab: String,
        block: String,
        terminal: String,
        name: String,
        position: usize,
    },
    Split {
        space: String,
        tab: String,
        target_terminal: String,
        block: String,
        terminal: String,
        dir: Dir,
        ratio: f32,
    },
    RenameSpace {
        space: String,
        before: String,
        name: String,
    },
    RenameTab {
        space: String,
        tab: String,
        before: String,
        name: String,
    },
    MoveSpace {
        space: String,
        before_prev: Option<String>,
        before_next: Option<String>,
        after_prev: Option<String>,
        after_next: Option<String>,
        after_index: usize,
    },
    MoveTab {
        space: String,
        tab: String,
        before_prev: Option<String>,
        before_next: Option<String>,
        after_prev: Option<String>,
        after_next: Option<String>,
        after_index: usize,
    },
    Swap {
        space: String,
        tab: String,
        terminal_a: String,
        terminal_b: String,
        a_before_b: bool,
    },
    Resize {
        space: String,
        tab: String,
        a: Vec<String>,
        b: Vec<String>,
        before: f32,
        ratio: f32,
    },
    Close {
        members: Vec<SharedMember>,
    },
    Where {
        terminal: String,
        value: String,
        before: Option<String>,
    },
}

impl SharedOpKind {
    /// 状态行里的目标与操作说明。
    pub fn summary(&self) -> String {
        match self {
            Self::CreateSpace { space, .. } => format!("创建 space {space}"),
            Self::CreateTab { space, tab, .. } => format!("在 {space} 创建 tab {tab}"),
            Self::Split { tab, terminal, .. } => format!("在 {tab} 分屏 {terminal}"),
            Self::RenameSpace { space, name, .. } => format!("重命名 space {space} 为 {name}"),
            Self::RenameTab { tab, name, .. } => format!("重命名 tab {tab} 为 {name}"),
            Self::MoveSpace { space, .. } => format!("移动 space {space}"),
            Self::MoveTab { tab, .. } => format!("移动 tab {tab}"),
            Self::Swap {
                tab,
                terminal_a,
                terminal_b,
                ..
            } => {
                format!("在 {tab} 交换 {terminal_a} 与 {terminal_b}")
            }
            Self::Resize { tab, .. } => format!("在 {tab} 调整比例"),
            Self::Close { members } => format!(
                "清理 {}",
                members
                    .iter()
                    .map(|member| member.terminal.as_str())
                    .collect::<Vec<_>>()
                    .join("、")
            ),
            Self::Where { terminal, .. } => format!("更新 {terminal} 的 where"),
        }
    }

    pub fn is_where(&self) -> bool {
        matches!(self, Self::Where { .. })
    }
}

impl Workspace {
    pub fn shared_seq(&self) -> u64 {
        self.shared_seq.unwrap_or(0)
    }

    pub fn next_shared_seq(&mut self) -> u64 {
        let next = self.shared_seq() + 1;
        self.shared_seq = Some(next);
        next
    }

    pub fn push_shared_op(&mut self, kind: SharedOpKind) -> u64 {
        let seq = self.next_shared_seq();
        self.pending_shared.push(SharedOp { seq, kind });
        seq
    }

    /// 每个 terminal 只保留最新的 where。
    pub fn queue_where(&mut self, updates: &[(String, String, Option<String>)]) {
        for (terminal, value, before) in updates {
            if value.is_empty() {
                continue;
            }
            if let Some(op) = self.pending_shared.iter_mut().find(
                |op| matches!(&op.kind, SharedOpKind::Where { terminal: t, .. } if t == terminal),
            ) {
                if let SharedOpKind::Where { value: old, .. } = &mut op.kind {
                    *old = value.clone();
                }
                continue;
            }
            self.push_shared_op(SharedOpKind::Where {
                terminal: terminal.clone(),
                value: value.clone(),
                before: before.clone(),
            });
        }
    }

    pub fn pending_doc_ops(&self) -> usize {
        self.pending_shared
            .iter()
            .filter(|op| !op.kind.is_where())
            .count()
    }

    pub fn pending_where_ops(&self) -> usize {
        self.pending_shared
            .iter()
            .filter(|op| op.kind.is_where())
            .count()
    }

    pub fn sync_fingerprint(&self) -> (u64, usize, usize) {
        (
            self.shared_seq(),
            self.pending_doc_ops(),
            self.pending_where_ops(),
        )
    }

    /// 移除后台任务已确认（写入或判定完成）的精确操作。
    pub fn remove_resolved_ops(&mut self, resolved: &[SharedOp]) -> bool {
        let before = self.pending_shared.len();
        for item in resolved {
            if let SharedOpKind::Resize { ratio, .. } = &item.kind
                && let Some(newer) = self
                    .pending_shared
                    .iter_mut()
                    .find(|op| op.seq == item.seq && *op != item)
                && let SharedOpKind::Resize { before, .. } = &mut newer.kind
            {
                *before = *ratio;
            }
        }
        self.pending_shared
            .retain(|op| !resolved.iter().any(|item| item == op));
        self.pending_shared.len() != before
    }
}

/// 本地树中一个普通共享对象是否属于可发布范围。
fn ordinary_terminal(terminal: &str, leaf: &Leaf) -> bool {
    !terminal.contains('/') && leaf.overlay.is_none()
}

fn ordinary_space(space: &Space) -> bool {
    is_app_space_id(&space.id)
        && !space.tabs.is_empty()
        && space.tabs.iter().all(|tab| {
            is_app_tab_id(&tab.id)
                && tab_leaves(tab)
                    .iter()
                    .all(|leaf| ordinary_terminal(&leaf.terminal, leaf))
        })
}

fn ordinary_tab(space: &Space, tab: &Tab) -> bool {
    is_app_space_id(&space.id)
        && is_app_tab_id(&tab.id)
        && tab_leaves(tab)
            .iter()
            .all(|leaf| ordinary_terminal(&leaf.terminal, leaf))
}

fn tab_leaves(tab: &Tab) -> Vec<&Leaf> {
    let mut leaves = Vec::new();
    collect_leaves_ref(&tab.tree, &mut leaves);
    leaves
}

fn collect_leaves_ref<'a>(node: &'a Node, out: &mut Vec<&'a Leaf>) {
    match node {
        Node::Leaf(leaf) => out.push(leaf),
        Node::Split(split) => {
            collect_leaves_ref(&split.a, out);
            collect_leaves_ref(&split.b, out);
        }
    }
}

fn all_terminals(workspace: &Workspace) -> BTreeSet<String> {
    workspace
        .spaces
        .iter()
        .flat_map(|space| space.tabs.iter())
        .flat_map(tab_leaves)
        .map(|leaf| leaf.terminal.clone())
        .collect()
}

fn find_space<'a>(workspace: &'a Workspace, id: &str) -> Option<&'a Space> {
    workspace.spaces.iter().find(|space| space.id == id)
}

fn find_space_tab<'a>(
    workspace: &'a Workspace,
    space_id: &str,
    tab_id: &str,
) -> Option<(&'a Space, &'a Tab)> {
    let space = find_space(workspace, space_id)?;
    let tab = space.tabs.iter().find(|tab| tab.id == tab_id)?;
    Some((space, tab))
}

fn block_for(pane: &str) -> String {
    if is_app_pane_id(pane) || is_adopted_pane_id(pane) {
        pane.to_string()
    } else {
        new_app_pane_id()
    }
}

fn neighbors(list: &[String], id: &str) -> (Option<String>, Option<String>) {
    let Some(index) = list.iter().position(|item| item == id) else {
        return (None, None);
    };
    (
        index.checked_sub(1).and_then(|i| list.get(i).cloned()),
        list.get(index + 1).cloned(),
    )
}

fn make_member(space: &Space, tab: &Tab, leaf: &Leaf) -> SharedMember {
    SharedMember {
        terminal: leaf.terminal.clone(),
        created_ms: None,
        space: Some(space.id.clone()),
        tab: Some(tab.id.clone()),
        pane: Some(leaf.pane.clone()),
    }
}

/// 从一次本地变更生成待同步操作；只记录普通共享对象的结构操作。
pub fn record_local_changes(workspace: &mut Workspace, before: &Workspace) {
    let after_terms = all_terminals(workspace);
    let closing: BTreeSet<String> = workspace
        .pending_close
        .iter()
        .map(|member| member.terminal.clone())
        .collect();

    let before_spaces: BTreeSet<&str> = before
        .spaces
        .iter()
        .map(|space| space.id.as_str())
        .collect();

    // 关闭：本地已移除且不在两阶段关闭待核实列表中的普通共享终端。
    let mut closed_members = Vec::new();
    for space in &before.spaces {
        if !is_app_space_id(&space.id) {
            continue;
        }
        for tab in &space.tabs {
            if !is_app_tab_id(&tab.id) {
                continue;
            }
            for leaf in tab_leaves(tab) {
                if ordinary_terminal(&leaf.terminal, leaf)
                    && !after_terms.contains(&leaf.terminal)
                    && !closing.contains(&leaf.terminal)
                {
                    let mut member = make_member(space, tab, leaf);
                    member.created_ms = before.shared_created.get(&leaf.terminal).copied();
                    closed_members.push(member);
                }
            }
        }
    }
    let mut ops = Vec::new();
    if !closed_members.is_empty() {
        ops.push(SharedOpKind::Close {
            members: closed_members,
        });
    }

    let mut covered = BTreeSet::new();

    // 新建 space / tab / pane。
    for space in &workspace.spaces {
        if !is_app_space_id(&space.id) {
            continue;
        }
        if !before_spaces.contains(space.id.as_str()) {
            if !ordinary_space(space) {
                continue;
            }
            let position = workspace
                .spaces
                .iter()
                .position(|item| item.id == space.id)
                .unwrap_or(workspace.spaces.len());
            if let Some(tab) = space.tabs.first() {
                let leaves = tab_leaves(tab);
                if let Some(first) = leaves.first() {
                    let name = if space.custom_label {
                        space.label.trim().to_string()
                    } else {
                        String::new()
                    };
                    let tab_name = if tab.custom_label {
                        tab.label.trim().to_string()
                    } else {
                        String::new()
                    };
                    ops.push(SharedOpKind::CreateSpace {
                        space: space.id.clone(),
                        tab: tab.id.clone(),
                        block: block_for(&first.pane),
                        terminal: first.terminal.clone(),
                        folder: space.cwd.clone(),
                        name,
                        tab_name,
                        position,
                    });
                    covered.insert(first.terminal.clone());
                    for leaf in leaves.iter().skip(1) {
                        ops.push(SharedOpKind::Split {
                            space: space.id.clone(),
                            tab: tab.id.clone(),
                            target_terminal: first.terminal.clone(),
                            block: block_for(&leaf.pane),
                            terminal: leaf.terminal.clone(),
                            dir: Dir::H,
                            ratio: 0.5,
                        });
                        covered.insert(leaf.terminal.clone());
                    }
                    for extra in space.tabs.iter().skip(1) {
                        let extra_leaves = tab_leaves(extra);
                        if let Some(extra_first) = extra_leaves.first() {
                            let tab_position = space
                                .tabs
                                .iter()
                                .position(|t| t.id == extra.id)
                                .unwrap_or(0);
                            let tab_name = if extra.custom_label {
                                extra.label.trim().to_string()
                            } else {
                                String::new()
                            };
                            ops.push(SharedOpKind::CreateTab {
                                space: space.id.clone(),
                                tab: extra.id.clone(),
                                block: block_for(&extra_first.pane),
                                terminal: extra_first.terminal.clone(),
                                name: tab_name,
                                position: tab_position,
                            });
                            covered.insert(extra_first.terminal.clone());
                            for leaf in extra_leaves.iter().skip(1) {
                                ops.push(SharedOpKind::Split {
                                    space: space.id.clone(),
                                    tab: extra.id.clone(),
                                    target_terminal: extra_first.terminal.clone(),
                                    block: block_for(&leaf.pane),
                                    terminal: leaf.terminal.clone(),
                                    dir: Dir::H,
                                    ratio: 0.5,
                                });
                                covered.insert(leaf.terminal.clone());
                            }
                        }
                    }
                }
            }
            continue;
        }
        let Some(old_space) = find_space(before, &space.id) else {
            continue;
        };
        // 已有 space 中新建的 tab。
        for tab in &space.tabs {
            if !ordinary_tab(space, tab) || old_space.tabs.iter().any(|old| old.id == tab.id) {
                continue;
            }
            let leaves = tab_leaves(tab);
            let Some(first) = leaves.first() else {
                continue;
            };
            let position = space
                .tabs
                .iter()
                .position(|item| item.id == tab.id)
                .unwrap_or(0);
            let name = if tab.custom_label {
                tab.label.trim().to_string()
            } else {
                String::new()
            };
            ops.push(SharedOpKind::CreateTab {
                space: space.id.clone(),
                tab: tab.id.clone(),
                block: block_for(&first.pane),
                terminal: first.terminal.clone(),
                name,
                position,
            });
            covered.insert(first.terminal.clone());
            for leaf in leaves.iter().skip(1) {
                ops.push(SharedOpKind::Split {
                    space: space.id.clone(),
                    tab: tab.id.clone(),
                    target_terminal: first.terminal.clone(),
                    block: block_for(&leaf.pane),
                    terminal: leaf.terminal.clone(),
                    dir: Dir::H,
                    ratio: 0.5,
                });
                covered.insert(leaf.terminal.clone());
            }
        }
    }

    // 已有 tab 中新增 pane：从变更后的树里找以新 pane 为 b 的 split。
    for space in &workspace.spaces {
        if !is_app_space_id(&space.id) {
            continue;
        }
        for tab in &space.tabs {
            if !is_app_tab_id(&tab.id) {
                continue;
            }
            let Some((_, old_tab)) = find_space_tab(before, &space.id, &tab.id) else {
                continue;
            };
            let old_leaves: BTreeSet<String> = tab_leaves(old_tab)
                .into_iter()
                .map(|leaf| leaf.terminal.clone())
                .collect();
            for leaf in tab_leaves(tab) {
                if old_leaves.contains(&leaf.terminal)
                    || covered.contains(&leaf.terminal)
                    || !ordinary_terminal(&leaf.terminal, leaf)
                {
                    continue;
                }
                if let Some((target_terminal, dir, ratio)) = split_source(&tab.tree, &leaf.terminal)
                {
                    ops.push(SharedOpKind::Split {
                        space: space.id.clone(),
                        tab: tab.id.clone(),
                        target_terminal,
                        block: block_for(&leaf.pane),
                        terminal: leaf.terminal.clone(),
                        dir,
                        ratio,
                    });
                    covered.insert(leaf.terminal.clone());
                }
            }
        }
    }

    // 改名（显式命名）与顺序、交换、比例。
    let mut clear_adoptions = Vec::new();
    for space in &workspace.spaces {
        if !is_app_space_id(&space.id) {
            continue;
        }
        let Some(old_space) = find_space(before, &space.id) else {
            continue;
        };
        if space.custom_label
            && (space.label != old_space.label
                || !old_space.custom_label
                || before.adoptions.contains_key(&space.id)
                    && !workspace.adoptions.contains_key(&space.id))
        {
            let name = space.label.trim().to_string();
            if !name.is_empty() {
                let before = if old_space.custom_label && !before.adoptions.contains_key(&space.id)
                {
                    old_space.label.clone()
                } else {
                    workspace
                        .shared_names
                        .get(&space.id)
                        .cloned()
                        .unwrap_or_default()
                };
                ops.push(SharedOpKind::RenameSpace {
                    space: space.id.clone(),
                    before,
                    name,
                });
                clear_adoptions.push(space.id.clone());
            }
        }
        for tab in &space.tabs {
            if !is_app_tab_id(&tab.id) {
                continue;
            }
            let Some(old_tab) = old_space.tabs.iter().find(|old| old.id == tab.id) else {
                continue;
            };
            if tab.custom_label
                && (tab.label != old_tab.label
                    || !old_tab.custom_label
                    || before.adoptions.contains_key(&tab.id)
                        && !workspace.adoptions.contains_key(&tab.id))
            {
                let name = tab.label.trim().to_string();
                if !name.is_empty() {
                    let before = if old_tab.custom_label && !before.adoptions.contains_key(&tab.id)
                    {
                        old_tab.label.clone()
                    } else {
                        workspace
                            .shared_names
                            .get(&tab.id)
                            .cloned()
                            .unwrap_or_default()
                    };
                    ops.push(SharedOpKind::RenameTab {
                        space: space.id.clone(),
                        tab: tab.id.clone(),
                        before,
                        name,
                    });
                    clear_adoptions.push(tab.id.clone());
                }
            }
        }
    }
    for id in clear_adoptions {
        workspace.adoptions.remove(&id);
    }
    for kind in ops {
        workspace.push_shared_op(kind);
    }
    record_reorders(workspace, before);
    record_tab_motion(workspace, before);
}

/// 在树里找包含新终端的 split，并取另一侧的终端、方向和比例。
fn split_source(node: &Node, new_terminal: &str) -> Option<(String, Dir, f32)> {
    match node {
        Node::Leaf(_) => None,
        Node::Split(split) => {
            if let Node::Leaf(leaf) = &*split.b
                && leaf.terminal == new_terminal
            {
                if let Node::Leaf(a) = &*split.a {
                    return Some((a.terminal.clone(), split.dir, split.ratio));
                }
            }
            if let Node::Leaf(leaf) = &*split.a
                && leaf.terminal == new_terminal
            {
                if let Node::Leaf(b) = &*split.b {
                    return Some((b.terminal.clone(), split.dir, split.ratio));
                }
            }
            split_source(&split.a, new_terminal).or_else(|| split_source(&split.b, new_terminal))
        }
    }
}

fn lcs_keep(before: &[String], after: &[String]) -> BTreeSet<String> {
    let n = before.len();
    let m = after.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if before[i] == after[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut keep = BTreeSet::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if before[i] == after[j] {
            keep.insert(before[i].clone());
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    keep
}

fn record_reorders(workspace: &mut Workspace, before: &Workspace) {
    let before_space_ids: Vec<String> = before.spaces.iter().map(|s| s.id.clone()).collect();
    let after_space_ids: Vec<String> = workspace.spaces.iter().map(|s| s.id.clone()).collect();
    let mut ops = Vec::new();
    if before_space_ids != after_space_ids {
        let keep = lcs_keep(&before_space_ids, &after_space_ids);
        for (index, id) in after_space_ids.iter().enumerate() {
            if keep.contains(id) || !before_space_ids.contains(id) {
                continue;
            }
            let (before_prev, before_next) = neighbors(&before_space_ids, id);
            let (after_prev, after_next) = neighbors(&after_space_ids, id);
            ops.push(SharedOpKind::MoveSpace {
                space: id.clone(),
                before_prev,
                before_next,
                after_prev,
                after_next,
                after_index: index,
            });
        }
    }
    for space in &workspace.spaces {
        if !is_app_space_id(&space.id) {
            continue;
        }
        let Some(old_space) = find_space(before, &space.id) else {
            continue;
        };
        let before_tabs: Vec<String> = old_space.tabs.iter().map(|t| t.id.clone()).collect();
        let after_tabs: Vec<String> = space.tabs.iter().map(|t| t.id.clone()).collect();
        if before_tabs == after_tabs {
            continue;
        }
        let keep = lcs_keep(&before_tabs, &after_tabs);
        for (index, id) in after_tabs.iter().enumerate() {
            if keep.contains(id) || !before_tabs.contains(id) || !is_app_tab_id(id) {
                continue;
            }
            let (before_prev, before_next) = neighbors(&before_tabs, id);
            let (after_prev, after_next) = neighbors(&after_tabs, id);
            ops.push(SharedOpKind::MoveTab {
                space: space.id.clone(),
                tab: id.clone(),
                before_prev,
                before_next,
                after_prev,
                after_next,
                after_index: index,
            });
        }
    }
    for kind in ops {
        workspace.push_shared_op(kind);
    }
}

fn record_tab_motion(workspace: &mut Workspace, before: &Workspace) {
    let mut local_ops = Vec::new();
    for space in &workspace.spaces {
        if !is_app_space_id(&space.id) {
            continue;
        }
        let Some(old_space) = find_space(before, &space.id) else {
            continue;
        };
        for tab in &space.tabs {
            if !is_app_tab_id(&tab.id) {
                continue;
            }
            let Some(old_tab) = old_space.tabs.iter().find(|old| old.id == tab.id) else {
                continue;
            };
            if !ordinary_tab(space, tab) || !ordinary_tab(old_space, old_tab) {
                continue;
            }
            let old_terms: Vec<String> = tab_leaves(old_tab)
                .into_iter()
                .map(|l| l.terminal.clone())
                .collect();
            let new_terms: Vec<String> = tab_leaves(tab)
                .into_iter()
                .map(|l| l.terminal.clone())
                .collect();
            if old_terms.len() != new_terms.len() {
                continue;
            }
            let old_set: BTreeSet<_> = old_terms.iter().collect();
            let new_set: BTreeSet<_> = new_terms.iter().collect();
            if old_set != new_set {
                continue;
            }
            let space_id = space.id.clone();
            let tab_id = tab.id.clone();
            if same_shape(&old_tab.tree, &tab.tree) {
                let mut mismatches = Vec::new();
                for (old_leaf, new_leaf) in leaf_pairs(&old_tab.tree, &tab.tree) {
                    if old_leaf.terminal != new_leaf.terminal {
                        mismatches.push((old_leaf.terminal.clone(), new_leaf.terminal.clone()));
                    }
                }
                if mismatches.len() == 2
                    && mismatches[0].0 == mismatches[1].1
                    && mismatches[0].1 == mismatches[1].0
                {
                    let a = mismatches[0].0.clone();
                    let b = mismatches[0].1.clone();
                    let a_before_b = new_terms.iter().position(|t| *t == a)
                        < new_terms.iter().position(|t| *t == b);
                    local_ops.push(SharedOpKind::Swap {
                        space: space_id.clone(),
                        tab: tab_id.clone(),
                        terminal_a: a,
                        terminal_b: b,
                        a_before_b,
                    });
                }
                let mut ratios = Vec::new();
                collect_ratio_changes(&old_tab.tree, &tab.tree, &mut ratios);
                for (before_ratio, ratio, a, b) in ratios {
                    local_ops.push(SharedOpKind::Resize {
                        space: space_id.clone(),
                        tab: tab_id.clone(),
                        a,
                        b,
                        before: before_ratio,
                        ratio,
                    });
                }
            }
        }
    }
    for kind in local_ops {
        if let SharedOpKind::Resize { .. } = &kind {
            if let Some(last) = workspace.pending_shared.last_mut()
                && let SharedOpKind::Resize {
                    space: last_space,
                    tab: last_tab,
                    a: last_a,
                    b: last_b,
                    ratio: last_ratio,
                    ..
                } = &mut last.kind
                && let SharedOpKind::Resize {
                    space,
                    tab,
                    a,
                    b,
                    ratio,
                    ..
                } = &kind
                && last_space == space
                && last_tab == tab
                && last_a == a
                && last_b == b
            {
                *last_ratio = *ratio;
                continue;
            }
        }
        workspace.push_shared_op(kind);
    }
}

fn same_shape(a: &Node, b: &Node) -> bool {
    match (a, b) {
        (Node::Leaf(_), Node::Leaf(_)) => true,
        (Node::Split(x), Node::Split(y)) => {
            x.dir == y.dir && same_shape(&x.a, &y.a) && same_shape(&x.b, &y.b)
        }
        _ => false,
    }
}

fn leaf_pairs<'a>(a: &'a Node, b: &'a Node) -> Vec<(&'a Leaf, &'a Leaf)> {
    let mut out = Vec::new();
    fn walk<'a>(a: &'a Node, b: &'a Node, out: &mut Vec<(&'a Leaf, &'a Leaf)>) {
        match (a, b) {
            (Node::Leaf(x), Node::Leaf(y)) => out.push((x, y)),
            (Node::Split(x), Node::Split(y)) => {
                walk(&x.a, &y.a, out);
                walk(&x.b, &y.b, out);
            }
            _ => {}
        }
    }
    walk(a, b, &mut out);
    out
}

fn collect_ratio_changes(
    before: &Node,
    after: &Node,
    out: &mut Vec<(f32, f32, Vec<String>, Vec<String>)>,
) {
    if let (Node::Split(x), Node::Split(y)) = (before, after) {
        if (x.ratio - y.ratio).abs() > 1e-5 {
            let mut a = Vec::new();
            let mut b = Vec::new();
            collect_terminals(&x.a, &mut a);
            collect_terminals(&x.b, &mut b);
            out.push((x.ratio, y.ratio, a, b));
        }
        collect_ratio_changes(&x.a, &y.a, out);
        collect_ratio_changes(&x.b, &y.b, out);
    }
}

fn collect_terminals(node: &Node, out: &mut Vec<String>) {
    match node {
        Node::Leaf(leaf) => out.push(leaf.terminal.clone()),
        Node::Split(split) => {
            collect_terminals(&split.a, out);
            collect_terminals(&split.b, out);
        }
    }
}

/// 在共享文档采纳后叠加本地仍有效的待同步操作，使本地不被旧文档拉回。
pub fn overlay_pending(workspace: &mut Workspace) {
    let ops = workspace.pending_shared.clone();
    for op in ops {
        match op.kind {
            SharedOpKind::RenameSpace { space, name, .. } => {
                if let Some(space) = workspace.space_mut(&space) {
                    space.label = name;
                    space.custom_label = true;
                }
            }
            SharedOpKind::RenameTab {
                space, tab, name, ..
            } => {
                if let Some(tab) = workspace.tab_mut(&space, &tab) {
                    tab.label = name;
                    tab.custom_label = true;
                }
            }
            SharedOpKind::MoveSpace {
                space,
                after_prev,
                after_next,
                after_index,
                ..
            } => {
                move_in_list(
                    &mut workspace.spaces,
                    &space,
                    after_prev.as_deref(),
                    after_next.as_deref(),
                    after_index,
                );
            }
            SharedOpKind::MoveTab {
                space,
                tab,
                after_prev,
                after_next,
                after_index,
                ..
            } => {
                if let Some(parent) = workspace.space_mut(&space) {
                    move_in_list(
                        &mut parent.tabs,
                        &tab,
                        after_prev.as_deref(),
                        after_next.as_deref(),
                        after_index,
                    );
                }
            }
            SharedOpKind::Swap {
                space,
                tab,
                terminal_a,
                terminal_b,
                a_before_b,
            } => {
                if let Some(tab) = workspace.tab_mut(&space, &tab) {
                    let order = tab_terminals_local(&tab.tree);
                    let pa = order.iter().position(|t| *t == terminal_a);
                    let pb = order.iter().position(|t| *t == terminal_b);
                    if let (Some(pa), Some(pb)) = (pa, pb)
                        && (pa < pb) != a_before_b
                    {
                        swap_leaves_by_terminal(&mut tab.tree, &terminal_a, &terminal_b);
                    }
                }
            }
            SharedOpKind::Resize {
                space,
                tab,
                a,
                b,
                ratio,
                ..
            } => {
                if let Some(tab) = workspace.tab_mut(&space, &tab) {
                    set_local_ratio(&mut tab.tree, &a, &b, ratio);
                }
            }
            _ => {}
        }
    }
    workspace.apply_adoptions();
}

fn move_in_list<T>(
    list: &mut Vec<T>,
    id: &str,
    prev: Option<&str>,
    next: Option<&str>,
    fallback: usize,
) where
    T: HasId,
{
    let Some(from) = list.iter().position(|item| item.id() == id) else {
        return;
    };
    let item = list.remove(from);
    let to = if let Some(prev) = prev {
        list.iter()
            .position(|item| item.id() == prev)
            .map(|i| i + 1)
    } else if let Some(next) = next {
        list.iter().position(|item| item.id() == next)
    } else {
        Some(fallback.min(list.len()))
    }
    .unwrap_or_else(|| fallback.min(list.len()));
    list.insert(to, item);
}

pub trait HasId {
    fn id(&self) -> &str;
}

impl HasId for Space {
    fn id(&self) -> &str {
        &self.id
    }
}

impl HasId for Tab {
    fn id(&self) -> &str {
        &self.id
    }
}

fn tab_terminals_local(tree: &Node) -> Vec<String> {
    let mut out = Vec::new();
    collect_terminals(tree, &mut out);
    out
}

fn swap_leaves_by_terminal(tree: &mut Node, a: &str, b: &str) -> bool {
    let mut path_a = None;
    let mut path_b = None;
    find_leaf_path(tree, a, &mut Vec::new(), &mut path_a);
    find_leaf_path(tree, b, &mut Vec::new(), &mut path_b);
    let (Some(pa), Some(pb)) = (path_a, path_b) else {
        return false;
    };
    let mut leaves = Vec::new();
    collect_leaves_mut(tree, &mut leaves);
    // 用终端值重新定位，避免路径在交换时失效。
    let mut first = None;
    let mut second = None;
    for (index, leaf) in leaves.iter_mut().enumerate() {
        if leaf.terminal == a {
            first = Some(index);
        } else if leaf.terminal == b {
            second = Some(index);
        }
    }
    let (Some(first), Some(second)) = (first, second) else {
        return false;
    };
    let _ = (pa, pb);
    let mut leaves = Vec::new();
    collect_leaves_mut(tree, &mut leaves);
    if first < second {
        let (left, right) = leaves.split_at_mut(second);
        std::mem::swap(left[first], right[0]);
    } else {
        let (left, right) = leaves.split_at_mut(first);
        std::mem::swap(left[second], right[0]);
    }
    true
}

fn find_leaf_path(node: &Node, terminal: &str, path: &mut Vec<bool>, out: &mut Option<Vec<bool>>) {
    match node {
        Node::Leaf(leaf) => {
            if leaf.terminal == terminal {
                *out = Some(path.clone());
            }
        }
        Node::Split(split) => {
            path.push(false);
            find_leaf_path(&split.a, terminal, path, out);
            path.pop();
            path.push(true);
            find_leaf_path(&split.b, terminal, path, out);
            path.pop();
        }
    }
}

fn collect_leaves_mut<'a>(node: &'a mut Node, out: &mut Vec<&'a mut Leaf>) {
    match node {
        Node::Leaf(leaf) => out.push(leaf),
        Node::Split(split) => {
            collect_leaves_mut(&mut split.a, out);
            collect_leaves_mut(&mut split.b, out);
        }
    }
}

fn set_local_ratio(tree: &mut Node, a: &[String], b: &[String], ratio: f32) -> bool {
    match tree {
        Node::Leaf(_) => false,
        Node::Split(split) => {
            let mut ta = Vec::new();
            let mut tb = Vec::new();
            collect_terminals(&split.a, &mut ta);
            collect_terminals(&split.b, &mut tb);
            let a_set: BTreeSet<&str> = a.iter().map(String::as_str).collect();
            let b_set: BTreeSet<&str> = b.iter().map(String::as_str).collect();
            let match_a: BTreeSet<&str> = ta
                .iter()
                .map(String::as_str)
                .filter(|t| a_set.contains(t))
                .collect();
            let match_b: BTreeSet<&str> = tb
                .iter()
                .map(String::as_str)
                .filter(|t| b_set.contains(t))
                .collect();
            if match_a == a_set && match_b == b_set {
                split.ratio = ratio;
                return true;
            }
            set_local_ratio(&mut split.a, a, b, ratio) || set_local_ratio(&mut split.b, a, b, ratio)
        }
    }
}

/// 首次以共享文档为基准核对旧本地状态：只补齐身份与标签可证的普通待采纳项。
pub fn migrate_pending(workspace: &mut Workspace, structure: &AppStructure) {
    if workspace.shared_initialized {
        return;
    }
    workspace.shared_initialized = true;
    let mut doc_space_ids: BTreeSet<String> =
        structure.spaces.iter().map(|s| s.id.clone()).collect();
    let mut doc_tab_ids: BTreeSet<(String, String)> = structure
        .spaces
        .iter()
        .flat_map(|s| s.tabs.iter().map(move |t| (s.id.clone(), t.id.clone())))
        .collect();
    let mut doc_terminals = BTreeSet::new();
    let mut doc_tab_first: BTreeMap<(String, String), String> = BTreeMap::new();
    for space in &structure.spaces {
        for tab in &space.tabs {
            let mut leaves = Vec::new();
            collect_leaves_ref(&tab.tree, &mut leaves);
            for (index, leaf) in leaves.iter().enumerate() {
                doc_terminals.insert(leaf.terminal.clone());
                if index == 0 {
                    doc_tab_first.insert((space.id.clone(), tab.id.clone()), leaf.terminal.clone());
                }
            }
        }
    }
    let pending_terminals: BTreeSet<String> = workspace
        .pending_shared
        .iter()
        .filter_map(|op| match &op.kind {
            SharedOpKind::CreateSpace { terminal, .. }
            | SharedOpKind::CreateTab { terminal, .. }
            | SharedOpKind::Split { terminal, .. } => Some(terminal.clone()),
            _ => None,
        })
        .collect();
    let closing: BTreeSet<String> = workspace
        .pending_close
        .iter()
        .map(|m| m.terminal.clone())
        .collect();
    let local = workspace.spaces.clone();
    for space in &local {
        for tab in &space.tabs {
            for leaf in tab_leaves(tab) {
                if !is_app_space_id(&space.id)
                    || !is_app_tab_id(&tab.id)
                    || !ordinary_terminal(&leaf.terminal, &leaf)
                    || is_app_pane_id(&leaf.pane)
                    || is_adopted_pane_id(&leaf.pane)
                    || doc_terminals.contains(&leaf.terminal)
                    || pending_terminals.contains(&leaf.terminal)
                    || closing.contains(&leaf.terminal)
                    || !structure.live.contains(&leaf.terminal)
                {
                    continue;
                }
                let Some(labels) = structure.live.labels(&leaf.terminal) else {
                    continue;
                };
                if labels.get("herdr.space").map(String::as_str) != Some(space.id.as_str())
                    || labels.get("herdr.tab").map(String::as_str) != Some(tab.id.as_str())
                {
                    continue;
                }
                let key = (space.id.clone(), tab.id.clone());
                let new_tab = doc_tab_ids.insert(key.clone());
                doc_tab_first
                    .entry(key)
                    .or_insert_with(|| leaf.terminal.clone());
                if doc_space_ids.insert(space.id.clone()) {
                    let position = workspace
                        .spaces
                        .iter()
                        .position(|s| s.id == space.id)
                        .unwrap_or(0);
                    let name = if space.custom_label && !workspace.adoptions.contains_key(&space.id)
                    {
                        space.label.trim().to_string()
                    } else {
                        String::new()
                    };
                    let tab_name = if tab.custom_label && !workspace.adoptions.contains_key(&tab.id)
                    {
                        tab.label.trim().to_string()
                    } else {
                        String::new()
                    };
                    workspace.push_shared_op(SharedOpKind::CreateSpace {
                        space: space.id.clone(),
                        tab: tab.id.clone(),
                        block: block_for(&leaf.pane),
                        terminal: leaf.terminal.clone(),
                        folder: space.cwd.clone(),
                        name,
                        tab_name,
                        position,
                    });
                } else if new_tab {
                    let position = space.tabs.iter().position(|t| t.id == tab.id).unwrap_or(0);
                    let name = if tab.custom_label && !workspace.adoptions.contains_key(&tab.id) {
                        tab.label.trim().to_string()
                    } else {
                        String::new()
                    };
                    workspace.push_shared_op(SharedOpKind::CreateTab {
                        space: space.id.clone(),
                        tab: tab.id.clone(),
                        block: block_for(&leaf.pane),
                        terminal: leaf.terminal.clone(),
                        name,
                        position,
                    });
                } else if let Some(target) = doc_tab_first.get(&(space.id.clone(), tab.id.clone()))
                {
                    let (target, dir, ratio) = split_source(&tab.tree, &leaf.terminal)
                        .filter(|(source, _, _)| source == target || doc_terminals.contains(source))
                        .unwrap_or_else(|| (target.clone(), Dir::H, 0.5));
                    workspace.push_shared_op(SharedOpKind::Split {
                        space: space.id.clone(),
                        tab: tab.id.clone(),
                        target_terminal: target.clone(),
                        block: block_for(&leaf.pane),
                        terminal: leaf.terminal.clone(),
                        dir,
                        ratio,
                    });
                }
            }
        }
    }
}

/// 新启动的默认结构也要发布首个 space/tab/pane。
pub fn seed_initial(workspace: &mut Workspace) {
    workspace.shared_initialized = true;
    let mut ops = Vec::new();
    for space in &workspace.spaces {
        if !ordinary_space(space) {
            continue;
        }
        let Some(tab) = space.tabs.first() else {
            continue;
        };
        let leaves = tab_leaves(tab);
        let Some(first) = leaves.first() else {
            continue;
        };
        let position = workspace
            .spaces
            .iter()
            .position(|s| s.id == space.id)
            .unwrap_or(0);
        let name = if space.custom_label {
            space.label.trim().to_string()
        } else {
            String::new()
        };
        let tab_name = if tab.custom_label {
            tab.label.trim().to_string()
        } else {
            String::new()
        };
        if workspace.pending_shared.iter().any(
            |op| matches!(&op.kind, SharedOpKind::CreateSpace { space: id, .. } if id == &space.id),
        ) {
            continue;
        }
        ops.push(SharedOpKind::CreateSpace {
            space: space.id.clone(),
            tab: tab.id.clone(),
            block: block_for(&first.pane),
            terminal: first.terminal.clone(),
            folder: space.cwd.clone(),
            name,
            tab_name,
            position,
        });
        for leaf in leaves.iter().skip(1) {
            ops.push(SharedOpKind::Split {
                space: space.id.clone(),
                tab: tab.id.clone(),
                target_terminal: first.terminal.clone(),
                block: block_for(&leaf.pane),
                terminal: leaf.terminal.clone(),
                dir: Dir::H,
                ratio: 0.5,
            });
        }
        for (index, extra) in space.tabs.iter().enumerate().skip(1) {
            let extra_leaves = tab_leaves(extra);
            let Some(extra_first) = extra_leaves.first() else {
                continue;
            };
            let tab_name = if extra.custom_label {
                extra.label.trim().to_string()
            } else {
                String::new()
            };
            ops.push(SharedOpKind::CreateTab {
                space: space.id.clone(),
                tab: extra.id.clone(),
                block: block_for(&extra_first.pane),
                terminal: extra_first.terminal.clone(),
                name: tab_name,
                position: index,
            });
            for leaf in extra_leaves.iter().skip(1) {
                ops.push(SharedOpKind::Split {
                    space: space.id.clone(),
                    tab: extra.id.clone(),
                    target_terminal: extra_first.terminal.clone(),
                    block: block_for(&leaf.pane),
                    terminal: leaf.terminal.clone(),
                    dir: Dir::H,
                    ratio: 0.5,
                });
            }
        }
    }
    for kind in ops {
        workspace.push_shared_op(kind);
    }
}

/// 记录待同步操作时的终端集合（用于采纳时保留本地待采纳项）。
pub fn pending_terminals(workspace: &Workspace) -> BTreeSet<String> {
    workspace
        .pending_shared
        .iter()
        .filter_map(|op| match &op.kind {
            SharedOpKind::CreateSpace { terminal, .. }
            | SharedOpKind::CreateTab { terminal, .. }
            | SharedOpKind::Split { terminal, .. } => Some(terminal.clone()),
            _ => None,
        })
        .collect()
}

pub fn pending_space_ids(workspace: &Workspace) -> BTreeSet<String> {
    workspace
        .pending_shared
        .iter()
        .filter_map(|op| match &op.kind {
            SharedOpKind::CreateSpace { space, .. } => Some(space.clone()),
            _ => None,
        })
        .collect()
}

pub fn pending_tab_ids(workspace: &Workspace) -> BTreeSet<(String, String)> {
    workspace
        .pending_shared
        .iter()
        .filter_map(|op| match &op.kind {
            SharedOpKind::CreateTab { space, tab, .. } => Some((space.clone(), tab.clone())),
            _ => None,
        })
        .collect()
}

pub fn closing_terminals(workspace: &Workspace) -> BTreeSet<String> {
    let mut set: BTreeSet<String> = workspace
        .pending_close
        .iter()
        .map(|member| member.terminal.clone())
        .collect();
    for op in &workspace.pending_shared {
        if let SharedOpKind::Close { members } = &op.kind {
            set.extend(members.iter().map(|member| member.terminal.clone()));
        }
    }
    set
}

// ---------------------------------------------------------------------------
// 共享文档视图：where 与验收用的 space/tab 名称与终端归属。
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SharedView {
    pub spaces: Vec<SharedSpaceView>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SharedSpaceView {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub tabs: Vec<SharedTabView>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SharedTabView {
    pub id: String,
    pub name: String,
    pub terminals: Vec<String>,
}

impl SharedView {
    pub fn from_doc(value: &Value) -> Self {
        let mut view = Self::default();
        let Some(spaces) = value["spaces"].as_array() else {
            return view;
        };
        for space in spaces {
            let id = space["id"].as_str().unwrap_or("");
            if !is_app_space_id(id) {
                continue;
            }
            let name = space["name"].as_str().unwrap_or("").to_string();
            let folder = space["folder"].as_str().unwrap_or("").to_string();
            let mut tabs = Vec::new();
            if let Some(entries) = space["tabs"].as_array() {
                for tab in entries {
                    let tab_id = tab["id"].as_str().unwrap_or("");
                    if !is_app_tab_id(tab_id) {
                        continue;
                    }
                    let tab_name = tab["name"].as_str().unwrap_or("").to_string();
                    let mut terminals = Vec::new();
                    collect_raw_terminals(&tab["root"], &mut terminals);
                    tabs.push(SharedTabView {
                        id: tab_id.to_string(),
                        name: tab_name,
                        terminals,
                    });
                }
            }
            view.spaces.push(SharedSpaceView {
                id: id.to_string(),
                name,
                folder,
                tabs,
            });
        }
        view
    }

    /// 每个终端所在 space/tab 与 tab 序号（1 起）。
    pub fn placements(&self) -> Vec<SharedPlacement<'_>> {
        let mut out = Vec::new();
        for space in &self.spaces {
            for (index, tab) in space.tabs.iter().enumerate() {
                for terminal in &tab.terminals {
                    out.push(SharedPlacement {
                        space,
                        tab,
                        tab_number: index + 1,
                        terminal,
                    });
                }
            }
        }
        out
    }
}

pub struct SharedPlacement<'a> {
    pub space: &'a SharedSpaceView,
    pub tab: &'a SharedTabView,
    pub tab_number: usize,
    pub terminal: &'a str,
}

fn content_terminal(value: &Value) -> Option<&str> {
    value
        .get("content")
        .and_then(|content| content.get("terminal"))
        .and_then(Value::as_str)
}

fn collect_raw_terminals(node: &Value, out: &mut Vec<String>) {
    if let Some(terminal) = content_terminal(node) {
        if !terminal.is_empty() && !out.iter().any(|item| item == terminal) {
            out.push(terminal.to_string());
        }
    }
    if let Some(children) = node["children"].as_array() {
        for child in children {
            collect_raw_terminals(child, out);
        }
    }
    if let Some(floating) = node["floating"].as_array() {
        for item in floating {
            if let Some(terminal) = content_terminal(item) {
                if !terminal.is_empty() && !out.iter().any(|item| item == terminal) {
                    out.push(terminal.to_string());
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 原始 JSON 校验与局部应用。
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyResult {
    Applied,
    Satisfied,
    Conflict(String),
    Unmappable(String),
}

impl ApplyResult {
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Conflict(reason) | Self::Unmappable(reason) => Some(reason),
            _ => None,
        }
    }
}

/// 校验共享文档的已知结构；未知节点与字段保留，但已知对象 id 与重复引用必须合法。
pub fn validate_doc(value: &Value) -> Result<(), String> {
    if value.is_null() {
        return Ok(());
    }
    let Some(object) = value.as_object() else {
        return Err("共享文档不是 JSON 对象".to_string());
    };
    let Some(spaces) = object.get("spaces") else {
        return Ok(());
    };
    if spaces.is_null() {
        return Ok(());
    }
    let Some(spaces) = spaces.as_array() else {
        return Err("spaces 不是数组".to_string());
    };
    let mut space_ids = BTreeSet::new();
    let mut tab_ids = BTreeSet::new();
    let mut node_ids = BTreeSet::new();
    let mut terminals = BTreeSet::new();
    for space in spaces {
        let Some(entry) = space.as_object() else {
            return Err("space 不是对象".to_string());
        };
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "space 缺少 id".to_string())?;
        if !is_app_space_id(id) {
            return Err(format!("space id 形状非法：{id}"));
        }
        if !space_ids.insert(id.to_string()) {
            return Err(format!("重复 space id：{id}"));
        }
        let tabs = match entry.get("tabs") {
            Some(value) if value.is_array() => value.as_array().expect("array"),
            Some(value) if value.is_null() => continue,
            None => continue,
            Some(_) => return Err(format!("space {id} 的 tabs 不是数组")),
        };
        for tab in tabs {
            let Some(tab_entry) = tab.as_object() else {
                return Err(format!("space {id} 的 tab 不是对象"));
            };
            let tab_id = tab_entry
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| "tab 缺少 id".to_string())?;
            if !is_app_tab_id(tab_id) {
                return Err(format!("tab id 形状非法：{tab_id}"));
            }
            if !tab_ids.insert(tab_id.to_string()) {
                return Err(format!("重复 tab id：{tab_id}"));
            }
            if let Some(root) = tab_entry.get("root") {
                validate_node(root, &mut terminals, &mut node_ids, 0)?;
            }
        }
    }
    Ok(())
}

fn validate_node(
    node: &Value,
    terminals: &mut BTreeSet<String>,
    ids: &mut BTreeSet<String>,
    depth: usize,
) -> Result<(), String> {
    if let Some(id) = node["id"].as_str()
        && !ids.insert(id.to_owned())
    {
        return Err(format!("重复节点 id：{id}"));
    }
    if depth > 128 {
        return Err("共享树深度超限".to_string());
    }
    let Some(object) = node.as_object() else {
        return Err("节点不是对象".to_string());
    };
    if let Some(kind) = object.get("type").and_then(Value::as_str)
        && kind == "block"
        && !(node["content"].get("mod").is_some() && content_terminal(node).is_none())
    {
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "block 缺少 id".to_string())?;
        let terminal = object
            .get("content")
            .and_then(|content| content.get("terminal"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("block {id} 缺少终端"))?;
        let valid_id = is_app_pane_id(id)
            || (is_adopted_pane_id(id) && id.strip_prefix("adopt:p:") == Some(terminal));
        if !valid_id {
            return Err(format!("block id 形状非法：{id}"));
        }
        if !terminals.insert(terminal.to_string()) {
            return Err(format!("重复终端引用：{terminal}"));
        }
    }
    if let Some(terminal) = content_terminal(&node)
        && !terminal.is_empty()
        && node.get("type").and_then(Value::as_str) != Some("block")
        && !terminals.insert(terminal.to_string())
    {
        return Err(format!("重复终端引用：{terminal}"));
    }
    if node
        .pointer("/size/weight")
        .is_some_and(|v| !v.as_f64().is_some_and(|w| w.is_finite() && w > 0.0))
    {
        return Err("size.weight 必须为正数".into());
    }
    if ["children", "floating"].iter().any(|key| {
        object
            .get(*key)
            .is_some_and(|v| !v.is_array() && !v.is_null())
    }) {
        return Err("children 或 floating 不是数组".into());
    }
    if let Some(children) = object.get("children").and_then(Value::as_array) {
        for child in children {
            validate_node(child, terminals, ids, depth + 1)?;
        }
    }
    if let Some(floating) = object.get("floating").and_then(Value::as_array) {
        for item in floating {
            if let Some(terminal) = content_terminal(item) {
                if !terminal.is_empty() && !terminals.insert(terminal.to_string()) {
                    return Err(format!("重复终端引用：{terminal}"));
                }
            }
        }
    }
    Ok(())
}

/// 在原始 JSON 上应用一条共享操作；不修改无关字段、未知节点、mod 或 floating。
pub fn apply_op(doc: &mut Value, kind: &SharedOpKind) -> ApplyResult {
    match kind {
        SharedOpKind::CreateSpace {
            space,
            tab,
            block,
            terminal,
            folder,
            name,
            tab_name,
            position,
        } => create_space(
            doc,
            space,
            tab,
            block,
            terminal,
            folder.as_deref(),
            name,
            tab_name,
            *position,
        ),
        SharedOpKind::CreateTab {
            space,
            tab,
            block,
            terminal,
            name,
            position,
        } => create_tab(doc, space, tab, block, terminal, name, *position),
        SharedOpKind::Split {
            space,
            tab,
            target_terminal,
            block,
            terminal,
            dir,
            ratio,
        } => split(
            doc,
            space,
            tab,
            target_terminal,
            block,
            terminal,
            *dir,
            *ratio,
        ),
        SharedOpKind::RenameSpace {
            space,
            before,
            name,
        } => rename_space(doc, space, before, name),
        SharedOpKind::RenameTab {
            space,
            tab,
            before,
            name,
        } => {
            if find_space_mut(doc, space)
                .and_then(|s| find_tab_mut(s, tab))
                .is_none()
            {
                return ApplyResult::Conflict(format!("tab {tab} 已移除或更换父级"));
            }
            rename_tab(doc, tab, before, name)
        }
        SharedOpKind::MoveSpace {
            space,
            before_prev,
            before_next,
            after_prev,
            after_next,
            after_index,
        } => move_space(
            doc,
            space,
            before_prev,
            before_next,
            after_prev,
            after_next,
            *after_index,
        ),
        SharedOpKind::MoveTab {
            space,
            tab,
            before_prev,
            before_next,
            after_prev,
            after_next,
            after_index,
        } => move_tab(
            doc,
            space,
            tab,
            before_prev,
            before_next,
            after_prev,
            after_next,
            *after_index,
        ),
        SharedOpKind::Swap {
            space,
            tab,
            terminal_a,
            terminal_b,
            a_before_b,
        } => swap(doc, space, tab, terminal_a, terminal_b, *a_before_b),
        SharedOpKind::Resize {
            space,
            tab,
            a,
            b,
            before,
            ratio,
        } => resize(doc, space, tab, a, b, *before, *ratio),
        SharedOpKind::Close { members } => close(doc, members),
        SharedOpKind::Where { .. } => ApplyResult::Satisfied,
    }
}

fn ensure_object(doc: &mut Value) -> Result<&mut serde_json::Map<String, Value>, String> {
    if doc.is_null() {
        *doc = json!({"spaces": []});
    }
    let Some(object) = doc.as_object_mut() else {
        return Err("共享文档不是 JSON 对象".to_string());
    };
    if object.get("spaces").is_none_or(Value::is_null) {
        object.insert("spaces".to_string(), json!([]));
    }
    Ok(object)
}

fn create_space(
    doc: &mut Value,
    space_id: &str,
    tab_id: &str,
    block_id: &str,
    terminal: &str,
    folder: Option<&str>,
    name: &str,
    tab_name: &str,
    position: usize,
) -> ApplyResult {
    let mut all = BTreeSet::new();
    if !doc.is_null() && collect_all_terminals(doc, &mut all).is_err() {
        return ApplyResult::Conflict("共享文档结构无法读取".to_string());
    }
    if all.contains(terminal) {
        let in_target = doc["spaces"].as_array().is_some_and(|spaces| {
            spaces.iter().any(|space| {
                space["id"].as_str() == Some(space_id)
                    && space["tabs"].as_array().is_some_and(|tabs| {
                        tabs.iter().any(|tab| {
                            tab["id"].as_str() == Some(tab_id)
                                && raw_tab_contains_terminal(&tab["root"], terminal)
                        })
                    })
            })
        });
        if in_target {
            return ensure_space_name(doc, space_id, name);
        }
        return ApplyResult::Conflict(format!("终端 {terminal} 已归其他位置"));
    }
    let Ok(object) = ensure_object(doc) else {
        return ApplyResult::Conflict("共享文档不是 JSON 对象".to_string());
    };
    let spaces = object
        .get_mut("spaces")
        .and_then(Value::as_array_mut)
        .expect("spaces 数组");
    let existing = spaces
        .iter()
        .position(|entry| entry["id"].as_str() == Some(space_id));
    if let Some(index) = existing {
        if let Some(space) = spaces.get_mut(index) {
            if let Some(name_obj) = space.as_object_mut()
                && !name.is_empty()
                && name_obj
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .is_empty()
            {
                name_obj.insert("name".to_string(), json!(name));
            }
            if !space["tabs"]
                .as_array()
                .is_some_and(|tabs| tabs.iter().any(|tab| tab["id"].as_str() == Some(tab_id)))
            {
                let tab = new_tab_json(tab_id, tab_name, block_id, terminal);
                if let Some(tabs) = space.get_mut("tabs").and_then(Value::as_array_mut) {
                    tabs.push(tab);
                } else if let Some(obj) = space.as_object_mut() {
                    obj.insert("tabs".to_string(), json!([tab]));
                }
                return ApplyResult::Applied;
            }
        }
        return ApplyResult::Satisfied;
    }
    let tab = new_tab_json(tab_id, tab_name, block_id, terminal);
    let space = json!({
        "id": space_id,
        "name": name,
        "folder": folder.unwrap_or(""),
        "tabs": [tab],
    });
    let at = position.min(spaces.len());
    spaces.insert(at, space);
    ApplyResult::Applied
}

fn ensure_space_name(doc: &mut Value, space_id: &str, name: &str) -> ApplyResult {
    if name.is_empty() {
        return ApplyResult::Satisfied;
    }
    let Some(space) = doc["spaces"].as_array_mut().and_then(|spaces| {
        spaces
            .iter_mut()
            .find(|space| space["id"].as_str() == Some(space_id))
    }) else {
        return ApplyResult::Satisfied;
    };
    if space["name"].as_str().unwrap_or("").is_empty() {
        if let Some(obj) = space.as_object_mut() {
            obj.insert("name".to_string(), json!(name));
            return ApplyResult::Applied;
        }
    }
    ApplyResult::Satisfied
}

fn new_tab_json(tab_id: &str, name: &str, block_id: &str, terminal: &str) -> Value {
    json!({
        "id": tab_id,
        "name": name,
        "root": {
            "id": tab_id,
            "type": "row",
            "children": [new_block_json(block_id, terminal, 1.0)],
        }
    })
}

fn new_block_json(block_id: &str, terminal: &str, weight: f64) -> Value {
    json!({
        "id": block_id,
        "type": "block",
        "content": {"terminal": terminal},
        "size": {"weight": weight},
    })
}

fn create_tab(
    doc: &mut Value,
    space_id: &str,
    tab_id: &str,
    block_id: &str,
    terminal: &str,
    name: &str,
    position: usize,
) -> ApplyResult {
    let mut all = BTreeSet::new();
    if !doc.is_null() && collect_all_terminals(doc, &mut all).is_err() {
        return ApplyResult::Conflict("共享文档结构无法读取".to_string());
    }
    if all.contains(terminal) {
        let in_target = doc["spaces"].as_array().is_some_and(|spaces| {
            spaces.iter().any(|space| {
                space["id"].as_str() == Some(space_id)
                    && space["tabs"].as_array().is_some_and(|tabs| {
                        tabs.iter().any(|tab| {
                            tab["id"].as_str() == Some(tab_id)
                                && raw_tab_contains_terminal(&tab["root"], terminal)
                        })
                    })
            })
        });
        if in_target {
            return if name.is_empty() {
                ApplyResult::Satisfied
            } else {
                rename_tab(doc, tab_id, "", name)
            };
        }
        return ApplyResult::Conflict(format!("终端 {terminal} 已归其他位置"));
    }
    let Some(object) = doc.as_object_mut() else {
        return ApplyResult::Conflict(format!("space {space_id} 已消失"));
    };
    let Some(spaces) = object.get_mut("spaces").and_then(Value::as_array_mut) else {
        return ApplyResult::Conflict(format!("space {space_id} 已消失"));
    };
    let Some(space) = spaces
        .iter_mut()
        .find(|space| space["id"].as_str() == Some(space_id))
    else {
        return ApplyResult::Conflict(format!("space {space_id} 已消失"));
    };
    let Some(obj) = space.as_object_mut() else {
        return ApplyResult::Conflict(format!("space {space_id} 无法修改"));
    };
    if !obj.get("tabs").is_some_and(Value::is_array) {
        obj.insert("tabs".to_string(), json!([]));
    }
    let tabs = obj
        .get_mut("tabs")
        .and_then(Value::as_array_mut)
        .expect("tabs 数组");
    if tabs.iter().any(|tab| tab["id"].as_str() == Some(tab_id)) {
        return ApplyResult::Satisfied;
    }
    let tab = new_tab_json(tab_id, name, block_id, terminal);
    let at = position.min(tabs.len());
    tabs.insert(at, tab);
    ApplyResult::Applied
}

fn collect_all_terminals(doc: &Value, out: &mut BTreeSet<String>) -> Result<(), String> {
    let Some(spaces) = doc["spaces"].as_array() else {
        return Ok(());
    };
    for space in spaces {
        let Some(tabs) = space["tabs"].as_array() else {
            continue;
        };
        for tab in tabs {
            collect_terminals_raw_checked(&tab["root"], out, 0)?;
        }
    }
    Ok(())
}

fn collect_terminals_raw_checked(
    node: &Value,
    out: &mut BTreeSet<String>,
    depth: usize,
) -> Result<(), String> {
    if depth > 128 {
        return Err("共享树深度超限".to_string());
    }
    if let Some(terminal) = content_terminal(node)
        && !terminal.is_empty()
    {
        out.insert(terminal.to_string());
    }
    if let Some(children) = node["children"].as_array() {
        for child in children {
            collect_terminals_raw_checked(child, out, depth + 1)?;
        }
    }
    if let Some(floating) = node["floating"].as_array() {
        for item in floating {
            if let Some(terminal) = content_terminal(item)
                && !terminal.is_empty()
            {
                out.insert(terminal.to_string());
            }
        }
    }
    Ok(())
}

fn raw_tab_contains_terminal(root: &Value, terminal: &str) -> bool {
    if content_terminal(root) == Some(terminal) {
        return true;
    }
    if let Some(children) = root["children"].as_array()
        && children
            .iter()
            .any(|child| raw_tab_contains_terminal(child, terminal))
    {
        return true;
    }
    if let Some(floating) = root["floating"].as_array()
        && floating
            .iter()
            .any(|item| content_terminal(item) == Some(terminal))
    {
        return true;
    }
    false
}

fn find_space_mut<'a>(doc: &'a mut Value, space_id: &str) -> Option<&'a mut Value> {
    doc.get_mut("spaces")?
        .as_array_mut()?
        .iter_mut()
        .find(|space| space["id"].as_str() == Some(space_id))
}

fn find_tab_mut<'a>(space: &'a mut Value, tab_id: &str) -> Option<&'a mut Value> {
    space
        .get_mut("tabs")?
        .as_array_mut()?
        .iter_mut()
        .find(|tab| tab["id"].as_str() == Some(tab_id))
}

fn find_tab_anywhere_mut<'a>(doc: &'a mut Value, tab_id: &str) -> Option<&'a mut Value> {
    let spaces = doc.get_mut("spaces")?.as_array_mut()?;
    for space in spaces {
        if let Some(tabs) = space.get_mut("tabs").and_then(Value::as_array_mut)
            && let Some(tab) = tabs
                .iter_mut()
                .find(|tab| tab["id"].as_str() == Some(tab_id))
        {
            return Some(tab);
        }
    }
    None
}

fn rename_space(doc: &mut Value, space_id: &str, before: &str, name: &str) -> ApplyResult {
    let Some(space) = find_space_mut(doc, space_id) else {
        return ApplyResult::Conflict(format!("space {space_id} 已消失"));
    };
    let current = space["name"].as_str().unwrap_or("");
    if current == name {
        return ApplyResult::Satisfied;
    }
    if current != before {
        return ApplyResult::Conflict(format!("space {space_id} 的名字已被其他客户端修改"));
    }
    if let Some(obj) = space.as_object_mut() {
        obj.insert("name".to_string(), json!(name));
        ApplyResult::Applied
    } else {
        ApplyResult::Conflict(format!("space {space_id} 无法修改"))
    }
}

fn rename_tab(doc: &mut Value, tab_id: &str, before: &str, name: &str) -> ApplyResult {
    let Some(tab) = find_tab_anywhere_mut(doc, tab_id) else {
        return ApplyResult::Conflict(format!("tab {tab_id} 已消失"));
    };
    let current = tab["name"].as_str().unwrap_or("");
    if current == name {
        return ApplyResult::Satisfied;
    }
    if current != before {
        return ApplyResult::Conflict(format!("tab {tab_id} 的名字已被其他客户端修改"));
    }
    if let Some(obj) = tab.as_object_mut() {
        obj.insert("name".to_string(), json!(name));
        ApplyResult::Applied
    } else {
        ApplyResult::Conflict(format!("tab {tab_id} 无法修改"))
    }
}

fn move_in_json_list(
    list: &mut Vec<Value>,
    id: &str,
    before_prev: Option<&str>,
    before_next: Option<&str>,
    after_prev: Option<&str>,
    after_next: Option<&str>,
    after_index: usize,
    label: &str,
) -> ApplyResult {
    let Some(index) = list.iter().position(|item| item["id"].as_str() == Some(id)) else {
        return ApplyResult::Conflict(format!("{label} {id} 已消失"));
    };
    let prev = index.checked_sub(1).and_then(|i| list[i]["id"].as_str());
    let next = list.get(index + 1).and_then(|item| item["id"].as_str());
    if prev == after_prev && next == after_next {
        return ApplyResult::Satisfied;
    }
    if prev != before_prev || next != before_next {
        return ApplyResult::Conflict(format!("{label} {id} 的相邻项已变化"));
    }
    let item = list.remove(index);
    let insert = if let Some(prev) = after_prev {
        list.iter()
            .position(|item| item["id"].as_str() == Some(prev))
            .map(|i| i + 1)
    } else if let Some(next) = after_next {
        match list
            .iter()
            .position(|item| item["id"].as_str() == Some(next))
        {
            Some(index) => Some(index),
            None => None,
        }
    } else {
        Some(after_index.min(list.len()))
    };
    let Some(insert) = insert else {
        list.insert(index.min(list.len()), item);
        return ApplyResult::Conflict(format!("{label} {id} 的落位目标已消失"));
    };
    let insert = insert.min(list.len());
    list.insert(insert, item);
    ApplyResult::Applied
}

fn move_space(
    doc: &mut Value,
    space_id: &str,
    before_prev: &Option<String>,
    before_next: &Option<String>,
    after_prev: &Option<String>,
    after_next: &Option<String>,
    after_index: usize,
) -> ApplyResult {
    let Some(spaces) = doc.get_mut("spaces").and_then(Value::as_array_mut) else {
        return ApplyResult::Conflict(format!("space {space_id} 已消失"));
    };
    move_in_json_list(
        spaces,
        space_id,
        before_prev.as_deref(),
        before_next.as_deref(),
        after_prev.as_deref(),
        after_next.as_deref(),
        after_index,
        "space",
    )
}

fn move_tab(
    doc: &mut Value,
    space_id: &str,
    tab_id: &str,
    before_prev: &Option<String>,
    before_next: &Option<String>,
    after_prev: &Option<String>,
    after_next: &Option<String>,
    after_index: usize,
) -> ApplyResult {
    let Some(space) = find_space_mut(doc, space_id) else {
        return ApplyResult::Conflict(format!("space {space_id} 已消失"));
    };
    let Some(tabs) = space.get_mut("tabs").and_then(Value::as_array_mut) else {
        return ApplyResult::Conflict(format!("space {space_id} 没有 tabs"));
    };
    move_in_json_list(
        tabs,
        tab_id,
        before_prev.as_deref(),
        before_next.as_deref(),
        after_prev.as_deref(),
        after_next.as_deref(),
        after_index,
        "tab",
    )
}

fn find_block_path(
    node: &Value,
    terminal: &str,
    path: &mut Vec<usize>,
    out: &mut Option<Vec<usize>>,
) {
    if !matches!(node["type"].as_str(), Some("block" | "row" | "column")) {
        return;
    }
    if node["type"].as_str() == Some("block") && content_terminal(node) == Some(terminal) {
        *out = Some(path.clone());
        return;
    }
    if let Some(children) = node["children"].as_array() {
        for (index, child) in children.iter().enumerate() {
            path.push(index);
            find_block_path(child, terminal, path, out);
            path.pop();
            if out.is_some() {
                return;
            }
        }
    }
}

fn node_at_mut<'a>(root: &'a mut Value, path: &[usize]) -> Option<&'a mut Value> {
    let mut node = root;
    for index in path {
        node = node.get_mut("children")?.as_array_mut()?.get_mut(*index)?;
    }
    Some(node)
}

fn split(
    doc: &mut Value,
    space_id: &str,
    tab_id: &str,
    target_terminal: &str,
    block_id: &str,
    terminal: &str,
    dir: Dir,
    ratio: f32,
) -> ApplyResult {
    let ratio = ratio.clamp(0.05, 0.95) as f64;
    let mut all = BTreeSet::new();
    if collect_all_terminals(doc, &mut all).is_err() {
        return ApplyResult::Conflict("共享文档结构无法读取".to_string());
    }
    if all.contains(terminal) {
        let in_tab = doc["spaces"].as_array().is_some_and(|spaces| {
            spaces.iter().any(|space| {
                space["id"].as_str() == Some(space_id)
                    && space["tabs"].as_array().is_some_and(|tabs| {
                        tabs.iter().any(|tab| {
                            tab["id"].as_str() == Some(tab_id)
                                && raw_tab_contains_terminal(&tab["root"], terminal)
                        })
                    })
            })
        });
        if in_tab {
            let root = &mut find_space_mut(doc, space_id)
                .and_then(|space| find_tab_mut(space, tab_id))
                .expect("已核对归属")["root"];
            let mut old = None;
            let mut new = None;
            find_block_path(root, target_terminal, &mut Vec::new(), &mut old);
            find_block_path(root, terminal, &mut Vec::new(), &mut new);
            if let (Some(mut old), Some(mut new)) = (old, new)
                && let (Some(i), Some(j)) = (old.pop(), new.pop())
                && old == new
                && i + 1 == j
                && let Some(parent) = node_at_mut(root, &old)
            {
                let expected = if dir == Dir::H { "row" } else { "column" };
                if parent["type"] == expected {
                    return ApplyResult::Satisfied;
                }
                let children = &parent["children"];
                if children.as_array().is_some_and(|a| a.len() == 2)
                    && children[j]["id"] == format!("adopt:p:{terminal}")
                    && children[i]["size"]["weight"] == children[j]["size"]["weight"]
                    && parent.get("floating").is_none()
                    && parent.get("mod").is_none()
                {
                    parent["type"] = json!(expected);
                    return ApplyResult::Applied;
                }
            }
            return ApplyResult::Conflict(format!("已采纳 {terminal}，分屏位置或方向已变化"));
        }
        return ApplyResult::Conflict(format!("终端 {terminal} 已归其他位置"));
    }
    let Some(space) = find_space_mut(doc, space_id) else {
        return ApplyResult::Conflict(format!("space {space_id} 已消失"));
    };
    let Some(tab) = find_tab_mut(space, tab_id) else {
        return ApplyResult::Conflict(format!("tab {tab_id} 已消失"));
    };
    let Some(root) = tab.get_mut("root") else {
        return ApplyResult::Conflict(format!("tab {tab_id} 没有根节点"));
    };
    if !root.is_object() {
        return ApplyResult::Conflict(format!("tab {tab_id} 没有根节点"));
    }
    let mut path = None;
    find_block_path(root, target_terminal, &mut Vec::new(), &mut path);
    let Some(path) = path else {
        return ApplyResult::Conflict(format!("分屏目标 {target_terminal} 已消失"));
    };
    if path.is_empty() {
        let old = root.clone();
        let new_container = wrap_split(&old, block_id, terminal, dir, ratio, None);
        *root = new_container;
        return ApplyResult::Applied;
    }
    let parent_path = &path[..path.len() - 1];
    let child_index = *path.last().expect("非空路径");
    let Some(parent) = node_at_mut(root, parent_path) else {
        return ApplyResult::Conflict("分屏目标父节点已消失".to_string());
    };
    let parent_type = parent["type"].as_str().unwrap_or("");
    let same_dir =
        (parent_type == "row" && dir == Dir::H) || (parent_type == "column" && dir == Dir::V);
    if same_dir && parent.get("children").is_some_and(Value::is_array) {
        let children = parent
            .get_mut("children")
            .and_then(Value::as_array_mut)
            .expect("children 数组");
        let weight = children
            .get(child_index)
            .and_then(|child| child["size"]["weight"].as_f64())
            .filter(|weight| weight.is_finite() && *weight > 0.0)
            .unwrap_or(1.0);
        if let Some(target) = children.get_mut(child_index) {
            set_weight(target, weight * ratio);
        }
        let new_block = new_block_json(block_id, terminal, weight * (1.0 - ratio));
        let insert = (child_index + 1).min(children.len());
        children.insert(insert, new_block);
        return ApplyResult::Applied;
    }
    let children = parent.get_mut("children").and_then(Value::as_array_mut);
    let Some(children) = children else {
        return ApplyResult::Conflict("分屏目标所在节点没有 children".to_string());
    };
    let Some(target) = children.get(child_index).cloned() else {
        return ApplyResult::Conflict("分屏目标已消失".to_string());
    };
    let outer_size = target.get("size").cloned();
    let container = wrap_split(&target, block_id, terminal, dir, ratio, outer_size);
    children[child_index] = container;
    ApplyResult::Applied
}

fn wrap_split(
    target: &Value,
    block_id: &str,
    terminal: &str,
    dir: Dir,
    ratio: f64,
    outer_size: Option<Value>,
) -> Value {
    let mut inner = target.clone();
    set_weight(&mut inner, ratio);
    let new_block = new_block_json(block_id, terminal, 1.0 - ratio);
    let kind = match dir {
        Dir::H => "row",
        Dir::V => "column",
    };
    let mut container = json!({
        "id": new_app_node_id(),
        "type": kind,
        "children": [inner, new_block],
    });
    if let Some(size) = outer_size {
        if let Some(obj) = container.as_object_mut() {
            obj.insert("size".to_string(), size);
        }
    }
    container
}

fn set_weight(node: &mut Value, weight: f64) {
    let Some(obj) = node.as_object_mut() else {
        return;
    };
    let size = obj.entry("size".to_string()).or_insert_with(|| json!({}));
    if !size.is_object() {
        *size = json!({});
    }
    if let Some(size) = size.as_object_mut() {
        size.insert("weight".to_string(), json!(weight));
    }
}

fn swap(
    doc: &mut Value,
    space_id: &str,
    tab_id: &str,
    terminal_a: &str,
    terminal_b: &str,
    a_before_b: bool,
) -> ApplyResult {
    let Some(space) = find_space_mut(doc, space_id) else {
        return ApplyResult::Conflict(format!("space {space_id} 已消失"));
    };
    let Some(tab) = find_tab_mut(space, tab_id) else {
        return ApplyResult::Conflict(format!("tab {tab_id} 已消失"));
    };
    let Some(root) = tab.get_mut("root") else {
        return ApplyResult::Conflict(format!("tab {tab_id} 没有根节点"));
    };
    let mut path_a = None;
    let mut path_b = None;
    find_block_path(root, terminal_a, &mut Vec::new(), &mut path_a);
    find_block_path(root, terminal_b, &mut Vec::new(), &mut path_b);
    let (Some(path_a), Some(path_b)) = (path_a, path_b) else {
        return ApplyResult::Conflict("交换目标已消失".to_string());
    };
    let mut order = Vec::new();
    collect_raw_terminals(root, &mut order);
    let pos_a = order.iter().position(|t| t == terminal_a);
    let pos_b = order.iter().position(|t| t == terminal_b);
    if let (Some(pa), Some(pb)) = (pos_a, pos_b)
        && (pa < pb) == a_before_b
    {
        return ApplyResult::Satisfied;
    }
    let Some(a_val) = node_at_mut(root, &path_a).cloned() else {
        return ApplyResult::Conflict("交换目标无法定位".to_string());
    };
    let Some(b_val) = node_at_mut(root, &path_b).cloned() else {
        return ApplyResult::Conflict("交换目标无法定位".to_string());
    };
    let size_a = a_val.get("size").cloned();
    let size_b = b_val.get("size").cloned();
    let mut new_a = b_val;
    let mut new_b = a_val;
    match size_a {
        Some(size) => {
            if let Some(obj) = new_a.as_object_mut() {
                obj.insert("size".to_string(), size);
            }
        }
        None => {
            if let Some(obj) = new_a.as_object_mut() {
                obj.remove("size");
            }
        }
    }
    match size_b {
        Some(size) => {
            if let Some(obj) = new_b.as_object_mut() {
                obj.insert("size".to_string(), size);
            }
        }
        None => {
            if let Some(obj) = new_b.as_object_mut() {
                obj.remove("size");
            }
        }
    }
    if let Some(node_a) = node_at_mut(root, &path_a) {
        *node_a = new_a;
    }
    if let Some(node_b) = node_at_mut(root, &path_b) {
        *node_b = new_b;
    }
    ApplyResult::Applied
}

fn resize(
    doc: &mut Value,
    space_id: &str,
    tab_id: &str,
    a: &[String],
    b: &[String],
    before: f32,
    ratio: f32,
) -> ApplyResult {
    let ratio = ratio.clamp(0.05, 0.95) as f64;
    let Some(space) = find_space_mut(doc, space_id) else {
        return ApplyResult::Conflict(format!("space {space_id} 已消失"));
    };
    let Some(tab) = find_tab_mut(space, tab_id) else {
        return ApplyResult::Conflict(format!("tab {tab_id} 已消失"));
    };
    let Some(root) = tab.get_mut("root") else {
        return ApplyResult::Conflict(format!("tab {tab_id} 没有根节点"));
    };
    for terminal in a.iter().chain(b) {
        let mut path = None;
        find_block_path(root, terminal, &mut Vec::new(), &mut path);
        if path.is_none() {
            return ApplyResult::Unmappable(format!("{terminal} 无法对应共享 block"));
        }
    }
    let a_set: BTreeSet<&str> = a.iter().map(String::as_str).collect();
    let b_set: BTreeSet<&str> = b.iter().map(String::as_str).collect();
    let mut target_path = None;
    find_resize_container(root, &a_set, &b_set, &mut Vec::new(), &mut target_path);
    let Some(path) = target_path else {
        return ApplyResult::Unmappable("无法在共享树中无损定位分割线".to_string());
    };
    let Some(container) = node_at_mut(root, &path) else {
        return ApplyResult::Unmappable("分割线容器已消失".to_string());
    };
    let Some(children) = container.get_mut("children").and_then(Value::as_array_mut) else {
        return ApplyResult::Unmappable("分割线容器没有 children".to_string());
    };
    let mut sides = Vec::new();
    let mut sum_a = 0.0;
    let mut sum_b = 0.0;
    for child in children.iter() {
        let mut terms = Vec::new();
        collect_raw_terminals(child, &mut terms);
        let side = if !terms.is_empty() && terms.iter().all(|t| a_set.contains(t.as_str())) {
            0
        } else if !terms.is_empty() && terms.iter().all(|t| b_set.contains(t.as_str())) {
            1
        } else if terms
            .iter()
            .all(|t| !a_set.contains(t.as_str()) && !b_set.contains(t.as_str()))
        {
            2
        } else {
            return ApplyResult::Unmappable("分割线包含无法对应的节点".to_string());
        };
        let weight = child["size"]["weight"]
            .as_f64()
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(1.0);
        if side == 0 {
            sum_a += weight;
        } else if side == 1 {
            sum_b += weight;
        }
        sides.push((side, weight));
    }
    let covered_a: BTreeSet<String> = children
        .iter()
        .flat_map(|child| {
            let mut terms = Vec::new();
            collect_raw_terminals(child, &mut terms);
            terms
        })
        .filter(|t| a_set.contains(t.as_str()))
        .collect();
    let covered_b: BTreeSet<String> = children
        .iter()
        .flat_map(|child| {
            let mut terms = Vec::new();
            collect_raw_terminals(child, &mut terms);
            terms
        })
        .filter(|t| b_set.contains(t.as_str()))
        .collect();
    if covered_a.len() != a_set.len()
        || covered_b.len() != b_set.len()
        || sum_a <= 0.0
        || sum_b <= 0.0
    {
        return ApplyResult::Unmappable("分割线与共享树成员不一致".to_string());
    }
    let total = sum_a + sum_b;
    let current = sum_a / total;
    if (current - ratio).abs() < 1e-4 {
        return ApplyResult::Satisfied;
    }
    if (current - f64::from(before)).abs() > 1e-5 {
        return ApplyResult::Conflict(format!(
            "分割比例已由其他客户端修改（当前 {current:.3}，期望前值 {before:.3}）"
        ));
    }
    for (index, (side, weight)) in sides.into_iter().enumerate() {
        let scale = match side {
            0 => ratio * total / sum_a,
            1 => (1.0 - ratio) * total / sum_b,
            _ => 1.0,
        };
        if side != 2 {
            set_weight(&mut children[index], weight * scale);
        }
    }
    ApplyResult::Applied
}

fn find_resize_container(
    node: &Value,
    a: &BTreeSet<&str>,
    b: &BTreeSet<&str>,
    path: &mut Vec<usize>,
    out: &mut Option<Vec<usize>>,
) {
    if out.is_some() {
        return;
    }
    if let Some(children) = node["children"].as_array() {
        let mut has_a = false;
        let mut has_b = false;
        let mut ok = true;
        let mut seen_a = BTreeSet::new();
        let mut seen_b = BTreeSet::new();
        for child in children {
            let mut terms = Vec::new();
            collect_raw_terminals(child, &mut terms);
            if terms.is_empty() {
                continue;
            }
            let all_a = terms.iter().all(|t| a.contains(t.as_str()));
            let all_b = terms.iter().all(|t| b.contains(t.as_str()));
            let none = terms
                .iter()
                .all(|t| !a.contains(t.as_str()) && !b.contains(t.as_str()));
            if all_a {
                has_a = true;
                for t in terms {
                    if a.contains(t.as_str()) {
                        seen_a.insert(t);
                    }
                }
            } else if all_b {
                has_b = true;
                for t in terms {
                    if b.contains(t.as_str()) {
                        seen_b.insert(t);
                    }
                }
            } else if !none {
                ok = false;
                break;
            }
        }
        if ok && has_a && has_b && seen_a.len() == a.len() && seen_b.len() == b.len() {
            *out = Some(path.clone());
            return;
        }
        for (index, child) in children.iter().enumerate() {
            path.push(index);
            find_resize_container(child, a, b, path, out);
            path.pop();
            if out.is_some() {
                return;
            }
        }
    }
}

fn close(doc: &mut Value, members: &[SharedMember]) -> ApplyResult {
    let view = SharedView::from_doc(doc);
    for placement in view.placements() {
        if let Some(member) = members
            .iter()
            .find(|member| member.terminal == placement.terminal)
            && (member
                .space
                .as_ref()
                .is_some_and(|id| *id != placement.space.id)
                || member
                    .tab
                    .as_ref()
                    .is_some_and(|id| *id != placement.tab.id))
        {
            return ApplyResult::Conflict(format!("{} 的归属已变化", member.terminal));
        }
    }
    let targets: BTreeSet<&str> = members
        .iter()
        .map(|member| member.terminal.as_str())
        .collect();
    if targets.is_empty() {
        return ApplyResult::Satisfied;
    }
    let Some(object) = doc.as_object_mut() else {
        return ApplyResult::Satisfied;
    };
    let Some(spaces) = object.get_mut("spaces").and_then(Value::as_array_mut) else {
        return ApplyResult::Satisfied;
    };
    let mut changed = false;
    let mut index = 0;
    while index < spaces.len() {
        let original_tabs = spaces[index]["tabs"].as_array().map(Vec::len).unwrap_or(0);
        let Some(tabs) = spaces[index].get_mut("tabs").and_then(Value::as_array_mut) else {
            index += 1;
            continue;
        };
        let mut kept_tabs = Vec::with_capacity(tabs.len());
        for mut tab in tabs.drain(..) {
            if let Some(root) = tab.get_mut("root") {
                let (new_root, tab_changed) = close_node(root.clone(), &targets);
                if tab_changed {
                    changed = true;
                }
                if new_root.is_null() {
                    if tab.get("mod").is_none() {
                        continue;
                    }
                    tab["root"] = json!({"type":"row","id":tab["id"],"children":[]});
                    kept_tabs.push(tab);
                    continue;
                }
                if let Some(obj) = tab.as_object_mut() {
                    obj.insert("root".to_string(), new_root);
                }
            }
            kept_tabs.push(tab);
        }
        *tabs = kept_tabs;
        let empty_now = original_tabs > 0 && tabs.is_empty();
        if empty_now && spaces[index].get("mod").is_none() {
            changed = true;
            spaces.remove(index);
            continue;
        }
        index += 1;
    }
    if changed {
        ApplyResult::Applied
    } else {
        ApplyResult::Satisfied
    }
}

fn close_node(node: Value, targets: &BTreeSet<&str>) -> (Value, bool) {
    if node["type"] == "block"
        && node["floating"].as_array().is_none_or(Vec::is_empty)
        && let Some(terminal) = content_terminal(&node)
        && targets.contains(terminal)
    {
        return (Value::Null, true);
    }
    if !node.is_object() {
        return (node, false);
    }
    let kind = node
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut node = node;
    let mut changed = false;
    if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
        let original_len = children.len();
        let mut kept = Vec::with_capacity(children.len());
        for child in children.drain(..) {
            let (new_child, child_changed) = close_node(child, targets);
            if child_changed {
                changed = true;
            }
            if !new_child.is_null() {
                kept.push(new_child);
            }
        }
        *children = kept;
        changed |= children.len() != original_len;
    }
    if let Some(floating) = node.get_mut("floating").and_then(Value::as_array_mut) {
        let original_len = floating.len();
        let mut kept = Vec::with_capacity(floating.len());
        for item in floating.drain(..) {
            let matched =
                content_terminal(&item).is_some_and(|terminal| targets.contains(terminal));
            if matched {
                changed = true;
            } else {
                kept.push(item);
            }
        }
        *floating = kept;
        if floating.is_empty() && original_len > 0 {
            if let Some(obj) = node.as_object_mut() {
                obj.remove("floating");
            }
        }
    }
    if changed
        && matches!(kind.as_str(), "row" | "column")
        && node["children"].as_array().is_some_and(Vec::is_empty)
        && node["floating"].as_array().is_none_or(Vec::is_empty)
        && node.get("mod").is_none()
    {
        return (Value::Null, true);
    }
    (node, changed)
}
