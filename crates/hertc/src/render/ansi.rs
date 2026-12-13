//! 帧字节的唯一出口：一帧的单元格 diff 与最终光标状态按顺序一次提交。
//!
//! 源自上游 hc-tui 的 ANSI backend（`herdrsource/hc-tui/crates/hc-tui/src/ansi.rs`）。
//! 每个实际变化帧的字节顺序是：`CSI ?2026h`（同步块开始）→ `CSI ?25l`（隐藏
//! 光标）→ OSC 8 复位 → 必要清屏与单元格 diff → `CUP` 到最终坐标 → 必要时
//! `DECSCUSR` → 最终显示或隐藏 → `CSI ?2026l`（同步块结束）→ 按平台策略在块
//! 后只重复最终 `CUP` 与可见性（IME 锚点）。
//!
//! 光标定位写在单元格 diff 之后、同步块之内，且显示在定位之后：IME 与慢终端
//! 不会看到 `MoveTo` 的中间位置，也不会把最后一个绘制的单元格（可能是上方
//! 动效）当成输入点。隐藏的光标同样有有效坐标，照旧停在那里。
//!
//! 没有 diff、没有清屏且光标状态未变时一字节也不写。

use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;

use hc_vt::CursorShape;
use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Rect, Size};

use crate::render::pane;

/// 一帧最终的宿主光标：坐标一直有效，可见性单独表达。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostCursorState {
    pub x: u16,
    pub y: u16,
    /// 是否显示宿主光标。
    pub visible: bool,
    /// `DECSCUSR` 参数（0–6）；0 沿用宿主自己的形状。
    pub shape: u8,
}

/// 内部程序光标形状对应的 `DECSCUSR` 参数；编号与上游
/// `cursor_shape_param` 一致。
pub(crate) fn cursor_shape_param(shape: CursorShape, blinking: bool) -> u8 {
    match (shape, blinking) {
        (CursorShape::Default, _) => 0,
        (CursorShape::Block | CursorShape::BlockHollow, true) => 1,
        (CursorShape::Block | CursorShape::BlockHollow, false) => 2,
        (CursorShape::Underline, true) => 3,
        (CursorShape::Underline, false) => 4,
        (CursorShape::Bar, true) => 5,
        (CursorShape::Bar, false) => 6,
    }
}

/// 没有有效坐标时的回退记忆。
#[derive(Default)]
pub struct HostCursorMemory {
    last_visible: Option<(u16, u16)>,
}

impl HostCursorMemory {
    /// 把本帧的光标愿望解成最终状态。
    ///
    /// `wish` 为 `None` 表示本帧没有能表达输入点的光标（浮层、copy mode、
    /// 视图滚出视口、pane 还没画出帧）：沿用最近一次可见位置并隐藏；一次
    /// 也没有过时停在屏幕右下角并隐藏，形状回到宿主自己的默认值——上游
    /// `last_visible_cursor` 与 `default_hidden_cursor_position` 的同一策略。
    /// 坐标一律限界到屏幕内，resize 后不会越界。
    pub fn resolve(&mut self, wish: Option<pane::HostCursor>, area: Rect) -> HostCursorState {
        let clamp = |(x, y): (u16, u16)| {
            (
                x.min(area.width.saturating_sub(1)),
                y.min(area.height.saturating_sub(1)),
            )
        };
        if let Some(wish) = wish {
            let (x, y) = clamp(wish.position);
            if wish.visible {
                self.last_visible = Some((x, y));
            }
            return HostCursorState {
                x,
                y,
                visible: wish.visible,
                shape: cursor_shape_param(wish.shape, wish.blinking),
            };
        }
        let (x, y) = self
            .last_visible
            .map(clamp)
            .unwrap_or_else(|| (area.width.saturating_sub(1), area.height.saturating_sub(1)));
        HostCursorState {
            x,
            y,
            visible: false,
            shape: 0,
        }
    }
}

/// 单元格 diff 的暂存区。
///
/// `CrosstermBackend` 的 `execute!` 会在中途 `flush`，这里把 `flush` 吞掉，
/// 让中间状态只在 `AnsiBackend::flush` 的同步块里出现。
#[derive(Clone)]
struct FrameSink(Rc<RefCell<Vec<u8>>>);

impl Write for FrameSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 把一帧的字节按同步块顺序一次写出。
///
/// 单元格 diff 仍交给 ratatui 的 crossterm 后端生成，样式（含 RGB、调色板
/// 索引、属性位）与宽字符沿用现成实现；这里只决定这些字节何时、按什么顺序
/// 到达宿主。光标由 `set_frame_cursor` 交给 `flush`，避免 ratatui 先
/// `Show` 再 `MoveTo`。
pub struct AnsiBackend<W: Write> {
    /// 帧字节的最终出口（生产环境是 stdout）。
    out: W,
    /// 生成单元格 diff 的 ratatui 后端；它写进 `frame`。
    cells: CrosstermBackend<FrameSink>,
    /// 本帧的字节：同步块开始、清屏与单元格 diff。
    frame: Rc<RefCell<Vec<u8>>>,
    /// 本帧写进 `frame` 的单元格数。
    drawn: usize,
    /// 下一次绘制欠一次清屏（`clear`/resize 触发），清屏落在同步块内。
    pending_clear: bool,
    /// 本帧带清屏：diff 为空也要提交。
    frame_clear: bool,
    /// 本帧希望的最终光标。
    cursor: Option<HostCursorState>,
    /// 上次提交的光标状态，用来去重形状与整帧跳过。
    emitted_cursor: Option<HostCursorState>,
}

