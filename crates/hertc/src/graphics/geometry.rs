//! 屏幕矩形换算、内容区裁剪、遮挡减法与源矩形比例裁剪。
//!
//! 坐标单位是屏幕绝对单元格；`pane.rect` 以文本原点为左上（gutter 已排除）。
//! placement 的视口坐标加上 pane 原点与滚动偏移得到屏幕矩形，再依次与
//! pane 内容区、遮挡矩形求交，输出若干互不重叠的可见片段。

use hc_vt::kitty::{Placement, SourceRect};

use crate::workspace::model::Rect;

/// 屏幕单元格矩形。用 `i64` 承载可能为负的视口列/行，裁剪后再落回屏幕。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CellRect {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
}

impl CellRect {
    pub fn right(&self) -> i64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i64 {
        self.y + self.h
    }

    fn intersects(&self, other: &Self) -> bool {
        self.w > 0
            && self.h > 0
            && other.w > 0
            && other.h > 0
            && self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
}

/// 把 `Rect` 转成单元格矩形。
pub(crate) fn cell_rect(rect: Rect) -> CellRect {
    CellRect {
        x: i64::from(rect.x),
        y: i64::from(rect.y),
        w: i64::from(rect.w),
        h: i64::from(rect.h),
    }
}

/// placement 的完整屏幕矩形；虚拟放置与完全离开视口的 placement 返回 `None`。
pub(crate) fn full_rect(
    pane: Rect,
    scroll_offset: usize,
    placement: &Placement,
) -> Option<CellRect> {
    if placement.is_virtual || placement.columns == 0 || placement.rows == 0 {
        return None;
    }
    let (viewport_col, viewport_row) = placement.viewport_pos?;
    let scroll = i64::try_from(scroll_offset).unwrap_or(i64::MAX / 4);
    Some(CellRect {
        x: i64::from(pane.x) + i64::from(viewport_col),
        y: i64::from(pane.y) + i64::from(viewport_row) + scroll,
        w: i64::from(placement.columns),
        h: i64::from(placement.rows),
    })
}

/// 与 pane 内容区求交；完全不可见时返回 `None`。
pub(crate) fn clip_to(rect: CellRect, area: Rect) -> Option<CellRect> {
    let area = cell_rect(area);
    let x0 = rect.x.max(area.x);
    let y0 = rect.y.max(area.y);
    let x1 = rect.right().min(area.right());
    let y1 = rect.bottom().min(area.bottom());
    (x1 > x0 && y1 > y0).then_some(CellRect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    })
}

/// 从一个矩形里减去遮挡矩形，返回覆盖剩余区域的互不重叠片段。
///
/// 完全不相交时原样返回；完全被遮挡时返回空表。
pub(crate) fn subtract(rect: CellRect, occluder: CellRect) -> Vec<CellRect> {
    if !rect.intersects(&occluder) {
        return vec![rect];
    }
    let mut parts = Vec::with_capacity(4);
    let top_h = occluder.y - rect.y;
    if top_h > 0 {
        parts.push(CellRect {
            x: rect.x,
            y: rect.y,
            w: rect.w,
            h: top_h,
        });
    }
    let bottom_y = occluder.bottom();
    let bottom_h = rect.bottom() - bottom_y;
    if bottom_h > 0 {
        parts.push(CellRect {
            x: rect.x,
            y: bottom_y,
            w: rect.w,
            h: bottom_h,
        });
    }
    let middle_y = rect.y.max(occluder.y);
    let middle_bottom = rect.bottom().min(occluder.bottom());
    if middle_bottom > middle_y {
        let left_w = occluder.x - rect.x;
        if left_w > 0 {
            parts.push(CellRect {
                x: rect.x,
                y: middle_y,
                w: left_w,
                h: middle_bottom - middle_y,
            });
        }
        let right_x = occluder.right();
        let right_w = rect.right() - right_x;
        if right_w > 0 {
            parts.push(CellRect {
                x: right_x,
                y: middle_y,
                w: right_w,
                h: middle_bottom - middle_y,
            });
        }
    }
    parts
}

/// 按片段在完整 placement 中的位置，比例裁剪源矩形。
///
/// 片段一旦离开完整矩形的左边或上边，就从源矩形对应方向跳过相同比例；
/// 源宽高夹到至少 1 像素，并保持落在源矩形边界内。
pub(crate) fn fragment_source(
    full: CellRect,
    fragment: CellRect,
    source: SourceRect,
) -> SourceRect {
    if source.width == 0 || source.height == 0 {
        return source;
    }
    let (x, width) = scale_axis(
        fragment.x - full.x,
        fragment.w,
        full.w,
        source.x,
        source.width,
    );
    let (y, height) = scale_axis(
        fragment.y - full.y,
        fragment.h,
        full.h,
        source.y,
        source.height,
    );
    SourceRect {
        x,
        y,
        width,
        height,
    }
}

fn scale_axis(
    offset: i64,
    visible: i64,
    total: i64,
    source_start: u32,
    source_len: u32,
) -> (u32, u32) {
    let start = i64::from(source_start);
    let len = i64::from(source_len);
    let total = total.max(1);
    let first = start + offset.saturating_mul(len) / total;
    let end = start + (offset + visible).saturating_mul(len) / total;
    let mut value = first.max(start).min(start + len - 1);
    let mut size = (end - first).max(1);
    let available = start + len - value;
    if size > available {
        size = available.max(1);
    }
    if value > start + len - 1 {
        value = start + len - 1;
    }
    (value as u32, size as u32)
}

/// 像素偏移只在未裁左侧/顶部时保留原值。
pub(crate) fn fragment_pixel_offset(
    full: CellRect,
    fragment: CellRect,
    x_offset: u32,
    y_offset: u32,
) -> (u32, u32) {
    let x = if fragment.x == full.x { x_offset } else { 0 };
    let y = if fragment.y == full.y { y_offset } else { 0 };
    (x, y)
}

/// 片段起点落回 `u16` 屏幕坐标。
pub(crate) fn screen_origin(fragment: CellRect) -> (u16, u16) {
    let clamp = |value: i64| value.clamp(0, i64::from(u16::MAX)) as u16;
    (clamp(fragment.x), clamp(fragment.y))
}

/// 片段尺寸落回 `u32`。
pub(crate) fn screen_size(fragment: CellRect) -> (u32, u32) {
    (
        fragment.w.max(1).min(i64::from(u32::MAX)) as u32,
        fragment.h.max(1).min(i64::from(u32::MAX)) as u32,
    )
}
