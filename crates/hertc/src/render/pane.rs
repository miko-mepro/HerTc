//! 把一个 pane 的 VT 帧绘制到 ratatui 缓冲区。

use std::num::NonZeroU16;

use hc_vt::{Cell, CellColor, Colors, CursorShape, Frame, Rgb, Underline, Wide};
use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::render::theme::{Palette, contrast_fg, derive_selection_bg};
use crate::selection::{Point, Selection};

/// 保留 VT 单元格原样式，为当前链接的可见行添加下划线。
pub fn underline_link(buffer: &mut Buffer, region: crate::workspace::model::Rect) {
    for col in region.x..region.x.saturating_add(region.w) {
        if let Some(cell) = buffer.cell_mut((col, region.y)) {
            cell.set_style(cell.style().add_modifier(Modifier::UNDERLINED));
        }
    }
}

/// 绘制一个 pane 时叠加的运行时状态。
#[derive(Clone, Copy)]
pub struct Overlay<'a> {
    /// 选区；不在这个 pane 上时由调用方给 `None`。
    pub selection: Option<&'a Selection>,
    /// copy 光标，屏幕绝对行加列。
    pub cursor: Option<Point>,
    /// 取 `selection_bg` 与对比前景用。
    pub theme: &'a Palette,
}

/// 把一帧写进 `area`；超出区域的单元格裁剪。
///
/// `overlay` 里的坐标与 `frame.rows` 的 `y` 使用同一个绝对屏幕行坐标系；
/// 调用方在传入前把帧的视口行换算成绝对行。
///
/// `initial` 是该 pane 继承的默认色与调色板。普通单元格按原始颜色种类绘制，
/// 与基准不同的默认色和调色板条目使用当前 RGB。
pub fn draw(
    buffer: &mut Buffer,
    area: Rect,
    frame: &Frame,
    initial: Option<&Colors>,
    overlay: Option<Overlay<'_>>,
) {
    let origin = frame.rows.iter().map(|row| row.y).min().unwrap_or(0);
    for row in &frame.rows {
        if row.y < origin {
            continue;
        }
        let Ok(relative) = u16::try_from(row.y.saturating_sub(origin)) else {
            continue;
        };
        let y = area.y + relative;
        if y >= area.y + area.height {
            continue;
        }
        let absolute_row = usize::try_from(row.y).unwrap_or(0);
        for (index, cell) in row.cells.iter().enumerate() {
            let Ok(start_col) = u16::try_from(index) else {
                break;
            };
            let x = area.x + start_col;
            if x >= area.x + area.width {
                break;
            }
            if cell.wide == Wide::SpacerTail {
                // 宽字符占用两列时 ratatui 会跳过尾格。用 diff_option 区分尾格和
                // 普通空格，退格后即使尾格仍为空也要重画，清掉宿主延伸过来的光标底色。
                if let Some(tail) = buffer.cell_mut((x, y)) {
                    tail.set_diff_option(CellDiffOption::AlwaysUpdate);
                }
                continue;
            }
            let Some(target) = buffer.cell_mut((x, y)) else {
                continue;
            };
            target.set_symbol(if cell.text.is_empty() {
                " "
            } else {
                &cell.text
            });
            // VT 已确定列宽。显式标记双宽，避免 ratatui 对含 VS16 的字形
            // 另发尾格空格；连续写到右下角时，多出的一列会让宿主滚屏。
            if cell.wide == Wide::Wide {
                target.set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::new(2).unwrap()));
            }
            let mut style = style_of(cell, frame, initial);
            let mut selected = false;
            if let Some(overlay) = overlay {
                let end_col = if cell.wide == Wide::Wide {
                    start_col.saturating_add(1)
                } else {
                    start_col
                };
                if selection_contains(overlay.selection, absolute_row, start_col, end_col) {
                    style = selection_style(overlay.theme);
                    selected = true;
                }
            }
            target.set_style(style);
            if selected
                && cell.wide == Wide::Wide
                && let Some(tail) = buffer.cell_mut((x.saturating_add(1), y))
            {
                tail.set_style(style);
            }
        }
    }

    let Some(overlay) = overlay else {
        return;
    };
    let Some(cursor) = overlay.cursor else {
        return;
    };
    let Some(relative) = usize::try_from(origin)
        .ok()
        .and_then(|origin| cursor.row.checked_sub(origin))
        .and_then(|relative| u16::try_from(relative).ok())
    else {
        return;
    };
    let y = area.y + relative;
    let x = area.x + cursor.col;
    if y >= area.y + area.height || x >= area.x + area.width {
        return;
    }
    if let Some(target) = buffer.cell_mut((x, y)) {
        target.set_style(cursor_style(overlay.theme));
    }
}

/// 选区是否覆盖 `[start_col, end_col]` 里的任一列。
fn selection_contains(
    selection: Option<&Selection>,
    row: usize,
    start_col: u16,
    end_col: u16,
) -> bool {
    let Some(selection) = selection else {
        return false;
    };
    (start_col..=end_col).any(|col| selection.contains(Point::new(row, col)))
}

