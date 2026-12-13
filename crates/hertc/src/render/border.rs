//! pane 边框：按 `ui.pane_borders` 与 `ui.pane_outer_borders` 计算每个 pane 的边框，
//! 按 `ui.pane_gaps` 决定相邻 pane 之间如何分隔，并把边框与标签画到 buffer。

use std::collections::HashMap;

use ratatui::buffer::Buffer;
use ratatui::style::{Modifier, Style};

use crate::render::theme::Palette;
use crate::workspace::model::{Node, Rect};

/// 边框档位取自配置，绘制与配置读同一份定义。
pub use crate::config::PaneBorders;

/// 一个 pane 的边框。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Edges {
    /// 上边。
    pub top: bool,
    /// 右边。
    pub right: bool,
    /// 下边。
    pub bottom: bool,
    /// 左边。
    pub left: bool,
}

impl Edges {
    /// 一条边都不画。
    pub const NONE: Edges = Edges {
        top: false,
        right: false,
        bottom: false,
        left: false,
    };

    /// 四条边都画。
    pub const ALL: Edges = Edges {
        top: true,
        right: true,
        bottom: true,
        left: true,
    };

    /// 边框在左右与上下各占的行列数。
    pub fn inset(&self) -> (u16, u16) {
        (
            u16::from(self.left) + u16::from(self.right),
            u16::from(self.top) + u16::from(self.bottom),
        )
    }
}

/// 这个 pane 的边框占用后的内容矩形。
pub fn content_rect(outer: Rect, edges: Edges) -> Rect {
    let (cols, rows) = edges.inset();
    Rect {
        x: outer.x.saturating_add(u16::from(edges.left)),
        y: outer.y.saturating_add(u16::from(edges.top)),
        w: outer.w.saturating_sub(cols),
        h: outer.h.saturating_sub(rows),
    }
}

/// 参与边框计算的 pane：布局给出的完整矩形与是否聚焦。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneInfo {
    /// 布局给出的完整矩形。
    pub rect: Rect,
    /// 是否是聚焦 pane。
    pub focused: bool,
}

/// 一个 pane 计算后的边框。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneOutline {
    /// gap 收缩后的矩形；边框画在这里。
    pub rect: Rect,
    /// 要画的边。
    pub edges: Edges,
    /// 是否聚焦。
    pub focused: bool,
}

/// 按档位、gap 与外沿开关计算所有 pane 的边框。
///
/// 前置条件：`panes` 是同一个内容区里按 split 树得到的完整矩形；返回顺序与输入一致。
pub fn outlines(
    panes: &[PaneInfo],
    mode: PaneBorders,
    gaps: bool,
    outer: bool,
) -> Vec<PaneOutline> {
    let multi_pane = panes.len() > 1;
    let bordered = mode.shows(multi_pane);
    let outer_left = panes.iter().map(|info| info.rect.x).min().unwrap_or(0);
    let outer_top = panes.iter().map(|info| info.rect.y).min().unwrap_or(0);
    let outer_right = panes
        .iter()
        .map(|info| info.rect.x.saturating_add(info.rect.w))
        .max()
        .unwrap_or(0);
    let outer_bottom = panes
        .iter()
        .map(|info| info.rect.y.saturating_add(info.rect.h))
        .max()
        .unwrap_or(0);

    panes
        .iter()
        .map(|info| {
            let right_neighbor = multi_pane
                .then(|| pane_to_right(info.rect, panes))
                .flatten();
            let below_neighbor = multi_pane
                .then(|| pane_below(info.rect, panes))
                .flatten();

            let mut rect = info.rect;
            if multi_pane && gaps && !mode.draws() {
                if right_neighbor.is_some() {
                    rect.w = shrink_for_one_cell_gap(rect.w);
                }
                if below_neighbor.is_some() {
                    rect.h = shrink_for_one_cell_gap(rect.h);
                }
            }

            let edges = if !bordered {
                Edges::NONE
            } else {
                let mut edges = Edges::ALL;
                if !gaps {
                    if right_neighbor.is_some() {
                        edges.right = false;
                    }
                    if below_neighbor.is_some() {
                        edges.bottom = false;
                    }
                }
                if !outer {
                    if info.rect.x == outer_left {
                        edges.left = false;
                    }
                    if info.rect.y == outer_top {
                        edges.top = false;
                    }
                    if info.rect.x.saturating_add(info.rect.w) == outer_right {
                        edges.right = false;
                    }
                    if info.rect.y.saturating_add(info.rect.h) == outer_bottom {
                        edges.bottom = false;
                    }
                }
                edges
            };

            PaneOutline {
                rect,
                edges,
                focused: info.focused,
            }
        })
        .collect()
}

