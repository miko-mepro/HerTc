//! 结构模型：spaces、tabs、split 树、焦点与布局矩形。
//!
//! 文档 schema 与 `design.md` 的 D3 一致：`schema`、`spaces[].tabs[].tree`。
//! 焦点写在 `tab.focus`，滚动位置与浮层状态属于本地瞬态，不进入模型。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::worktree::model::WorktreeSpaceMembership;
use crate::workspace::sync::{SharedMember, SharedOp};
use crate::workspace::worktree::remove::WorktreeRemoval;

/// 结构文档的 schema 版本。
pub const SCHEMA: u32 = 1;

/// app 对象的本地名字覆盖：adoptions 的值。
/// 对应上游 `herdrsource/hc-tui/crates/hc-tui/src/structure/mod.rs` 的 `Adoption`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Adoption {
    /// 本地显示名。
    pub name: String,
    /// 是否由用户命名；tab 的命名状态取此值。
    #[serde(default)]
    pub custom_label: bool,
}

/// 一个完整的结构。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    /// schema 版本。
    pub schema: u32,
    /// 按 `order` 排列的 spaces。
    pub spaces: Vec<Space>,
    /// 已分配的最大本地标识序号。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_id: Option<u64>,
    /// app 对象的 id 到本地名字覆盖；只在用户重命名 app 对象时写入。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub adoptions: BTreeMap<String, Adoption>,
    /// 删除 checkout 期间保留的操作及终端身份，与结构一起提交。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_worktree_remove: Vec<WorktreeRemoval>,
    /// 已分配给普通共享操作的最大序号。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_seq: Option<u64>,
    /// 本地已提交、等待写入 `herdr-app` 或 `where` 的操作，按序号排列。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_shared: Vec<SharedOp>,
    /// 两阶段关闭中已从本地结构移除、等待核实终端结果的成员。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_close: Vec<SharedMember>,
    /// 是否已以共享文档为基准完成首次核对；旧文档缺省为假。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared_initialized: bool,
    /// 最近一次读取到的共享显式名（space/tab id 到 name），用于改名冲突前值。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shared_names: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shared_created: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_version: Option<u64>,
}

/// 一个 space：一组 tabs。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Space {
    /// 稳定标识。
    pub id: String,
    /// 显示顺序。
    pub order: u32,
    /// 显示名。
    pub label: String,
    /// 是否由用户命名；假表示名字仍是自动名，随 space 内首个 pane 所在项目更新。
    #[serde(default)]
    pub custom_label: bool,
    /// 创建时的工作目录（绝对路径）；旧文档没有该字段时为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// 已打开 checkout 的持久归属。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorktreeSpaceMembership>,
    /// 按 `order` 排列的 tabs。
    pub tabs: Vec<Tab>,
}

/// 一个 tab：一棵 split 树。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    /// 稳定标识。
    pub id: String,
    /// 显示顺序。
    pub order: u32,
    /// 显示名。
    pub label: String,
    /// 是否已被用户命名；假表示名字仍是默认名。
    #[serde(default)]
    pub custom_label: bool,
    /// 是否只显示聚焦 pane。
    pub zoomed: bool,
    /// 分屏树。
    pub tree: Node,
    /// 聚焦的 pane 标识。
    pub focus: String,
}

/// split 方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dir {
    /// 左右切分：`a` 在左。
    H,
    /// 上下切分：`a` 在上。
    V,
}

/// 分屏树：叶子是一个 pane，内部节点是一次切分。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Node {
    /// 一次切分。
    Split(Split),
    /// 一个 pane。
    Leaf(Leaf),
}

/// 一次切分：`a` 与 `b` 按 `ratio` 分配空间。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Split {
    /// 切分方向。
    pub dir: Dir,
    /// `a` 占的比例，范围 `(0, 1)`。
    pub ratio: f32,
    /// 第一个子节点。
    pub a: Box<Node>,
    /// 第二个子节点。
    pub b: Box<Node>,
}

/// 深度序中的一项：所属 space、tab 的标识，以及 pane 的标识与终端地址。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneEntry<'a> {
    /// space 标识。
    pub space: &'a str,
    /// tab 标识。
    pub tab: &'a str,
    /// pane 标识。
    pub pane: &'a str,
    /// 终端地址。
    pub terminal: &'a str,
}

/// 一个 pane：稳定标识、它引用的终端地址与可读标签。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Leaf {
    /// pane 的稳定标识。
    pub pane: String,
    /// 终端地址（`t7`）。
    pub terminal: String,
    /// 用户给的标签；没有标签时为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// 无修饰键的右键是否交给启用鼠标上报的终端。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub right_click_passthrough: bool,
    /// 恢复临时 zoom pane 所属 tab 的状态。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay: Option<OverlayPaneState>,
}