/// 选区统一底色：`selection_bg` 为 `Reset` 时用派生的对比底色，
/// 前景取与底色对比更大的一侧。
fn selection_style(theme: &Palette) -> Style {
    let background = derive_selection_bg(theme);
    Style::default()
        .fg(contrast_fg(background, theme.text))
        .bg(background)
}

/// copy 光标：单格块，`accent` 底色加填充前景。
fn cursor_style(theme: &Palette) -> Style {
    Style::default()
        .fg(theme.accent_foreground())
        .bg(theme.accent)
        .add_modifier(Modifier::BOLD)
}

/// pane 光标在宿主网格中的位置和样式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostCursor {
    /// 内容区原点换算后的屏幕绝对坐标。
    pub position: (u16, u16),
    /// 程序是否显示光标；隐藏时坐标依然有效。
    pub visible: bool,
    pub shape: CursorShape,
    pub blinking: bool,
}

pub(crate) fn host_cursor(area: Rect, frame: &Frame) -> Option<HostCursor> {
    Some(HostCursor {
        position: cursor(area, frame)?,
        visible: frame.cursor.visible,
        shape: if frame.cursor.shape_overridden {
            frame.cursor.shape
        } else {
            CursorShape::Default
        },
        blinking: frame.cursor.blinking,
    })
}

/// 光标在屏幕上的绝对位置；已在视口外时为 `None`。
///
/// 位置与可见性分开：`frame.cursor.visible` 为 `false` 时坐标仍然有效，
/// 宿主光标要停在那里（隐藏），IME 的候选框才不会跟到最后一个绘制的单元格。
pub fn cursor(area: Rect, frame: &Frame) -> Option<(u16, u16)> {
    let (x, y) = frame.cursor.position?;
    if x >= area.width || y >= area.height {
        return None;
    }
    Some((area.x + x, area.y + y))
}

/// 一个单元格的样式。
///
/// 前景与底色按原始种类取：默认色在不透明时留空（`ratatui` 的 `Reset`，由
/// 外层终端自己呈现），调色板索引下放给外层终端，被程序改过的默认色、被
/// `OSC 4` 改写过的索引与 RGB 色画具体颜色。反显先交换再交给终端，不可见
/// 单元格再把前景取成底色。
fn style_of(cell: &Cell, frame: &Frame, initial: Option<&Colors>) -> Style {
    let default_fg = default_side(frame.colors.foreground, initial.map(|colors| colors.foreground));
    let default_bg = default_side(frame.colors.background, initial.map(|colors| colors.background));
    let mut foreground = cell_color(cell.fg, frame, initial).or(default_fg);
    let mut background = cell_color(cell.bg, frame, initial).or(default_bg);
    if cell.invisible {
        foreground = background;
    }
    if cell.inverse {
        // 透明的一侧先填成当前默认色的具体 RGB，交换后不会出现两侧同色的
        // `Reset`，文字仍可辨。
        background = background.or_else(|| Some(to_color(frame.colors.background)));
        foreground = foreground.or_else(|| Some(to_color(frame.colors.foreground)));
        std::mem::swap(&mut foreground, &mut background);
    }
    let mut style = Style::default();
    if let Some(foreground) = foreground {
        style = style.fg(foreground);
    }
    if let Some(background) = background {
        style = style.bg(background);
    }
    if cell.bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    if cell.faint {
        style = style.add_modifier(Modifier::DIM);
    }
    if cell.italic {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if cell.invisible {
        style = style.add_modifier(Modifier::HIDDEN);
    }
    if cell.strikethrough {
        style = style.add_modifier(Modifier::CROSSED_OUT);
    }
    if cell.blink {
        style = style.add_modifier(Modifier::SLOW_BLINK);
    }
    if cell.underline != Underline::None {
        style = style.add_modifier(Modifier::UNDERLINED);
    }
    style
}

/// 默认色一侧：与初始默认色相同时留空，让外层终端自己的颜色透出；
/// 程序改过时画当前默认色的具体 RGB。
fn default_side(effective: Rgb, initial: Option<Rgb>) -> Option<Color> {
    initial.filter(|initial| *initial != effective).map(|_| to_color(effective))
}

/// 单元格原本写的颜色：默认色留空，调色板索引下放，被 `OSC 4` 改写过的
/// 索引与 RGB 色画具体颜色。
fn cell_color(color: CellColor, frame: &Frame, initial: Option<&Colors>) -> Option<Color> {
    match color {
        CellColor::Default => None,
        CellColor::Palette(index) => {
            let live = frame.colors.palette[usize::from(index)];
            match initial {
                Some(initial) if live != initial.palette[usize::from(index)] => Some(to_color(live)),
                _ => Some(Color::Indexed(index)),
            }
        }
        CellColor::Rgb(rgb) => Some(to_color(rgb)),
    }
}

fn to_color(rgb: Rgb) -> Color {
    Color::Rgb(rgb.r, rgb.g, rgb.b)
}
