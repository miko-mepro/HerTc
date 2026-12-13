//! toast 卡片：通知卡片与复制反馈卡片的几何与绘制。
//!
//! 卡片只产出矩形与文本，绘制到屏幕的调度由 `main` 在 chrome 之后安排，
//! 因此可在无终端的情况下验证。

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthStr;

use crate::config::{ClipboardPosition, HerdrPosition};
use crate::render::theme::Palette;
use crate::workspace::model::Rect;

/// 空矩形，表示没有卡片。
const EMPTY: Rect = Rect {
    x: 0,
    y: 0,
    w: 0,
    h: 0,
};

/// 绘制通知卡片，返回卡片占用的矩形。
///
/// 前置条件：`area` 是内容区且落在 `buffer` 内；`dot` 是标题行状态点的颜色。
pub fn draw_card(
    area: Rect,
    buffer: &mut Buffer,
    title: &str,
    body: Option<&str>,
    dot: Color,
    position: HerdrPosition,
    theme: &Palette,
) -> Rect {
    if area.w == 0 || area.h == 0 {
        return EMPTY;
    }
    let body = body.filter(|text| !text.is_empty());
    let text_width = UnicodeWidthStr::width(title)
        .max(body.map(UnicodeWidthStr::width).unwrap_or(0));
    let width = u16::try_from(text_width.saturating_add(6))
        .unwrap_or(u16::MAX)
        .min(area.w);
    let height = if body.is_some() { 4 } else { 3 }.min(area.h);
    let rect = place(area, width, height, position);

    fill(buffer, rect, theme.surface_dim);
    frame(buffer, rect, theme.overlay0);

    if rect.w > 2 && rect.h > 2 {
        let end = rect.x + rect.w - 1;
        let row = rect.y + 1;
        let mut x = rect.x + 1;
        if x < end {
            buffer.set_stringn(x, row, "●", 1, Style::default().fg(dot));
            x += 1;
        }
        if x < end {
            buffer.set_stringn(x, row, " ", 1, Style::default());
            x += 1;
        }
        if x < end {
            buffer.set_stringn(
                x,
                row,
                title,
                (end - x) as usize,
                Style::default()
                    .fg(theme.text)
                    .add_modifier(Modifier::BOLD),
            );
        }
        if let Some(body) = body
            && rect.h >= 4
        {
            let body_x = rect.x + 3;
            let body_width = end.saturating_sub(body_x);
            if body_width > 0 {
                buffer.set_stringn(
                    body_x,
                    rect.y + 2,
                    body,
                    body_width as usize,
                    Style::default().fg(theme.overlay0),
                );
            }
        }
    }

    rect
}

/// 绘制复制反馈卡片，返回卡片占用的矩形。
///
/// 前置条件：`area` 是内容区且落在 `buffer` 内；`avoid` 是与通知卡片重叠时要
/// 沿纵向让开的矩形，没有通知卡片时传空矩形。
pub fn draw_feedback(
    area: Rect,
    buffer: &mut Buffer,
    message: &str,
    position: ClipboardPosition,
    theme: &Palette,
    avoid: Rect,
) -> Rect {
    if area.w == 0 || area.h == 0 {
        return EMPTY;
    }
    let width = u16::try_from(UnicodeWidthStr::width(message).saturating_add(4))
        .unwrap_or(u16::MAX)
        .min(area.w);
    let height = 3.min(area.h);
    let base = feedback_rect(area, width, height, position);
    let rect = avoid_rect(area, base, avoid, position);

    fill(buffer, rect, theme.surface_dim);
    frame(buffer, rect, theme.green);

    if rect.w > 2 && rect.h > 2 {
        let end = rect.x + rect.w - 1;
        let row = rect.y + 1;
        let mut x = rect.x + 1;
        if x < end {
            buffer.set_stringn(x, row, "●", 1, Style::default().fg(theme.green));
            x += 1;
        }
        if x < end {
            buffer.set_stringn(x, row, " ", 1, Style::default());
            x += 1;
        }
        if x < end {
            buffer.set_stringn(
                x,
                row,
                message,
                (end - x) as usize,
                Style::default()
                    .fg(theme.text)
                    .add_modifier(Modifier::BOLD),
            );
        }
    }

    rect
}