/// 创建临时 zoom pane 前的 tab 状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayPaneState {
    /// 发起命令的 pane 及其终端地址。
    pub previous_focus: String,
    pub previous_terminal: String,
    /// 发起命令之前的 zoom。
    pub previous_zoomed: bool,
}

/// 屏幕上的一个矩形，单位是单元格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// 左边界。
    pub x: u16,
    /// 上边界。
    pub y: u16,
    /// 宽。
    pub w: u16,
    /// 高。
    pub h: u16,
}

/// 方向导航的目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    /// 左。
    Left,
    /// 右。
    Right,
    /// 上。
    Up,
    /// 下。
    Down,
}

/// 一条分割线：路径、方向、位置、比例与所在区域。
#[derive(Debug, Clone, PartialEq)]
pub struct SplitBorder {
    /// 从根开始的 a/b 方向。
    pub path: Vec<bool>,
    /// 切分方向。
    pub dir: Dir,
    /// 分割线的列（`Dir::H`）或行（`Dir::V`）。
    pub pos: u16,
    /// `a` 占的比例。
    pub ratio: f32,
    /// 这次切分占据的区域。
    pub area: Rect,
}

impl Workspace {
    /// 一个 space、一个 tab、一个 pane 的默认结构。
    pub fn with_terminal(terminal: &str) -> Self {
        Self {
            schema: SCHEMA,
            spaces: vec![Space {
                id: "sp-1".to_string(),
                order: 0,
                label: "1".to_string(),
                custom_label: false,
                cwd: None,
                worktree: None,
                tabs: vec![Tab {
                    id: "tab-1".to_string(),
                    order: 0,
                    label: "1".to_string(),
                    custom_label: false,
                    zoomed: false,
                    tree: Node::Leaf(Leaf {
                        pane: "pane-1".to_string(),
                        terminal: terminal.to_string(),
                        label: None,
                        right_click_passthrough: false,
                        overlay: None,
                    }),
                    focus: "pane-1".to_string(),
                }],
            }],
            last_id: None,
            adoptions: BTreeMap::new(),
            pending_worktree_remove: Vec::new(),
            shared_seq: None,
            pending_shared: Vec::new(),
            pending_close: Vec::new(),
            shared_initialized: false,
            shared_names: BTreeMap::new(),
            shared_created: BTreeMap::new(),
            shared_version: None,
        }
    }

    /// 一个 space、一个 tab、一个 pane 的默认结构，space 与 tab 用给定的 app 兼容 id。
    pub fn with_terminal_in(terminal: &str, space: &str, tab: &str) -> Self {
        let mut workspace = Self::with_terminal(terminal);
        workspace.spaces[0].id = space.to_string();
        workspace.spaces[0].tabs[0].id = tab.to_string();
        workspace
    }

    /// 把 adoptions 里的名字覆盖到同名 space/tab 上。
    pub fn apply_adoptions(&mut self) {
        let adoptions = &self.adoptions;
        for space in &mut self.spaces {
            if let Some(adoption) = adoptions.get(&space.id) {
                space.label = adoption.name.clone();
                space.custom_label = adoption.custom_label;
            }
            for tab in &mut space.tabs {
                if let Some(adoption) = adoptions.get(&tab.id) {
                    tab.label = adoption.name.clone();
                    tab.custom_label = adoption.custom_label;
                }
            }
        }
    }

    /// 移除不再对应结构里 space 或 tab 的 adoptions，保持无悬空条目。
    pub fn prune_adoptions(&mut self) {
        let spaces: BTreeSet<String> =
            self.spaces.iter().map(|space| space.id.clone()).collect();
        let tabs: BTreeSet<String> = self
            .spaces
            .iter()
            .flat_map(|space| space.tabs.iter().map(|tab| tab.id.clone()))
            .collect();
        self.adoptions
            .retain(|id, _| spaces.contains(id) || tabs.contains(id));
    }

    /// 按标识取 space。
    pub fn space(&self, id: &str) -> Option<&Space> {
        self.spaces.iter().find(|space| space.id == id)
    }

    /// 按标识取可变 space。
    pub fn space_mut(&mut self, id: &str) -> Option<&mut Space> {
        self.spaces.iter_mut().find(|space| space.id == id)
    }

    /// 按标识取 tab。
    pub fn tab(&self, space: &str, tab: &str) -> Option<&Tab> {
        self.space(space)?
            .tabs
            .iter()
            .find(|item| item.id == tab)
    }

