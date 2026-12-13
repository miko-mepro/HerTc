//! 渲染调度：脏标记加 16ms 刷新上限。

use std::time::{Duration, Instant};

/// 刷新上限：每秒最多约 60 帧。
pub const FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// 渲染循环：终端字节可能远快于屏幕刷新，绘制按上限节流。
pub struct RenderLoop {
    interval: Duration,
    last: Option<Instant>,
    dirty: bool,
    drawn: u64,
}

impl Default for RenderLoop {
    fn default() -> Self {
        Self::new(FRAME_INTERVAL)
    }
}

impl RenderLoop {
    /// 指定最小帧间隔。
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            last: None,
            dirty: true,
            drawn: 0,
        }
    }

    /// 标记有新的终端输出或结构变化待绘制。
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// 下一次允许提交待绘制帧的时刻；首帧可以立即提交。
    pub fn next_frame_at(&self) -> Option<Instant> {
        self.last
            .filter(|_| self.dirty)
            .and_then(|last| last.checked_add(self.interval))
    }

    /// 在 `now` 时刻是否该绘制；返回 true 时清除脏标记并记一帧。
    pub fn tick(&mut self, now: Instant) -> bool {
        if !self.dirty {
            return false;
        }
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < self.interval)
        {
            return false;
        }
        self.last = Some(now);
        self.dirty = false;
        self.drawn += 1;
        true
    }

    /// 已绘制帧数。
    pub fn drawn(&self) -> u64 {
        self.drawn
    }

    /// 是否还有未绘制的变化。
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }
}
