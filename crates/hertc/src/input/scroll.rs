//! 滚轮与整页键的分流：由终端自己的模式决定滚本地视图还是把字节发过去。
//!
//! 判据与顺序照上游 `wheel_routing` 与 `plain_page_keys_use_host_scrollback`：
//! 程序上报鼠标时滚轮属于它；alternate screen 上的滚轮转成方向键；其余
//! 情况滚本地视图。

/// 滚轮的去向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelRoute {
    /// 程序上报鼠标：把滚轮编码后发给它。
    MouseReport,
    /// alternate screen 上的滚轮转成上/下方向键。
    AlternateScroll,
    /// 滚动本地的 scrollback 视图。
    HostScroll,
}

/// 一次滚轮的三个输入：是否上报鼠标、是否在 alternate screen、是否启用
/// `MOUSE_ALTERNATE_SCROLL`。
pub fn wheel_route(mouse_tracking: bool, alt_screen: bool, alternate_scroll: bool) -> WheelRoute {
    if mouse_tracking {
        WheelRoute::MouseReport
    } else if alt_screen && alternate_scroll {
        WheelRoute::AlternateScroll
    } else {
        WheelRoute::HostScroll
    }
}

/// `pageup`/`pagedown` 是否用于滚动本地视图。
///
/// 前置条件：`app_cursor` 是应用光标键模式，`bracketed_paste` 是括号粘贴
/// 模式——后者用来把 shell 行编辑器（开启括号粘贴）与 `less -X` 这类
/// 全屏程序区分开。
pub fn plain_page_keys_scroll(
    mouse_tracking: bool,
    alt_screen: bool,
    app_cursor: bool,
    bracketed_paste: bool,
) -> bool {
    !alt_screen && !mouse_tracking && (!app_cursor || bracketed_paste)
}
