//! 结构操作：space/tab 的增删改序、split/swap/zoom/导航与 pane 关闭。
//!
//! 所有操作都在内存模型上立即生效，返回被移除的终端地址交给调用方终止。

use std::collections::BTreeMap;

use crate::workspace::model::{Dir, Leaf, Nav, Node, OverlayPaneState, Rect, Space, Split, Workspace};

/// 结构操作失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpError {
    /// space 不存在。
    SpaceNotFound(String),
    /// tab 不存在。
    TabNotFound(String),
    /// pane 不存在。
    PaneNotFound(String),
    /// 对象已改变父级、终端地址或终端身份。
    TargetChanged(String),
    /// 结构为空（没有 space 或 tab 可操作）。
    Empty,
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpError::SpaceNotFound(id) => write!(f, "space 不存在：{id}"),
            OpError::TabNotFound(id) => write!(f, "tab 不存在：{id}"),
            OpError::PaneNotFound(id) => write!(f, "pane 不存在：{id}"),
            OpError::TargetChanged(id) => write!(f, "操作目标已变化：{id}"),
            OpError::Empty => write!(f, "结构为空"),
        }
    }
}

impl std::error::Error for OpError {}

/// 拖拽落位使用完整顺序的两端或同级对象标识。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropTarget {
    Start,
    Before(String),
    After(String),
    End,
}

impl DropTarget {
    /// 按当前结构求移走原项之后的下标。
    pub fn destination<'a>(
        &self,
        mut items: impl ExactSizeIterator<Item = &'a str> + Clone,
        source: &str,
    ) -> Result<usize, OpError> {
        let source_index = items
            .clone()
            .position(|id| id == source)
            .ok_or_else(|| OpError::TargetChanged(source.to_string()))?;
        let insert = match self {
            Self::Start => 0,
            Self::End => items.len(),
            Self::Before(anchor) | Self::After(anchor) => {
                let index = items
                    .position(|id| id == anchor)
                    .ok_or_else(|| OpError::TargetChanged(anchor.clone()))?;
                index + usize::from(matches!(self, Self::After(_)))
            }
        };
        Ok(insert - usize::from(source_index < insert))
    }
}

/// 操作发起时的对象及其所属结构。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Space(String),
    Tab {
        space: String,
        tab: String,
    },
    Pane {
        space: String,
        tab: String,
        pane: String,
        terminal: String,
        created_ms: Option<u64>,
    },
}

impl Target {
    /// 目标所属的 space。
    pub fn space_id(&self) -> &str {
        match self {
            Self::Space(space) | Self::Tab { space, .. } | Self::Pane { space, .. } => space,
        }
    }

    /// 目标自己的标识。
    pub fn id(&self) -> &str {
        match self {
            Self::Space(space) => space,
            Self::Tab { tab, .. } => tab,
            Self::Pane { pane, .. } => pane,
        }
    }

    /// 捕获指定 pane 的父级和终端地址。
    pub fn pane(
        workspace: &Workspace,
        space: &str,
        tab: &str,
        pane: &str,
    ) -> Result<Self, OpError> {
        let target = workspace
            .tab(space, tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        let terminal = target
            .tree
            .terminal(pane)
            .ok_or_else(|| OpError::PaneNotFound(pane.to_string()))?;
        Ok(Self::Pane {
            space: space.to_string(),
            tab: tab.to_string(),
            pane: pane.to_string(),
            terminal: terminal.to_string(),
            created_ms: None,
        })
    }

    /// 复核对象仍属于原父级，且 pane 仍引用同一个终端地址。
    pub fn validate(&self, workspace: &Workspace) -> Result<(), OpError> {
        let (id, matches) = match self {
            Self::Space(space) => (space, workspace.space(space).is_some()),
            Self::Tab { space, tab } => (tab, workspace.tab(space, tab).is_some()),
            Self::Pane {
                space, tab, pane, terminal, ..
            } => (
                pane,
                workspace
                    .tab(space, tab)
                    .and_then(|tab| tab.tree.terminal(pane))
                    == Some(terminal.as_str()),
            ),
        };
        if !matches {
            return Err(OpError::TargetChanged(id.clone()));
        }
        Ok(())
    }
}

impl Space {
    /// 下一个自动 tab 名取当前 tab 数加一。
    pub fn next_tab_label(&self) -> String {
        (self.tabs.len() + 1).to_string()
    }
}

impl Workspace {
    /// 新建 space 并放入一个 tab 与 pane；返回 `(space, tab, pane)`。
    pub fn new_space(
        &mut self,
        label: &str,
        terminal: &str,
        cwd: Option<&str>,
    ) -> (String, String, String) {
        let space = self.next_id("sp");
        let tab = self.next_id("tab");
        self.new_space_with(label, terminal, cwd, space, tab)
    }

