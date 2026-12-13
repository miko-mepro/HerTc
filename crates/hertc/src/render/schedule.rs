//! 渲染调度：脏标记加 16ms 刷新上限。
//!
//! 脏标记分两种：终端输出只改单元格，命中图不变；本地变化（结构、浮层、
//! popup、status、侧栏内容）会让命中图过期，输入处理要等下一次提交。

use std::time::{Duration, Instant};

/// 刷新上限：每秒最多约 60 帧。
pub const FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// 渲染循环：终端字节可能远快于屏幕刷新，绘制按上限节流。
pub struct RenderLoop {
    interval: Duration,
    last: Option<Instant>,
    dirty: bool,
    /// 待提交的变化里有命中图相关的部分（结构、浮层、popup、status、侧栏）。
    local: bool,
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
            local: true,
            drawn: 0,
        }
    }

    /// 标记有本地变化待绘制：命中图可能随之过期。
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
        self.local = true;
    }

    /// 标记只有终端输出待绘制：画面要重画，但命中图不变。
    ///
    /// 输出驱动的帧不该让鼠标输入等布局；与 `mark_dirty` 分开，连续输出
    /// 时滚轮才能直接按当前命中处理。
    pub fn mark_output(&mut self) {
        self.dirty = true;
    }

    /// 是否存在会让命中图过期的待提交变化。
    pub fn local_is_dirty(&self) -> bool {
        self.dirty && self.local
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
        self.local = false;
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
