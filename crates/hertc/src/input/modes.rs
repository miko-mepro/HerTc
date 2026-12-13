//! 模式栈：普通、终端锁定、浮层与调整。

/// 输入模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 按键查键位表。
    Normal,
    /// 按键直接作为字节发给聚焦终端。
    Locked,
    /// 按键只作用于浮层。
    Overlay,
    /// 按键调整聚焦 pane 的分割线比例。
    Resize,
    /// 按键在 space 之间预览并确认切换。
    Navigate,
    /// 按键只作用于聚焦 pane 的 copy 状态。
    Copy,
}

/// 模式栈；栈底永远是 `Normal`。
pub struct ModeStack {
    modes: Vec<Mode>,
}

impl Default for ModeStack {
    fn default() -> Self {
        Self::new()
    }
}

impl ModeStack {
    /// 只有普通模式的栈。
    pub fn new() -> Self {
        Self {
            modes: vec![Mode::Normal],
        }
    }

    /// 压入一个模式。
    pub fn push(&mut self, mode: Mode) {
        self.modes.push(mode);
    }

    /// 弹出栈顶；`Normal` 不可弹出。
    pub fn pop(&mut self) -> Option<Mode> {
        if self.modes.len() > 1 {
            self.modes.pop()
        } else {
            None
        }
    }

    /// 栈顶模式。
    pub fn top(&self) -> Mode {
        self.modes.last().copied().unwrap_or(Mode::Normal)
    }

    /// 切换锁定模式。
    pub fn toggle_locked(&mut self) {
        match self.top() {
            Mode::Locked => {
                self.pop();
            }
            Mode::Normal => self.push(Mode::Locked),
            Mode::Overlay | Mode::Resize | Mode::Copy | Mode::Navigate => {}
        }
    }

    /// 是否处于终端锁定模式。
    pub fn is_locked(&self) -> bool {
        self.top() == Mode::Locked
    }
}