    /// 以给定的 space/tab id 新建 space 并放入一个 tab 与 pane；
    /// 用于普通创建时让 core 标签与本地结构共用同一组 app 兼容 id。
    pub fn new_space_with(
        &mut self,
        label: &str,
        terminal: &str,
        cwd: Option<&str>,
        space: String,
        tab: String,
    ) -> (String, String, String) {
        let pane = self.next_id("pane");
        let order = self.spaces.len() as u32;
        self.spaces.push(crate::workspace::model::Space {
            id: space.clone(),
            order,
            label: label.to_string(),
            custom_label: false,
            cwd: cwd.map(str::to_string),
            worktree: None,
            tabs: vec![crate::workspace::model::Tab {
                id: tab.clone(),
                order: 0,
                label: "1".to_string(),
                custom_label: false,
                zoomed: false,
                tree: Node::Leaf(Leaf {
                    pane: pane.clone(),
                    terminal: terminal.to_string(),
                    label: None,
                    right_click_passthrough: false,
                    overlay: None,
                }),
                focus: pane.clone(),
            }],
        });
        (space, tab, pane)
    }

    /// 重命名 space；空名不改变结构。提交的名字转为用户命名，不再随项目更新。
    pub fn rename_space(&mut self, space: &str, label: &str) -> Result<(), OpError> {
        let label = label.trim();
        if label.is_empty() {
            return Ok(());
        }
        let target = self
            .space_mut(space)
            .ok_or_else(|| OpError::SpaceNotFound(space.to_string()))?;
        target.label = label.to_string();
        target.custom_label = true;
        Ok(())
    }

    /// 把派生的自动名写到未由用户命名的 space；返回是否有改动。
    pub fn apply_space_labels(&mut self, labels: &BTreeMap<String, String>) -> bool {
        let mut changed = false;
        for space in &mut self.spaces {
            if space.custom_label {
                continue;
            }
            let Some(label) = labels.get(&space.id) else {
                continue;
            };
            if !label.is_empty() && space.label != *label {
                space.label.clone_from(label);
                changed = true;
            }
        }
        changed
    }

    /// 关闭 space，返回其全部终端地址。
    pub fn close_space(&mut self, space: &str) -> Result<Vec<String>, OpError> {
        let position = self
            .spaces
            .iter()
            .position(|item| item.id == space)
            .ok_or_else(|| OpError::SpaceNotFound(space.to_string()))?;
        self.remember_ids();
        let removed = self.spaces.remove(position);
        let mut terminals = Vec::new();
        for tab in &removed.tabs {
            let mut panes = Vec::new();
            tab.tree.panes(&mut panes);
            terminals.extend(panes.into_iter().map(|(_, terminal)| terminal.to_string()));
        }
        for (index, item) in self.spaces.iter_mut().enumerate() {
            item.order = index as u32;
        }
        Ok(terminals)
    }

    /// 按当前 space 顺序求稳定落位并重排。
    pub fn move_space_to(&mut self, space: &str, drop: &DropTarget) -> Result<bool, OpError> {
        let to = drop.destination(self.spaces.iter().map(|item| item.id.as_str()), space)?;
        self.move_space(space, to)
    }

