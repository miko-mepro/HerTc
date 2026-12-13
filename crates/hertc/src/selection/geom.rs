//! 视口行号与屏幕绝对行号之间的换算。
//!
//! 视口第一行的绝对行 = `max_offset_from_bottom - offset_from_bottom`；
//! 选区与 copy mode 都用绝对行表达位置，滚动只改变视口起点。

use crate::render::vt::Scrollback;

/// 视口顶部对应的绝对屏幕行。
fn viewport_top(scroll: Scrollback) -> usize {
    scroll
        .max_offset_from_bottom
        .saturating_sub(scroll.offset_from_bottom)
}

/// 视口内的行号换算成屏幕绝对行。
pub fn absolute_row(viewport_row: u16, scroll: Scrollback) -> usize {
    viewport_top(scroll).saturating_add(usize::from(viewport_row))
}

/// 绝对行在视口内的行号；不在当前视口里时为 `None`。
pub fn viewport_row(row: usize, scroll: Scrollback) -> Option<u16> {
    let top = viewport_top(scroll);
    let offset = row.checked_sub(top)?;
    if offset >= usize::from(scroll.viewport_rows) {
        return None;
    }
    u16::try_from(offset).ok()
}
