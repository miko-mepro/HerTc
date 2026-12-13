//! BSP 布局：把内容区按 split 树递归切成 pane 矩形。
//!
//! 这是可见几何的唯一来源：绘制、鼠标命中、选区、Kitty 与 resize 都从
//! [`TabGeometry`] 取矩形，不再各自从 split 树重算。`Tab.zoomed` 时只给出
//! 聚焦 pane 的整块内容区，分割线为空。

use crate::render::border::{self, Edges, PaneBorders, PaneOutline};
use crate::workspace::model::{Node, Rect, SplitBorder, Tab};

/// 把 ratatui 矩形转成模型矩形。
pub fn from_ratatui(rect: ratatui::layout::Rect) -> Rect {
    Rect {
        x: rect.x,
        y: rect.y,
        w: rect.width,
        h: rect.height,
    }
}

/// 内容区里每个 pane 的标识与矩形。
pub fn pane_rects(tree: &Node, area: Rect) -> Vec<(String, Rect)> {
    let mut raw = Vec::new();
    tree.layout(area, &mut raw);
    raw.into_iter()
        .map(|(pane, rect)| (pane.to_string(), rect))
        .collect()
}

/// 一个 tab 的可见几何。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TabGeometry {
    /// tab 里的 pane 数；`ui.pane_borders = "auto"` 按它判断是否画边框。
    pub pane_count: usize,
    /// 可见 pane 的完整矩形，按树的先序；zoom 时只有聚焦 pane。
    pub panes: Vec<(String, Rect)>,
    /// 每个可见 pane 的边框结论，顺序与 `panes` 一致。
    pub outlines: Vec<(String, PaneOutline)>,
    /// 分割线；zoom 时为空。
    pub splitters: Vec<SplitBorder>,
}

impl TabGeometry {
    /// 该 pane 的可见完整矩形；不在可见几何里时为 `None`。
    pub fn pane_rect(&self, pane: &str) -> Option<Rect> {
        self.panes
            .iter()
            .find(|(id, _)| id == pane)
            .map(|(_, rect)| *rect)
    }

    /// 该 pane 的边框结论；不在可见几何里时为 `None`。
    pub fn outline(&self, pane: &str) -> Option<PaneOutline> {
        self.outlines
            .iter()
            .find(|(id, _)| id == pane)
            .map(|(_, outline)| *outline)
    }
}

/// 按 tab 的 zoom 状态给出可见几何。
///
/// 前置条件：`area` 是内容区矩形。zoom 时聚焦 pane 独占 `area`，边框按原 tab 的
/// pane 数判断 `auto`、按 `outer` 决定外沿；退出 zoom 后按原 split 树恢复。
pub fn tab_geometry(
    tab: &Tab,
    area: Rect,
    mode: PaneBorders,
    gaps: bool,
    outer: bool,
) -> TabGeometry {
    let mut panes = Vec::new();
    tab.tree.panes(&mut panes);
    let pane_count = panes.len();
    if !tab.zoomed {
        return tree_geometry(&tab.tree, area, mode, gaps, outer, Some(&tab.focus));
    }
    let outline = zoomed_outline(area, mode, outer, pane_count > 1);
    TabGeometry {
        pane_count,
        panes: vec![(tab.focus.clone(), area)],
        outlines: vec![(tab.focus.clone(), outline)],
        splitters: Vec::new(),
    }
}

/// 聚焦 pane 独占内容区时的边框。
pub fn zoomed_outline(area: Rect, mode: PaneBorders, outer: bool, multiple_panes: bool) -> PaneOutline {
    let edges = if mode.shows(multiple_panes) && outer {
        Edges::ALL
    } else {
        Edges::NONE
    };
    PaneOutline { rect: area, edges, focused: true }
}

/// 按 split 树给出几何；`focus` 是聚焦 pane，`None` 表示没有聚焦。
pub fn tree_geometry(
    tree: &Node,
    area: Rect,
    mode: PaneBorders,
    gaps: bool,
    outer: bool,
    focus: Option<&str>,
) -> TabGeometry {
    let placed = pane_rects(tree, area);
    let outlines = border::pane_outlines(tree, area, mode, gaps, outer, focus);
    TabGeometry {
        pane_count: placed.len(),
        panes: placed,
        outlines,
        splitters: tree.splits(area),
    }
}