/// 通知卡片按角贴边后的矩形。
fn place(area: Rect, width: u16, height: u16, position: HerdrPosition) -> Rect {
    let x = match position {
        HerdrPosition::TopLeft | HerdrPosition::BottomLeft => area.x,
        HerdrPosition::TopRight | HerdrPosition::BottomRight => {
            area.x + area.w.saturating_sub(width)
        }
    };
    let y = match position {
        HerdrPosition::TopLeft | HerdrPosition::TopRight => area.y,
        HerdrPosition::BottomLeft | HerdrPosition::BottomRight => {
            area.y + area.h.saturating_sub(height)
        }
    };
    Rect {
        x,
        y,
        w: width,
        h: height,
    }
}

/// 复制反馈卡片按边贴边后的矩形，中心位置水平居中。
fn feedback_rect(area: Rect, width: u16, height: u16, position: ClipboardPosition) -> Rect {
    let x = match position {
        ClipboardPosition::TopLeft | ClipboardPosition::BottomLeft => area.x,
        ClipboardPosition::TopCenter | ClipboardPosition::BottomCenter => {
            area.x + area.w.saturating_sub(width) / 2
        }
        ClipboardPosition::TopRight | ClipboardPosition::BottomRight => {
            area.x + area.w.saturating_sub(width)
        }
    };
    let y = match position {
        ClipboardPosition::TopLeft
        | ClipboardPosition::TopCenter
        | ClipboardPosition::TopRight => area.y,
        ClipboardPosition::BottomLeft
        | ClipboardPosition::BottomCenter
        | ClipboardPosition::BottomRight => area.y + area.h.saturating_sub(height),
    };
    Rect {
        x,
        y,
        w: width,
        h: height,
    }
}

/// 与 `avoid` 重叠时沿纵向让开：靠底的位置向上，靠顶的位置向下。
///
/// 让开后的矩形始终夹在 `area` 内。
fn avoid_rect(area: Rect, rect: Rect, avoid: Rect, position: ClipboardPosition) -> Rect {
    if !overlaps(rect, avoid) {
        return rect;
    }
    let y = match position {
        ClipboardPosition::TopLeft
        | ClipboardPosition::TopCenter
        | ClipboardPosition::TopRight => rect.y.saturating_add(avoid.h),
        ClipboardPosition::BottomLeft
        | ClipboardPosition::BottomCenter
        | ClipboardPosition::BottomRight => rect.y.saturating_sub(avoid.h),
    };
    let max_y = area.y + area.h.saturating_sub(rect.h);
    Rect {
        y: y.clamp(area.y, max_y),
        ..rect
    }
}

/// 两个矩形是否相交；任一为空时不交。
fn overlaps(a: Rect, b: Rect) -> bool {
    a.w > 0
        && a.h > 0
        && b.w > 0
        && b.h > 0
        && a.x < b.x.saturating_add(b.w)
        && b.x < a.x.saturating_add(a.w)
        && a.y < b.y.saturating_add(b.h)
        && b.y < a.y.saturating_add(a.h)
}

/// 先清底：卡片覆盖的每一格都改写成空格并铺卡片底色。
fn fill(buffer: &mut Buffer, rect: Rect, background: Color) {
    for y in rect.y..rect.y.saturating_add(rect.h) {
        for x in rect.x..rect.x.saturating_add(rect.w) {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.reset();
                cell.set_symbol(" ");
                cell.set_style(Style::default().bg(background));
            }
        }
    }
}

/// 在已清底的矩形上画一层单线边框。
fn frame(buffer: &mut Buffer, rect: Rect, color: Color) {
    if rect.w < 2 || rect.h < 2 {
        return;
    }
    let style = Style::default().fg(color);
    let right = rect.x + rect.w - 1;
    let bottom = rect.y + rect.h - 1;
    buffer.set_stringn(rect.x, rect.y, "┌", 1, style);
    buffer.set_stringn(right, rect.y, "┐", 1, style);
    buffer.set_stringn(rect.x, bottom, "└", 1, style);
    buffer.set_stringn(right, bottom, "┘", 1, style);
    for x in rect.x + 1..right {
        buffer.set_stringn(x, rect.y, "─", 1, style);
        buffer.set_stringn(x, bottom, "─", 1, style);
    }
    for y in rect.y + 1..bottom {
        buffer.set_stringn(rect.x, y, "│", 1, style);
        buffer.set_stringn(right, y, "│", 1, style);
    }
}