    /// 按标识取可变 tab。
    pub fn tab_mut(&mut self, space: &str, tab: &str) -> Option<&mut Tab> {
        self.space_mut(space)?
            .tabs
            .iter_mut()
            .find(|item| item.id == tab)
    }

    /// 按 `order` 排序所有 space 与 tab。
    pub fn sort(&mut self) {
        self.spaces.sort_by_key(|space| space.order);
        for space in &mut self.spaces {
            space.tabs.sort_by_key(|tab| tab.order);
        }
    }

    /// 所有 pane 的 `(pane, terminal)`，按树序遍历。
    pub fn panes(&self) -> Vec<(&str, &str)> {
        let mut out = Vec::new();
        for space in &self.spaces {
            for tab in &space.tabs {
                tab.tree.panes(&mut out);
            }
        }
        out
    }

    /// 全部 pane 的深度序：按 space 的 `order`、tab 的 `order`，
    /// 再按 split 树先序（`a` 子树先于 `b` 子树）。
    pub fn ordered_panes(&self) -> Vec<PaneEntry<'_>> {
        let mut spaces: Vec<&Space> = self.spaces.iter().collect();
        spaces.sort_by_key(|space| space.order);
        let mut out = Vec::new();
        for space in spaces {
            let mut tabs: Vec<&Tab> = space.tabs.iter().collect();
            tabs.sort_by_key(|tab| tab.order);
            for tab in tabs {
                let mut panes = Vec::new();
                tab.tree.panes(&mut panes);
                for (pane, terminal) in panes {
                    out.push(PaneEntry {
                        space: &space.id,
                        tab: &tab.id,
                        pane,
                        terminal,
                    });
                }
            }
        }
        out
    }

    /// 所有 tab 的终端地址。
    pub fn tab_terminals(&self, space: &str, tab: &str) -> Vec<String> {
        let Some(tab) = self.tab(space, tab) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut panes = Vec::new();
        tab.tree.panes(&mut panes);
        for (_, terminal) in panes {
            out.push(terminal.to_string());
        }
        out
    }
}

impl Node {
    /// 保留符合条件的 pane，并收起只剩一个子节点的 split。
    pub(super) fn retain_panes(self, keep: &impl Fn(&Leaf) -> bool) -> Option<Self> {
        match self {
            Self::Leaf(leaf) => keep(&leaf).then_some(Self::Leaf(leaf)),
            Self::Split(split) => match (split.a.retain_panes(keep), split.b.retain_panes(keep)) {
                (Some(a), Some(b)) => Some(Self::Split(Split { a: Box::new(a), b: Box::new(b), ..split })),
                (Some(node), None) | (None, Some(node)) => Some(node),
                (None, None) => None,
            },
        }
    }

    /// 树中指定 pane 引用的终端地址。
    pub fn terminal(&self, pane: &str) -> Option<&str> {
        self.leaf(pane).map(|leaf| leaf.terminal.as_str())
    }

    /// 树中指定 pane 的终端引用及设置。
    pub fn leaf(&self, pane: &str) -> Option<&Leaf> {
        match self {
            Node::Leaf(leaf) => (leaf.pane == pane).then_some(leaf),
            Node::Split(split) => split.a.leaf(pane).or_else(|| split.b.leaf(pane)),
        }
    }

    pub(super) fn visit_leaves<'a>(&'a self, visit: &mut impl FnMut(&'a Leaf)) {
        match self {
            Node::Leaf(leaf) => visit(leaf),
            Node::Split(split) => {
                split.a.visit_leaves(visit);
                split.b.visit_leaves(visit);
            }
        }
    }