    /// 把 space 移到 `to` 位置；有变化返回 `true`，已在原位返回 `false` 且不重排 `order`。
    pub fn move_space(&mut self, space: &str, to: usize) -> Result<bool, OpError> {
        let position = self
            .spaces
            .iter()
            .position(|item| item.id == space)
            .ok_or_else(|| OpError::SpaceNotFound(space.to_string()))?;
        let to = to.min(self.spaces.len() - 1);
        if to == position {
            return Ok(false);
        }
        let item = self.spaces.remove(position);
        self.spaces.insert(to, item);
        for (index, item) in self.spaces.iter_mut().enumerate() {
            item.order = index as u32;
        }
        Ok(true)
    }

    /// 以给定的自动名称在 space 中插入 tab；返回 `(tab, pane)`。
    pub fn new_tab(&mut self, space: &str, label: &str, terminal: &str) -> Result<(String, String), OpError> {
        self.insert_tab(space, Some(label), false, terminal, None)
    }

    /// 在 space 中新建 tab，空名按当前 tab 数自动命名。
    pub fn new_tab_named(
        &mut self,
        space: &str,
        label: Option<&str>,
        terminal: &str,
    ) -> Result<(String, String), OpError> {
        self.new_tab_named_with_id(space, label, terminal, None)
    }

    /// 在 space 中新建 tab，可指定 app 兼容的 tab id；`id` 为空时用本地序号。
    pub fn new_tab_named_with_id(
        &mut self,
        space: &str,
        label: Option<&str>,
        terminal: &str,
        id: Option<&str>,
    ) -> Result<(String, String), OpError> {
        let label = label.map(str::trim).filter(|label| !label.is_empty());
        self.insert_tab(space, label, label.is_some(), terminal, id)
    }

    fn insert_tab(
        &mut self,
        space: &str,
        label: Option<&str>,
        custom_label: bool,
        terminal: &str,
        id: Option<&str>,
    ) -> Result<(String, String), OpError> {
        if self.space(space).is_none() {
            return Err(OpError::SpaceNotFound(space.to_string()));
        }
        let tab = match id {
            Some(id) => id.to_string(),
            None => self.next_id("tab"),
        };
        let pane = self.next_id("pane");
        let target = self.space_mut(space).expect("space 已存在");
        let order = target.tabs.len() as u32;
        let label = label.map_or_else(|| target.next_tab_label(), str::to_owned);
        target.tabs.push(crate::workspace::model::Tab {
            id: tab.clone(),
            order,
            label,
            custom_label,
            zoomed: false,
            tree: Node::Leaf(Leaf {
                pane: pane.clone(),
                terminal: terminal.to_string(),
                label: None,
                right_click_passthrough: false,
                overlay: None,
            }),
            focus: pane.clone(),
        });
        Ok((tab, pane))
    }