/// 按 split 树给出每个 pane 的标识与边框；顺序与树的先序一致。
///
/// 前置条件：`area` 是内容区矩形，`focus` 是聚焦 pane。
pub fn pane_outlines(
    tree: &Node,
    area: Rect,
    mode: PaneBorders,
    gaps: bool,
    outer: bool,
    focus: Option<&str>,
) -> Vec<(String, PaneOutline)> {
    let mut placed = Vec::new();
    tree.layout(area, &mut placed);
    let panes: Vec<PaneInfo> = placed
        .iter()
        .map(|(pane, rect)| PaneInfo {
            rect: *rect,
            focused: focus == Some(*pane),
        })
        .collect();
    let computed = outlines(&panes, mode, gaps, outer);
    placed
        .into_iter()
        .zip(computed)
        .map(|((pane, _), outline)| (pane.to_string(), outline))
        .collect()
}

/// 边框上显示的标签：手动标签优先，其次按 `show_agent` 取识别出的 agent。
pub fn label<'a>(manual: Option<&'a str>, agent: Option<&'a str>, show_agent: bool) -> Option<&'a str> {
    let manual = manual.map(str::trim).filter(|label| !label.is_empty());
    manual.or_else(|| show_agent.then_some(agent).flatten())
}

/// 把边框与标签画到 buffer；`labels` 与 `outlines` 按下标对应。
pub fn draw(
    buffer: &mut Buffer,
    panes: &[PaneInfo],
    mode: PaneBorders,
    gaps: bool,
    outer: bool,
    labels: &[Option<&str>],
    theme: &Palette,
) {
    let outlines = outlines(panes, mode, gaps, outer);
    draw_outlines(buffer, &outlines, gaps, labels, theme);
}

/// 把已经算好的边框与标签画到 buffer。
pub fn draw_outlines(
    buffer: &mut Buffer,
    outlines: &[PaneOutline],
    gaps: bool,
    labels: &[Option<&str>],
    theme: &Palette,
) {
    let mut cells = HashMap::new();
    for outline in outlines {
        add_border_cells(&mut cells, outline);
    }
    if !gaps {
        connect_cells(&mut cells);
    }

    for (&(x, y), &line) in &cells {
        let symbol = line_cell_symbol(line);
        if symbol.is_empty() {
            continue;
        }
        let focused = outlines
            .iter()
            .any(|outline| outline.focused && line_touches_pane(x, y, outline, gaps));
        if let Some(cell) = buffer.cell_mut((x, y)) {
            cell.set_symbol(symbol);
            cell.set_style(Style::default().fg(theme.pane_border(focused)));
        }
    }

    for (index, outline) in outlines.iter().enumerate() {
        let Some(Some(label)) = labels.get(index) else {
            continue;
        };
        draw_label(buffer, outline, label, theme);
    }
}

/// 一个边框单元格向四个方向伸出的线段。
#[derive(Debug, Clone, Copy, Default)]
struct LineCell {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
}

fn ranges_overlap(a_start: u16, a_len: u16, b_start: u16, b_len: u16) -> bool {
    a_start < b_start.saturating_add(b_len) && b_start < a_start.saturating_add(a_len)
}

fn pane_to_right(rect: Rect, panes: &[PaneInfo]) -> Option<PaneInfo> {
    let right = rect.x.saturating_add(rect.w);
    panes.iter().copied().find(|other| {
        other.rect.x == right
            && other.rect.w > 0
            && ranges_overlap(rect.y, rect.h, other.rect.y, other.rect.h)
    })
}

fn pane_below(rect: Rect, panes: &[PaneInfo]) -> Option<PaneInfo> {
    let bottom = rect.y.saturating_add(rect.h);
    panes.iter().copied().find(|other| {
        other.rect.y == bottom
            && other.rect.h > 0
            && ranges_overlap(rect.x, rect.w, other.rect.x, other.rect.w)
    })
}

fn shrink_for_one_cell_gap(size: u16) -> u16 {
    if size > 1 { size - 1 } else { size }
}