    /// 整棵树的 pane。
    pub fn panes<'a>(&'a self, out: &mut Vec<(&'a str, &'a str)>) {
        self.visit_leaves(&mut |leaf| out.push((&leaf.pane, &leaf.terminal)));
    }

    /// 某个 pane 的标签；没有标签或不在树里时为空。
    pub fn pane_label(&self, pane: &str) -> Option<&str> {
        self.leaf(pane)?.label.as_deref()
    }

    /// 树中的第一个 pane。
    pub fn first_pane(&self) -> Option<&str> {
        match self {
            Node::Leaf(leaf) => Some(&leaf.pane),
            Node::Split(split) => split.a.first_pane().or_else(|| split.b.first_pane()),
        }
    }

    /// 整棵树的布局：按比例把 `rect` 递归切分。
    pub fn layout<'a>(&'a self, rect: Rect, out: &mut Vec<(&'a str, Rect)>) {
        match self {
            Node::Leaf(leaf) => out.push((&leaf.pane, rect)),
            Node::Split(split) => {
                let (a, b) = split_rect(rect, split.dir, split.ratio);
                split.a.layout(a, out);
                split.b.layout(b, out);
            }
        }
    }

    /// 整棵树的分割线，按先序：父节点在前，`a` 子树先于 `b` 子树。
    pub fn splits(&self, area: Rect) -> Vec<SplitBorder> {
        let mut out = Vec::new();
        self.collect_splits(area, &mut Vec::new(), &mut out);
        out
    }

    fn collect_splits(&self, area: Rect, path: &mut Vec<bool>, out: &mut Vec<SplitBorder>) {
        let Node::Split(split) = self else {
            return;
        };
        let (a, b) = split_rect(area, split.dir, split.ratio);
        let pos = match split.dir {
            Dir::H => a.x + a.w,
            Dir::V => a.y + a.h,
        };
        out.push(SplitBorder {
            path: path.clone(),
            dir: split.dir,
            pos,
            ratio: split.ratio,
            area,
        });
        path.push(false);
        split.a.collect_splits(a, path, out);
        path.pop();
        path.push(true);
        split.b.collect_splits(b, path, out);
        path.pop();
    }

    /// 路径所指切分的比例；路径不落在切分上时为空。
    pub fn ratio_at(&self, path: &[bool]) -> Option<f32> {
        let mut node = self;
        for step in path {
            let Node::Split(split) = node else {
                return None;
            };
            node = if *step { &split.b } else { &split.a };
        }
        match node {
            Node::Split(split) => Some(split.ratio),
            Node::Leaf(_) => None,
        }
    }
}

impl Space {
    /// 树序里的第一个 pane 与它的终端地址；规则同 herdr app 的 `display_name_from`。
    pub fn first_pane(&self) -> Option<(&str, &str)> {
        let tab = self.tabs.first()?;
        let pane = tab.tree.first_pane()?;
        Some((pane, tab.tree.terminal(pane)?))
    }
}

impl Tab {
    /// 本地自动编号随 tab 的顺序变化。旧 doc 可含显式文本，app 的名字由其 doc 提供。
    pub(super) fn set_order(&mut self, order: u32) {
        self.order = order;
        let number = u64::from(order) + 1;
        if !self.custom_label && !crate::workspace::adopt::is_app_tab_id(&self.id)
            && (self.label.is_empty() || self.label.parse::<u64>().is_ok_and(|old| old != number))
        {
            self.label = number.to_string();
        }
    }

    /// 原焦点仍在同一 tab 并引用同一终端时，沿用本地焦点。
    /// 采纳把 pane id 换成 app 的块 id 时，按终端地址找回对应的新 pane。
    pub(super) fn preserve_focus(&mut self, local: &Tab) {
        let Some(terminal) = local.tree.terminal(&local.focus) else {
            return;
        };
        if self.tree.terminal(&local.focus) == Some(terminal) {
            self.focus.clone_from(&local.focus);
            return;
        }
        let mut panes = Vec::new();
        self.tree.panes(&mut panes);
        if let Some((pane, _)) = panes
            .iter()
            .find(|(_, address)| *address == terminal)
        {
            self.focus = (*pane).to_string();
        }
    }

    /// 按 `nav` 调整聚焦 pane 相邻分割线的目标：路径与新比例。
    pub fn resize_target(&self, nav: Nav, area: Rect) -> Option<(Vec<bool>, f32)> {
        let mut panes = Vec::new();
        self.tree.layout(area, &mut panes);
        let focused = panes
            .iter()
            .find(|(pane, _)| *pane == self.focus)
            .map(|(_, rect)| *rect)?;
        let splits = self.tree.splits(area);
        let target_dir = match nav {
            Nav::Left | Nav::Right => Dir::H,
            Nav::Up | Nav::Down => Dir::V,
        };
        let border = nearest_resize_split(&splits, target_dir, focused, nav).or_else(|| {
            nearest_resize_split(&splits, target_dir, focused, opposite_direction(nav))
        })?;
        let current = self.tree.ratio_at(&border.path)?;
        let delta = if matches!(nav, Nav::Right | Nav::Down) {
            0.05
        } else {
            -0.05
        };
        let next = (current + delta).clamp(0.1, 0.9);
        (next != current).then(|| (border.path.clone(), next))
    }
}