    /// 重命名 tab；空名不改变结构，名字没变时不改变命名状态。
    pub fn rename_tab(&mut self, space: &str, tab: &str, label: &str) -> Result<(), OpError> {
        let label = label.trim();
        let target = self
            .tab_mut(space, tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        if label.is_empty() || label == target.label {
            return Ok(());
        }
        target.label = label.to_string();
        target.custom_label = true;
        Ok(())
    }

    /// 给 pane 一个标签；空名清除标签。
    pub fn set_pane_label(
        &mut self,
        space: &str,
        tab: &str,
        pane: &str,
        label: &str,
    ) -> Result<(), OpError> {
        let label = label.trim();
        let target = self
            .tab_mut(space, tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        let leaf = leaf_mut(&mut target.tree, pane)
            .ok_or_else(|| OpError::PaneNotFound(pane.to_string()))?;
        leaf.label = (!label.is_empty()).then(|| label.to_string());
        Ok(())
    }

    /// 保存 pane 的右键透传设置。
    pub fn set_right_click_passthrough(
        &mut self,
        space: &str,
        tab: &str,
        pane: &str,
        enabled: bool,
    ) -> Result<(), OpError> {
        let tab = self.tab_mut(space, tab).ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        let leaf = leaf_mut(&mut tab.tree, pane).ok_or_else(|| OpError::PaneNotFound(pane.to_string()))?;
        leaf.right_click_passthrough = enabled;
        Ok(())
    }

    /// 关闭 tab，返回其终端地址；space 因此变空时一并关闭。
    pub fn close_tab(&mut self, space: &str, tab: &str) -> Result<Vec<String>, OpError> {
        let terminals = self.tab_terminals(space, tab);
        let target = self
            .space(space)
            .ok_or_else(|| OpError::SpaceNotFound(space.to_string()))?;
        let position = target
            .tabs
            .iter()
            .position(|item| item.id == tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        self.remember_ids();
        let target = self.space_mut(space).expect("space 已存在");
        target.tabs.remove(position);
        for (index, item) in target.tabs.iter_mut().enumerate() {
            item.set_order(index as u32);
        }
        if self.space(space).is_some_and(|item| item.tabs.is_empty()) {
            let position = self
                .spaces
                .iter()
                .position(|item| item.id == space)
                .expect("space 刚被确认存在");
            self.spaces.remove(position);
            for (index, item) in self.spaces.iter_mut().enumerate() {
                item.order = index as u32;
            }
        }
        Ok(terminals)
    }

    /// 把 tab 前后移动一位，两端回绕；只有一项时不动。
    pub fn move_tab_by(&mut self, space: &str, tab: &str, forward: bool) -> Result<(), OpError> {
        let target = self
            .space(space)
            .ok_or_else(|| OpError::SpaceNotFound(space.to_string()))?;
        let count = target.tabs.len();
        if count < 2 {
            return Ok(());
        }
        let position = target
            .tabs
            .iter()
            .position(|item| item.id == tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        let to = if forward {
            (position + 1) % count
        } else {
            (position + count - 1) % count
        };
        self.move_tab(space, tab, to).map(|_| ())
    }

    /// 在 tab 内循环切换焦点 pane，返回新焦点。
    pub fn cycle_focus(
        &mut self,
        space: &str,
        tab: &str,
        forward: bool,
    ) -> Result<Option<String>, OpError> {
        let target = self
            .tab_mut(space, tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        if target.zoomed {
            return Ok(None);
        }
        let mut panes = Vec::new();
        target.tree.panes(&mut panes);
        if panes.len() < 2 {
            return Ok(None);
        }
        let current = target.focus.clone();
        let index = panes
            .iter()
            .position(|(pane, _)| *pane == current)
            .unwrap_or(0);
        let next = if forward {
            (index + 1) % panes.len()
        } else {
            (index + panes.len() - 1) % panes.len()
        };
        let next = panes[next].0.to_string();
        target.focus = next.clone();
        Ok(Some(next))
    }

    /// 与 `nav` 方向上相邻的 pane 交换位置；没有邻居时不改结构。
    pub fn swap_neighbor(
        &mut self,
        space: &str,
        tab: &str,
        nav: Nav,
        area: Rect,
    ) -> Result<(), OpError> {
        let (focus, neighbour) = {
            let target = self
                .tab(space, tab)
                .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
            let mut placed = Vec::new();
            target.tree.layout(area, &mut placed);
            let neighbour =
                crate::workspace::model::neighbor(&placed, &target.focus, nav).map(str::to_string);
            (target.focus.clone(), neighbour)
        };
        let Some(neighbour) = neighbour else {
            return Ok(());
        };
        self.swap(space, tab, &focus, &neighbour)
    }

    /// 把 tab 移到 `to` 位置；有变化返回 `true`，已在原位返回 `false` 且不重排 `order`。
    pub fn move_tab(&mut self, space: &str, tab: &str, to: usize) -> Result<bool, OpError> {
        let target = self
            .space_mut(space)
            .ok_or_else(|| OpError::SpaceNotFound(space.to_string()))?;
        let position = target
            .tabs
            .iter()
            .position(|item| item.id == tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        let to = to.min(target.tabs.len() - 1);
        if to == position {
            return Ok(false);
        }
        let item = target.tabs.remove(position);
        target.tabs.insert(to, item);
        for (index, item) in target.tabs.iter_mut().enumerate() {
            item.set_order(index as u32);
        }
        Ok(true)
    }

    /// 把聚焦 pane 一分为二，新 pane 在 `dir` 的 `b` 侧；焦点移到新 pane。
    /// 返回新 pane 的标识。
    pub fn split(
        &mut self,
        space: &str,
        tab: &str,
        dir: Dir,
        terminal: &str,
    ) -> Result<String, OpError> {
        let focus = self.tab(space, tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?
            .focus.clone();
        self.split_at(space, tab, &focus, dir, terminal)
    }

    /// 把指定 pane 一分为二，焦点移到新 pane。
    pub fn split_at(
        &mut self,
        space: &str,
        tab: &str,
        source: &str,
        dir: Dir,
        terminal: &str,
    ) -> Result<String, OpError> {
        Target::pane(self, space, tab, source)?;
        let pane = self.next_id("pane");
        let target = self.tab_mut(space, tab).expect("tab 已存在");
        let leaf = Node::Leaf(Leaf {
            pane: pane.clone(),
            terminal: terminal.to_string(),
            label: None,
            right_click_passthrough: false,
            overlay: None,
        });
        split_leaf(&mut target.tree, source, dir, leaf)?;
        target.focus = pane.clone();
        target.zoomed = false;
        Ok(pane)
    }

    /// 按发起 pane 拆分临时 zoom pane，保存所属 tab 的恢复引用。
    pub fn split_overlay_at(
        &mut self,
        space: &str,
        tab: &str,
        source: &str,
        terminal: &str,
    ) -> Result<String, OpError> {
        let target = self.tab(space, tab).ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        let previous_terminal = target.tree.terminal(source)
            .ok_or_else(|| OpError::PaneNotFound(source.to_string()))?;
        let overlay = OverlayPaneState {
            previous_focus: source.to_string(),
            previous_terminal: previous_terminal.to_string(),
            previous_zoomed: target.zoomed,
        };
        let pane = self.split_at(space, tab, source, Dir::H, terminal)?;
        let target = self.tab_mut(space, tab).expect("已拆分该 tab");
        leaf_mut(&mut target.tree, &pane).expect("已创建临时 pane").overlay = Some(overlay);
        target.zoomed = true;
        Ok(pane)
    }

    /// 交换 tab 中两个 pane 的位置与终端引用，焦点跟随原聚焦 pane。
    pub fn swap(&mut self, space: &str, tab: &str, a: &str, b: &str) -> Result<(), OpError> {
        let target = self
            .tab_mut(space, tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        let mut leaves = Vec::new();
        collect_leaves(&mut target.tree, &mut leaves);
        let mut first = None;
        let mut second = None;
        for leaf in &mut leaves {
            if leaf.pane == a {
                first = Some(leaf);
            } else if leaf.pane == b {
                second = Some(leaf);
            }
        }
        let (Some(first), Some(second)) = (first, second) else {
            return Err(OpError::PaneNotFound(format!("{a}/{b}")));
        };
        std::mem::swap(*first, *second);
        Ok(())
    }

    /// 设置 zoom；单 pane 的 tab 保持原状，返回实际 zoom 状态。
    pub fn set_zoom(&mut self, space: &str, tab: &str, zoomed: bool) -> Result<bool, OpError> {
        let target = self
            .tab_mut(space, tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        let mut panes = Vec::new();
        target.tree.panes(&mut panes);
        if panes.len() > 1 {
            target.zoomed = zoomed;
        }
        Ok(target.zoomed)
    }

    /// 聚焦指定 pane。
    pub fn focus(&mut self, space: &str, tab: &str, pane: &str) -> Result<(), OpError> {
        let target = self
            .tab_mut(space, tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        let mut panes = Vec::new();
        target.tree.panes(&mut panes);
        if !panes.iter().any(|(id, _)| *id == pane) {
            return Err(OpError::PaneNotFound(pane.to_string()));
        }
        target.focus = pane.to_string();
        Ok(())
    }

    /// 按方向移动焦点。zoom 状态下不移动，返回当前 pane。
    pub fn navigate(
        &mut self,
        space: &str,
        tab: &str,
        nav: Nav,
        area: Rect,
    ) -> Result<Option<String>, OpError> {
        let target = self
            .tab_mut(space, tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        if target.zoomed {
            return Ok(Some(target.focus.clone()));
        }
        let mut panes = Vec::new();
        target.tree.layout(area, &mut panes);
        let current = target.focus.clone();
        let next = crate::workspace::model::neighbor(&panes, &current, nav).map(str::to_string);
        if let Some(next) = &next {
            target.focus = next.clone();
        }
        Ok(next)
    }

    /// 关闭 pane，返回被移除的终端地址；关闭最后一个 pane 时同时关闭 tab，
    /// 关闭最后一个 tab 时同时关闭 space。
    pub fn close_pane(
        &mut self,
        space: &str,
        tab: &str,
        pane: &str,
    ) -> Result<Vec<String>, OpError> {
        let target = self
            .tab(space, tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        let mut panes = Vec::new();
        target.tree.panes(&mut panes);
        let position = panes
            .iter()
            .position(|(id, _)| *id == pane)
            .ok_or_else(|| OpError::PaneNotFound(pane.to_string()))?;
        let terminal = panes[position].1.to_string();
        if panes.len() == 1 {
            // 最后一个 pane：关闭 tab，连带空 space；`close_tab` 返回其终端。
            return self.close_tab(space, tab);
        }
        let overlay = target.tree.leaf(pane).and_then(|leaf| leaf.overlay.as_ref());
        let focused = target.focus == pane;
        let zoomed = overlay.is_some_and(|state| {
            if focused {
                state.previous_zoomed
            } else {
                target.zoomed
            }
        });
        let next_focus = focused.then(|| {
            if let Some(state) = overlay
                && target.tree.terminal(&state.previous_focus) == Some(state.previous_terminal.as_str())
            {
                return state.previous_focus.clone();
            }
            panes.get(position + 1).unwrap_or_else(|| &panes[position - 1]).0.to_string()
        });
        self.remember_ids();
        let target = self.tab_mut(space, tab).expect("tab 已存在");
        let tree = std::mem::replace(
            &mut target.tree,
            Node::Leaf(Leaf {
                pane: String::new(),
                terminal: String::new(),
                label: None,
                right_click_passthrough: false,
                overlay: None,
            }),
        );
        target.tree = remove_leaf(tree, pane)?
            .ok_or_else(|| OpError::PaneNotFound(pane.to_string()))?;
        target.zoomed = zoomed && matches!(target.tree, Node::Split(_));
        if let Some(focus) = next_focus {
            target.focus = focus;
        }
        Ok(vec![terminal])
    }

    /// 设置从根开始的 a/b 路径指向的 split 的比例。
    pub fn set_ratio(
        &mut self,
        space: &str,
        tab: &str,
        path: &[bool],
        ratio: f32,
    ) -> Result<(), OpError> {
        let target = self
            .tab_mut(space, tab)
            .ok_or_else(|| OpError::TabNotFound(tab.to_string()))?;
        set_ratio_at(&mut target.tree, path, ratio.clamp(0.1, 0.9))
    }

    fn next_id(&mut self, prefix: &str) -> String {
        let id = self.remember_ids() + 1;
        self.last_id = Some(id);
        format!("{prefix}-{id}")
    }

    /// 旧文档从现存的本地标识获取分配序号。
    fn remember_ids(&mut self) -> u64 {
        let mut max = self.last_id.unwrap_or_default();
        let mut visit = |id: &str| {
            if let Some(("sp" | "tab" | "pane", suffix)) = id.split_once('-')
                && let Ok(number) = suffix.parse::<u64>()
            {
                max = max.max(number);
            }
        };
        for space in &self.spaces {
            visit(&space.id);
            for tab in &space.tabs {
                visit(&tab.id);
                let mut panes = Vec::new();
                tab.tree.panes(&mut panes);
                for (pane, _) in panes {
                    visit(pane);
                }
            }
        }
        self.last_id = Some(max);
        max
    }
}

fn collect_leaves<'a>(node: &'a mut Node, out: &mut Vec<&'a mut Leaf>) {
    match node {
        Node::Leaf(leaf) => out.push(leaf),
        Node::Split(split) => {
            collect_leaves(&mut split.a, out);
            collect_leaves(&mut split.b, out);
        }
    }
}

/// 树中某个 pane 的可变叶子。
pub(super) fn leaf_mut<'a>(node: &'a mut Node, pane: &str) -> Option<&'a mut Leaf> {
    match node {
        Node::Leaf(leaf) if leaf.pane == pane => Some(leaf),
        Node::Leaf(_) => None,
        Node::Split(split) => {
            leaf_mut(&mut split.a, pane).or_else(|| leaf_mut(&mut split.b, pane))
        }
    }
}

fn split_leaf(node: &mut Node, focus: &str, dir: Dir, leaf: Node) -> Result<(), OpError> {
    match node {
        Node::Leaf(item) if item.pane == focus => {
            let old = Node::Leaf(item.clone());
            *node = Node::Split(Split {
                dir,
                ratio: 0.5,
                a: Box::new(old),
                b: Box::new(leaf),
            });
            Ok(())
        }
        Node::Leaf(_) => Err(OpError::PaneNotFound(focus.to_string())),
        Node::Split(split) => {
            if contains_pane(&split.a, focus) {
                split_leaf(&mut split.a, focus, dir, leaf)
            } else if contains_pane(&split.b, focus) {
                split_leaf(&mut split.b, focus, dir, leaf)
            } else {
                Err(OpError::PaneNotFound(focus.to_string()))
            }
        }
    }
}

fn set_ratio_at(node: &mut Node, path: &[bool], ratio: f32) -> Result<(), OpError> {
    let Node::Split(split) = node else {
        return Err(OpError::PaneNotFound("split".to_string()));
    };
    if path.is_empty() {
        split.ratio = ratio;
        return Ok(());
    }
    if path[0] {
        set_ratio_at(&mut split.b, &path[1..], ratio)
    } else {
        set_ratio_at(&mut split.a, &path[1..], ratio)
    }
}

fn contains_pane(node: &Node, pane: &str) -> bool {
    match node {
        Node::Leaf(leaf) => leaf.pane == pane,
        Node::Split(split) => contains_pane(&split.a, pane) || contains_pane(&split.b, pane),
    }
}

fn remove_leaf(node: Node, pane: &str) -> Result<Option<Node>, OpError> {
    match node {
        Node::Leaf(leaf) if leaf.pane == pane => Ok(None),
        Node::Leaf(_) => Ok(Some(node)),
        Node::Split(split) => {
            if contains_pane(&split.a, pane) {
                match remove_leaf(*split.a, pane)? {
                    Some(a) => Ok(Some(Node::Split(Split { a: Box::new(a), ..split }))),
                    None => Ok(Some(*split.b)),
                }
            } else if contains_pane(&split.b, pane) {
                match remove_leaf(*split.b, pane)? {
                    Some(b) => Ok(Some(Node::Split(Split { b: Box::new(b), ..split }))),
                    None => Ok(Some(*split.a)),
                }
            } else {
                Err(OpError::PaneNotFound(pane.to_string()))
            }
        }
    }
}
