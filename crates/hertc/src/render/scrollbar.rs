//! 滚动条几何与绘制：滑块位置、轨道点击与拖动映射。

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Style};

use crate::render::vt::Scrollback;
use crate::workspace::model::Rect;

/// 滚动条几何所需的滚动状态。
///
/// `offset` 与 `max_offset` 都以顶部为 0；`viewport_rows` 是正文窗口一次可见的行数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metrics {
    /// 当前滚动位置，0 表示顶部。
    pub offset: usize,
    /// 最大滚动位置，0 表示内容不需要滚动。
    pub max_offset: usize,
    /// 正文窗口一次可见的行数。
    pub viewport_rows: u16,
}

/// 在一个 pane 的 gutter 里绘制滚动条；没有 gutter 或没有历史时不画。
///
/// 前置条件：`rect` 是 pane 的完整矩形（含 gutter 那一列）；`pane` 在该
/// 视图里存在。聚焦 pane 的滑块用更亮的色阶与更宽的字符。
pub fn draw_pane(
    buffer: &mut Buffer,
    view: &crate::runtime::View,
    theme: &crate::render::theme::Palette,
    pane: &str,
    rect: Rect,
    focused: bool,
) {
    if let Some(track) = view.gutter_rect(rect) {
        draw_track(buffer, view, theme, pane, track, focused);
    }
}

/// 在当前帧记录的 gutter 轨道中绘制该 pane 的滚动条。
pub fn draw_track(
    buffer: &mut Buffer,
    view: &crate::runtime::View,
    theme: &crate::render::theme::Palette,
    pane: &str,
    track: Rect,
    focused: bool,
) {
    let Some(scrollback) = view.scrollback(pane) else {
        return;
    };
    let metrics = metrics(scrollback);
    if metrics.max_offset == 0 {
        return;
    }
    let (track_color, thumb_color, thumb_symbol) = if focused {
        (theme.overlay0, theme.overlay1, "▐")
    } else {
        (theme.surface_dim, theme.overlay0, "▕")
    };
    draw(buffer, track, metrics, track_color, thumb_color, thumb_symbol);
}

/// 由"离底部"的滚动状态算出几何用的顶部偏移。
pub fn metrics(scrollback: Scrollback) -> Metrics {
    Metrics {
        offset: scrollback
            .max_offset_from_bottom
            .saturating_sub(scrollback.offset_from_bottom),
        max_offset: scrollback.max_offset_from_bottom,
        viewport_rows: scrollback.viewport_rows,
    }
}

/// 把几何给出的顶部偏移换回"离底部"的行数。
pub fn offset_from_bottom(scrollback: Scrollback, offset: usize) -> usize {
    scrollback.max_offset_from_bottom.saturating_sub(offset)
}

/// 把轨道与滑块写进 `track`：轨道铺满整列，滑块覆写自己的那几行。
///
/// 前置条件：`track` 是宽 1 的列；`metrics` 由 [`metrics`] 得出。
pub fn draw(
    buffer: &mut Buffer,
    track: Rect,
    metrics: Metrics,
    track_color: Color,
    thumb_color: Color,
    thumb_symbol: &str,
) {
    if metrics.max_offset == 0 || track.h == 0 {
        return;
    }
    for y in track.y..track.y.saturating_add(track.h) {
        buffer.set_stringn(track.x, y, "▕", 1, Style::default().fg(track_color));
    }
    let Some(thumb) = thumb(track, metrics) else {
        return;
    };
    for y in thumb.y..thumb.y.saturating_add(thumb.h) {
        buffer.set_stringn(
            thumb.x,
            y,
            thumb_symbol,
            1,
            Style::default().fg(thumb_color),
        );
    }
}

/// 按滚动状态算出滑块在轨道中的位置；无滚动或轨道高度为 0 时返回 `None`。
///
/// 前置条件：`track.h` 表示轨道可见高度，`track.x`/`track.y` 是轨道左上角。
/// 返回的矩形宽固定为 1，高度至少 1、至多等于 `track.h`；偏移以顶部为 0。
pub fn thumb(track: Rect, metrics: Metrics) -> Option<Rect> {
    if metrics.max_offset == 0 || track.h == 0 {
        return None;
    }

    let track_height = track.h as usize;
    let total = metrics.max_offset + metrics.viewport_rows as usize;
    let thumb_len = ((metrics.viewport_rows as usize * track_height) as f64 / total as f64)
        .round()
        .max(1.0)
        .min(track_height as f64) as usize;
    let max_thumb_top = track_height - thumb_len;
    let thumb_top = if max_thumb_top == 0 {
        0
    } else {
        ((metrics.offset as f64 * max_thumb_top as f64) / metrics.max_offset as f64)
            .round()
            .clamp(0.0, max_thumb_top as f64) as usize
    };

    Some(Rect {
        x: track.x,
        y: track.y + thumb_top as u16,
        w: 1,
        h: thumb_len as u16,
    })
}

/// 返回 `row` 落在滑块内时相对滑块顶部的行偏移；落在滑块外时返回 `None`。
///
/// 前置条件：`row` 是按屏幕行坐标给出的轨道内行。
/// 返回的偏移用于拖动时保持抓取点不跳动。
pub fn grab_offset(track: Rect, metrics: Metrics, row: u16) -> Option<u16> {
    let slider = thumb(track, metrics)?;
    (row >= slider.y && row < slider.y.saturating_add(slider.h)).then(|| row - slider.y)
}

/// 点击轨道时把命中的行映射为滚动偏移。
///
/// 前置条件：`row` 是按屏幕行坐标给出的任意行，超出轨道时先夹到轨道范围。
/// 点击位置会尽量让滑块中心对齐该行；结果夹到 `[0, max_offset]`，无滚动时返回 0。
pub fn offset_from_row(track: Rect, metrics: Metrics, row: u16) -> usize {
    let Some(slider) = thumb(track, metrics) else {
        return 0;
    };
    let clamped_row = row.clamp(track.y, track.y + track.h - 1);
    let row_offset = (clamped_row - track.y) as usize;
    let desired_top = row_offset.saturating_sub(slider.h as usize / 2);
    offset_from_desired_top(metrics, track.h as usize - slider.h as usize, desired_top)
}

/// 拖动滑块时把命中的行映射为滚动偏移。
///
/// 前置条件：`grab` 是按下时由 [`grab_offset`] 得到的抓取偏移，`row` 是当前拖动行。
/// 保持抓取点相对滑块顶部不变；结果夹到 `[0, max_offset]`，无滚动时返回 0。
pub fn offset_from_drag_row(track: Rect, metrics: Metrics, row: u16, grab: u16) -> usize {
    let Some(slider) = thumb(track, metrics) else {
        return 0;
    };
    let clamped_row = row.clamp(track.y, track.y + track.h - 1);
    let row_offset = (clamped_row - track.y) as usize;
    let desired_top = row_offset.saturating_sub(grab as usize);
    offset_from_desired_top(metrics, track.h as usize - slider.h as usize, desired_top)
}

/// 由滑块顶部在轨道内的目标行反算滚动偏移。
fn offset_from_desired_top(metrics: Metrics, max_thumb_top: usize, desired_top: usize) -> usize {
    if metrics.max_offset == 0 || max_thumb_top == 0 {
        return 0;
    }
    let offset =
        ((desired_top as f64 * metrics.max_offset as f64) / max_thumb_top as f64).round() as usize;
    offset.min(metrics.max_offset)
}