fn add_border_cells(cells: &mut HashMap<(u16, u16), LineCell>, outline: &PaneOutline) {
    let rect = outline.rect;
    if rect.w == 0 || rect.h == 0 {
        return;
    }
    let right = rect.x.saturating_add(rect.w).saturating_sub(1);
    let bottom = rect.y.saturating_add(rect.h).saturating_sub(1);

    if outline.edges.top {
        for x in rect.x..=right {
            let cell = cells.entry((x, rect.y)).or_default();
            cell.left |= x > rect.x;
            cell.right |= x < right;
        }
    }
    if outline.edges.bottom {
        for x in rect.x..=right {
            let cell = cells.entry((x, bottom)).or_default();
            cell.left |= x > rect.x;
            cell.right |= x < right;
        }
    }
    if outline.edges.left {
        for y in rect.y..=bottom {
            let cell = cells.entry((rect.x, y)).or_default();
            cell.up |= y > rect.y;
            cell.down |= y < bottom;
        }
    }
    if outline.edges.right {
        for y in rect.y..=bottom {
            let cell = cells.entry((right, y)).or_default();
            cell.up |= y > rect.y;
            cell.down |= y < bottom;
        }
    }
}

/// 把相邻边框单元格接成连续的线；gap 打开时各 pane 的边框保持独立。
fn connect_cells(cells: &mut HashMap<(u16, u16), LineCell>) {
    let snapshot = cells.clone();
    for (&(x, y), cell) in cells.iter_mut() {
        if let Some(left) = x
            .checked_sub(1)
            .and_then(|left_x| snapshot.get(&(left_x, y)))
        {
            cell.left |= left.left || left.right;
        }
        if let Some(right) = x
            .checked_add(1)
            .and_then(|right_x| snapshot.get(&(right_x, y)))
        {
            cell.right |= right.left || right.right;
        }
        if let Some(up) = y
            .checked_sub(1)
            .and_then(|up_y| snapshot.get(&(x, up_y)))
        {
            cell.up |= up.up || up.down;
        }
        if let Some(down) = y
            .checked_add(1)
            .and_then(|down_y| snapshot.get(&(x, down_y)))
        {
            cell.down |= down.up || down.down;
        }
    }
}

fn line_cell_symbol(line: LineCell) -> &'static str {
    match (line.up, line.down, line.left, line.right) {
        (true, true, true, true) => "┼",
        (true, true, true, false) => "┤",
        (true, true, false, true) => "├",
        (true, false, true, true) => "┴",
        (false, true, true, true) => "┬",
        (true, true, false, false) | (true, false, false, false) | (false, true, false, false) => {
            "│"
        }
        (false, false, true, true) | (false, false, true, false) | (false, false, false, true) => {
            "─"
        }
        (false, true, false, true) => "┌",
        (false, true, true, false) => "┐",
        (true, false, false, true) => "└",
        (true, false, true, false) => "┘",
        _ => "",
    }
}

/// 该单元格是否属于这个 pane 的边框；不开 gap 时共享缝也算。
fn line_touches_pane(x: u16, y: u16, outline: &PaneOutline, gaps: bool) -> bool {
    let rect = outline.rect;
    if rect.w == 0 || rect.h == 0 {
        return false;
    }
    let right = rect.x.saturating_add(rect.w).saturating_sub(1);
    let bottom = rect.y.saturating_add(rect.h).saturating_sub(1);
    let in_rows = y >= rect.y && y <= bottom;
    let in_cols = x >= rect.x && x <= right;
    let own_border =
        (in_rows && (x == rect.x || x == right)) || (in_cols && (y == rect.y || y == bottom));

    if gaps {
        return own_border;
    }

    let shared_right = rect.x.saturating_add(rect.w);
    let shared_bottom = rect.y.saturating_add(rect.h);
    own_border
        || (in_rows && x == shared_right)
        || (in_cols && y == shared_bottom)
        || (x == shared_right && y == shared_bottom)
}

fn draw_label(buffer: &mut Buffer, outline: &PaneOutline, label: &str, theme: &Palette) {
    if !outline.edges.top || outline.rect.w <= 4 {
        return;
    }
    let label = label.trim();
    if label.is_empty() {
        return;
    }
    let text = truncate_width(label, usize::from(outline.rect.w.saturating_sub(4)));
    if text.is_empty() {
        return;
    }
    let title = format!(" {text} ");
    let mut style = Style::default().fg(theme.pane_border(outline.focused));
    if outline.focused {
        style = style.add_modifier(Modifier::BOLD);
    }
    let x = outline.rect.x.saturating_add(1);
    let y = outline.rect.y;
    let max = usize::from(outline.rect.w.saturating_sub(2));
    buffer.set_stringn(x, y, title, max, style);
}

/// 按显示宽度截断；宽字符放不下时停在它之前。
fn truncate_width(text: &str, max: usize) -> String {
    let mut width = 0;
    let mut out = String::new();
    for character in text.chars() {
        let character_width = unicode_width::UnicodeWidthChar::width(character).unwrap_or(0);
        if width + character_width > max {
            break;
        }
        width += character_width;
        out.push(character);
    }
    out
}