impl<W: Write> AnsiBackend<W> {
    pub fn new(out: W) -> Self {
        let frame = Rc::new(RefCell::new(Vec::new()));
        Self {
            out,
            cells: CrosstermBackend::new(FrameSink(Rc::clone(&frame))),
            frame,
            drawn: 0,
            pending_clear: true,
            frame_clear: false,
            cursor: None,
            emitted_cursor: None,
        }
    }

    /// 本帧希望的最终光标；`flush` 在单元格 diff 之后提交。
    pub fn set_frame_cursor(&mut self, cursor: HostCursorState) {
        self.cursor = Some(cursor);
    }

    /// 帧之后还有别的输出（例如 kitty 放置前的 `CUP`）时，把宿主的 IME
    /// 锚点重新拉回最终光标。
    pub fn reassert_frame_cursor(&mut self) -> io::Result<()> {
        let Some(cursor) = self.emitted_cursor else {
            return Ok(());
        };
        let mut bytes = Vec::with_capacity(32);
        write_cursor_position(&mut bytes, cursor);
        write_cursor_visibility(&mut bytes, cursor);
        self.out.write_all(&bytes)?;
        self.out.flush()
    }
}

impl<W: Write> Backend for AnsiBackend<W> {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.frame.borrow_mut().clear();
        self.frame_clear = std::mem::take(&mut self.pending_clear);
        {
            let mut frame = self.frame.borrow_mut();
            // 同步块开始、隐藏光标、OSC 8 复位：与上游 `blit_frame_to` 的
            // 帧头一致。清屏也放进块里，避免中间闪出空白帧。
            frame.extend_from_slice(b"\x1b[?2026h\x1b[?25l\x1b]8;;\x1b\\");
            if self.frame_clear {
                frame.extend_from_slice(b"\x1b[2J");
            }
        }
        let mut drawn = 0usize;
        self.cells.draw(content.inspect(|_| drawn += 1))?;
        self.drawn = drawn;
        Ok(())
    }

    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        // 只有 inline viewport 用；本程序是全屏。
        for _ in 0..n {
            self.out.write_all(b"\n")?;
        }
        self.out.flush()
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        // 帧自己的隐藏/显示在同步块里，这里写会闪在帧之间。
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        crossterm::cursor::position()
            .map(|(x, y)| Position { x, y })
            .map_err(io::Error::other)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, _position: P) -> io::Result<()> {
        // 帧内 `CUP` 归 `draw`，最终位置归 `flush`。
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.pending_clear = true;
        Ok(())
    }

    fn clear_region(&mut self, kind: ClearType) -> io::Result<()> {
        // resize 以 `All` 落到这里：缩小的边缘要靠同步块里的清屏才不残留。
        if matches!(kind, ClearType::All) {
            self.pending_clear = true;
        }
        Ok(())
    }

    fn size(&self) -> io::Result<Size> {
        let (width, height) = crossterm::terminal::size()?;
        Ok(Size { width, height })
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        let crossterm::terminal::WindowSize {
            columns,
            rows,
            width,
            height,
        } = crossterm::terminal::window_size()?;
        Ok(WindowSize {
            columns_rows: Size {
                width: columns,
                height: rows,
            },
            pixels: Size { width, height },
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        // 有些路径只换光标不换单元格，所以 `cursor` 为本帧愿望，
        // `emitted_cursor` 是上一次提交的最终状态。
        let Some(cursor) = self.cursor.take().or(self.emitted_cursor) else {
            return Ok(());
        };
        let drawn = std::mem::take(&mut self.drawn);
        let clear = std::mem::take(&mut self.frame_clear);
        if drawn == 0 && !clear && self.emitted_cursor == Some(cursor) {
            self.frame.borrow_mut().clear();
            return Ok(());
        }
        let bytes = {
            let mut frame = self.frame.borrow_mut();
            let frame = &mut *frame;
            write_cursor_position(frame, cursor);
            if self.emitted_cursor.map(|state| state.shape).unwrap_or(0) != cursor.shape {
                let _ = write!(frame, "\x1b[{} q", cursor.shape);
            }
            write_cursor_visibility(frame, cursor);
            frame.extend_from_slice(b"\x1b[?2026l");
            // 同步块外只重复最终 `CUP` 与可见性：原生 IME 在部分平台上
            // 不观察块内的光标移动，Windows Terminal 则会把重复当成移动。
            if repeat_ime_anchor_after_sync() {
                write_cursor_position(frame, cursor);
                write_cursor_visibility(frame, cursor);
            }
            std::mem::take(frame)
        };
        if let Err(error) = self.out.write_all(&bytes) {
            // 写到一半失败时先把同步块结束掉，终端不会停在半帧。
            let _ = self.out.write_all(b"\x1b[?2026l");
            let _ = self.out.flush();
            return Err(error);
        }
        self.out.flush()?;
        self.emitted_cursor = Some(cursor);
        Ok(())
    }
}

#[cfg(windows)]
fn repeat_ime_anchor_after_sync() -> bool {
    false
}

#[cfg(not(windows))]
fn repeat_ime_anchor_after_sync() -> bool {
    true
}

/// `CUP`：一基行列。
fn write_cursor_position(out: &mut Vec<u8>, cursor: HostCursorState) {
    let _ = write!(out, "\x1b[{};{}H", cursor.y + 1, cursor.x + 1);
}

fn write_cursor_visibility(out: &mut Vec<u8>, cursor: HostCursorState) {
    out.extend_from_slice(if cursor.visible {
        b"\x1b[?25h"
    } else {
        b"\x1b[?25l"
    });
}