fn nearest_resize_split<'a>(
    splits: &'a [SplitBorder],
    target_dir: Dir,
    focused: Rect,
    nav: Nav,
) -> Option<&'a SplitBorder> {
    splits
        .iter()
        .filter(|split| split.dir == target_dir)
        .filter(|split| split_area_overlaps_focused_pane(split, focused, nav))
        .filter(|split| split_on_requested_edge(split, focused, nav))
        .min_by_key(|split| split_edge_distance(split, focused, nav))
}

fn opposite_direction(nav: Nav) -> Nav {
    match nav {
        Nav::Left => Nav::Right,
        Nav::Right => Nav::Left,
        Nav::Up => Nav::Down,
        Nav::Down => Nav::Up,
    }
}

fn split_on_requested_edge(split: &SplitBorder, focused: Rect, nav: Nav) -> bool {
    split_edge_distance(split, focused, nav) <= 1
}

fn split_area_overlaps_focused_pane(split: &SplitBorder, focused: Rect, nav: Nav) -> bool {
    match nav {
        Nav::Left | Nav::Right => ranges_overlap(split.area.y, split.area.h, focused.y, focused.h),
        Nav::Up | Nav::Down => ranges_overlap(split.area.x, split.area.w, focused.x, focused.w),
    }
}

fn ranges_overlap(a_start: u16, a_len: u16, b_start: u16, b_len: u16) -> bool {
    a_start < b_start + b_len && a_start + a_len > b_start
}

fn split_edge_distance(split: &SplitBorder, focused: Rect, nav: Nav) -> u32 {
    let line = split.pos as i32;
    match nav {
        Nav::Left => (line - focused.x as i32).unsigned_abs(),
        Nav::Right => (line - (focused.x as i32 + focused.w as i32)).unsigned_abs(),
        Nav::Up => (line - focused.y as i32).unsigned_abs(),
        Nav::Down => (line - (focused.y as i32 + focused.h as i32)).unsigned_abs(),
    }
}

fn split_rect(rect: Rect, dir: Dir, ratio: f32) -> (Rect, Rect) {
    let ratio = ratio.clamp(0.05, 0.95);
    match dir {
        Dir::H => {
            let first = ((rect.w as f32) * ratio).round() as u16;
            let first = first.clamp(1, rect.w.saturating_sub(1).max(1));
            (
                Rect {
                    w: first,
                    ..rect
                },
                Rect {
                    x: rect.x + first,
                    w: rect.w.saturating_sub(first),
                    ..rect
                },
            )
        }
        Dir::V => {
            let first = ((rect.h as f32) * ratio).round() as u16;
            let first = first.clamp(1, rect.h.saturating_sub(1).max(1));
            (
                Rect {
                    h: first,
                    ..rect
                },
                Rect {
                    y: rect.y + first,
                    h: rect.h.saturating_sub(first),
                    ..rect
                },
            )
        }
    }
}

/// 当前 pane 在 `nav` 方向上最近的邻居。
pub fn neighbor<'a>(
    panes: &'a [(&'a str, Rect)],
    current: &str,
    nav: Nav,
) -> Option<&'a str> {
    let current_rect = panes
        .iter()
        .find(|(pane, _)| *pane == current)
        .map(|(_, rect)| *rect)?;
    panes
        .iter()
        .filter(|(pane, _)| *pane != current)
        .filter(|(_, rect)| in_direction(current_rect, *rect, nav))
        .min_by_key(|(_, rect)| distance(current_rect, *rect, nav))
        .map(|(pane, _)| *pane)
}

fn in_direction(current: Rect, other: Rect, nav: Nav) -> bool {
    match nav {
        Nav::Left => other.x + other.w <= current.x,
        Nav::Right => other.x >= current.x + current.w,
        Nav::Up => other.y + other.h <= current.y,
        Nav::Down => other.y >= current.y + current.h,
    }
}

fn distance(current: Rect, other: Rect, nav: Nav) -> u32 {
    let (gap, overlap) = match nav {
        Nav::Left => (current.x as i32 - (other.x + other.w) as i32, overlap_y(current, other)),
        Nav::Right => ((other.x as i32) - (current.x + current.w) as i32, overlap_y(current, other)),
        Nav::Up => (current.y as i32 - (other.y + other.h) as i32, overlap_x(current, other)),
        Nav::Down => ((other.y as i32) - (current.y + current.h) as i32, overlap_x(current, other)),
    };
    let gap = gap.max(0) as u32;
    let overlap_penalty = if overlap { 0 } else { 1000 };
    gap.saturating_mul(2) + overlap_penalty
}

fn overlap_y(a: Rect, b: Rect) -> bool {
    a.y < b.y + b.h && b.y < a.y + a.h
}

fn overlap_x(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w
}
