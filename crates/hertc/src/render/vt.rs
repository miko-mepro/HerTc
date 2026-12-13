//! 每个 pane 一个 VT 实例：字节进，帧出。

use std::time::Instant;

use hc_vt::kitty::{ImageData, KittyError, Placement};
use hc_vt::{Colors, Error, Frame, KeyInput, MouseInput, ScreenTextRow, Vt, VtKeyEvent};

use crate::host::HostTheme;
use crate::render::sync_output::SyncOutput;

/// 一个 pane 的 kitty placement 快照。
///
/// `generation` 是 VT 图像存储的全局戳；`placements` 是上次读取时的 owned 副本。
struct KittySnapshot {
    generation: u64,
    revision: u64,
    offset: usize,
    placements: Vec<Placement>,
}

/// 一个 pane 的滚动状态，以"离底部多少行"为准。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scrollback {
    /// 视图离底部多少行；0 表示贴底跟随新输出。
    pub offset_from_bottom: usize,
    /// 可滚动的最大行数；0 表示没有历史可滚。
    pub max_offset_from_bottom: usize,
    /// 视口一次可见的行数。
    pub viewport_rows: u16,
}

/// 一个 pane 的终端状态。
pub struct PaneVt {
    vt: Vt,
    cols: u16,
    rows: u16,
    /// 最近一次读取的 placement 快照；`None` 表示从未读取。
    kitty: Option<KittySnapshot>,
    /// 用内置颜色与宿主答复组成的默认色。程序改色只存在于 `vt` 的当前颜色中。
    initial: Result<Colors, Error>,
    /// 跨 chunk 的同步输出：结束标记之前不放行，VT 里只有完整帧。
    sync: SyncOutput,
}

impl PaneVt {
    /// `scrollback` 是保留的历史**字节**上限（`Vt::new` 的口径）。
    ///
    /// 默认色快照在这里取，早于任何 `feed`：此时读到的就是 VT 的内置默认值。
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        let mut vt = Vt::new(cols, rows, scrollback);
        let initial = vt.colors();
        Self {
            vt,
            cols,
            rows,
            kitty: None,
            initial,
            sync: SyncOutput::default(),
        }
    }

    /// 用于渲染和 OSC 重置的默认色与调色板。
    pub fn initial_colors(&self) -> Option<&Colors> {
        self.initial.as_ref().ok()
    }

    /// 将已确认的宿主颜色应用到 VT 默认值。Ghostty 保留程序的 OSC 改色。
    pub fn set_host_theme(&mut self, theme: &HostTheme) -> Result<(), Error> {
        let initial = self.initial.as_mut().map_err(|error| *error)?;
        let foreground = theme
            .foreground
            .filter(|color| *color != initial.foreground);
        let background = theme
            .background
            .filter(|color| *color != initial.background);
        let mut palette = initial.palette;
        for (entry, measured) in palette.iter_mut().zip(theme.palette) {
            if let Some(color) = measured {
                *entry = color;
            }
        }
        let changed_palette = (palette != initial.palette).then_some(&palette);
        self.vt
            .set_default_colors(foreground, background, changed_palette)?;
        initial.foreground = foreground.unwrap_or(initial.foreground);
        initial.background = background.unwrap_or(initial.background);
        initial.palette = palette;
        Ok(())
    }

    /// 底层 VT 的只读访问。
    pub fn vt(&self) -> &Vt {
        &self.vt
    }

    /// 底层 VT 的可变访问；改单元格像素尺寸等设置用。
    pub fn vt_mut(&mut self) -> &mut Vt {
        &mut self.vt
    }

    /// 输出和滚动都能改变 placement 的 viewport 坐标，图像存储可能保持不变。
    pub fn refresh_kitty(&mut self) -> Result<(), String> {
        let generation = self
            .vt
            .placement_generation()
            .map_err(|error| format!("读取 kitty placement generation 失败：{error}"))?;
        if generation == 0 && self.kitty.is_none() {
            return Ok(());
        }
        let revision = self.vt.content_revision();
        let offset = self.offset_from_bottom();
        if self.kitty.as_ref().is_some_and(|snapshot| {
            snapshot.generation == generation && snapshot.revision == revision && snapshot.offset == offset
        }) {
            return Ok(());
        }
        let mut snapshot = self
            .vt
            .placements()
            .map_err(|error| format!("读取 kitty placement 失败：{error}"))?;
        // VT 已按当前 viewport 定位。换算为贴底坐标，graphics 再计入本帧偏移。
        let scroll = i32::try_from(offset).unwrap_or(i32::MAX);
        for placement in &mut snapshot.placements {
            if let Some((_, y)) = &mut placement.viewport_pos {
                *y = y.saturating_sub(scroll);
            }
        }
        self.kitty = Some(KittySnapshot {
            generation: snapshot.generation,
            revision,
            offset,
            placements: snapshot.placements,
        });
        Ok(())
    }

    /// 当前的 placement generation 与已缓存的快照。
    ///
    /// pane 隐藏后重新显示时，绘制端可能已丢弃上一帧的 placement。
    pub fn kitty(&self) -> (u64, Option<&[Placement]>) {
        match &self.kitty {
            Some(snapshot) => (snapshot.generation, Some(&snapshot.placements)),
            None => (0, None),
        }
    }

    /// 丢弃 placement 快照，下一次刷新重新读取。
    pub fn reset_kitty(&mut self) {
        self.kitty = None;
    }

    /// 该 pane 某张图像的解码数据。
    pub fn image(&self, id: u32) -> Result<ImageData, KittyError> {
        self.vt.image(id)
    }

    /// 该 pane 某张图像自身的 generation，不复制像素。
    pub fn image_generation(&self, id: u32) -> Result<u64, KittyError> {
        self.vt.image_generation(id)
    }

    /// 送入任意切分的字节流；不完整的转义序列留在解析器内部。
    ///
    /// 程序用 `CSI ?2026h` … `CSI ?2026l` 包住的帧在结束标记之前不放行，
    /// 所以 `vt` 只见过完整的帧。视图停在历史里时不动：底座的视口是绝对行，
    /// 新输出只会让 `offset_from_bottom` 变大；贴底时继续跟随尾部。
    pub fn feed(&mut self, bytes: &[u8]) {
        let ready = self.sync.push(bytes, Instant::now());
        if !ready.is_empty() {
            self.vt.feed(&ready);
        }
    }

    /// 压住的同步块最早何时到点；没有压帧时为 `None`。
    pub fn sync_wake(&self) -> Option<Instant> {
        self.sync.wake()
    }

    /// 到点释放压住的字节；返回是否真的有字节喂进 VT。
    pub fn release_sync(&mut self, now: Instant) -> bool {
        match self.sync.release(now) {
            Some(bytes) if !bytes.is_empty() => {
                self.vt.feed(&bytes);
                true
            }
            _ => false,
        }
    }

    /// 改变网格大小后，按新的历史范围恢复离底部的行数。
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<(), Error> {
        let offset = self.offset_from_bottom();
        self.vt.resize(cols, rows)?;
        self.cols = cols;
        self.rows = rows;
        if offset > 0 && let Some(scroll) = self.scrollback() {
            self.apply_offset(offset, scroll.max_offset_from_bottom);
        } else {
            self.scroll_to_bottom();
        }
        Ok(())
    }

    /// 当前视口。
    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// 取一帧；历史行不包含在内。
    pub fn frame(&mut self) -> Result<Frame, Error> {
        self.vt.frame(0)
    }

    /// 视口单元格，按屏幕坐标取最近 `rows` 行。
    ///
    /// 前置条件：取的是尾部（最新输出），与视图滚动位置无关——agent 检测
    /// 始终判定屏幕最后若干行。
    pub fn viewport_rows(&self) -> Result<Vec<ScreenTextRow>, Error> {
        let total = self.vt.total_rows()?;
        let start = total.saturating_sub(self.rows as usize);
        self.vt.screen_text_rows_range(start, total)
    }

    /// 屏幕缓冲的总行数：历史加视口；底座查询失败时为 `None`。
    pub fn total_rows(&self) -> Option<usize> {
        self.vt.total_rows().ok()
    }

    /// 视口第一行的绝对屏幕行；底座查询失败时为 `None`。
    ///
    /// 绝对行与 [`Self::rows_range`] 共用同一坐标系，选区与 copy mode 的光标
    /// 都用它表达，滚动不会改变已选中的单元格。
    pub fn viewport_start_row(&self) -> Option<usize> {
        let scroll = self.scrollback()?;
        Some(scroll.max_offset_from_bottom - scroll.offset_from_bottom)
    }

    /// 取 `[start, end_exclusive)` 绝对屏幕行的单元格与折行标记。
    pub fn rows_range(&self, start: usize, end: usize) -> Result<Vec<ScreenTextRow>, Error> {
        self.vt.screen_text_rows_range(start, end)
    }

    /// 当前滚动状态；`None` 表示底座查询失败。
    pub fn scrollback(&self) -> Option<Scrollback> {
        let bar = self.vt.scrollbar()?;
        Some(Scrollback {
            offset_from_bottom: usize::try_from(bar.total.saturating_sub(bar.offset + bar.len))
                .ok()?,
            max_offset_from_bottom: usize::try_from(bar.total.saturating_sub(bar.len)).ok()?,
            viewport_rows: u16::try_from(bar.len).unwrap_or(u16::MAX),
        })
    }

    /// 构造时设置的历史保留上限（字节）；底座查询失败时为 `None`。
    pub fn scrollback_max_bytes(&self) -> Option<usize> {
        self.vt.scrollback_max_bytes()
    }

    /// 视图离底部多少行。
    pub fn offset_from_bottom(&self) -> usize {
        self.scrollback()
            .map_or(0, |scroll| scroll.offset_from_bottom)
    }

    /// 相对当前位置滚动 `delta` 行：正数向历史，负数向底部。返回位置是否变化。
    pub fn scroll(&mut self, delta: isize) -> bool {
        let Some(scroll) = self.scrollback() else {
            return false;
        };
        let target = if delta >= 0 {
            scroll.offset_from_bottom.saturating_add(delta as usize)
        } else {
            scroll.offset_from_bottom.saturating_sub(delta.unsigned_abs())
        }
        .min(scroll.max_offset_from_bottom);
        if target == scroll.offset_from_bottom {
            return false;
        }
        self.apply_offset(target, scroll.max_offset_from_bottom);
        true
    }

    /// 回到贴底，之后跟随新输出。
    pub fn scroll_to_bottom(&mut self) {
        self.vt.scroll_to_bottom();
    }

    /// 把视图落到离顶部 `row` 行处；越界时夹到可滚范围。
    pub fn scroll_to_row(&mut self, row: usize) {
        let Some(scroll) = self.scrollback() else {
            return;
        };
        let row = row.min(scroll.max_offset_from_bottom);
        self.apply_offset(scroll.max_offset_from_bottom - row, scroll.max_offset_from_bottom);
    }

    /// 把视口落到离底部 `offset` 行处；`0` 用贴底形式，避免空历史时被钉在顶部。
    fn apply_offset(&mut self, offset: usize, max_offset: usize) {
        let offset = offset.min(max_offset);
        if offset == 0 {
            self.vt.scroll_to_bottom();
        } else {
            self.vt.scroll_to_row(max_offset - offset);
        }
    }

    /// 按终端当前模式编码一次按键。
    pub fn encode_key(&self, input: &KeyInput) -> Result<Vec<u8>, Error> {
        self.vt.key(input)
    }

    /// 按终端当前模式编码一次按键事件。
    pub fn encode_key_event(&self, spec: &VtKeyEvent) -> Result<Vec<u8>, Error> {
        self.vt.key_event(spec)
    }

    /// 按括号粘贴模式编码一次粘贴。
    pub fn paste(&self, text: &[u8]) -> Result<Vec<u8>, Error> {
        self.vt.paste(text)
    }

    /// 按终端当前的鼠标协议编码一次鼠标事件。
    pub fn mouse(&self, input: MouseInput) -> Result<Vec<u8>, Error> {
        self.vt.mouse(input)
    }

    /// 终端是否请求了鼠标上报。
    pub fn mouse_tracking(&self) -> bool {
        self.vt.mouse_tracking()
    }

    /// 终端是否处于 alternate screen。
    pub fn alt_screen(&self) -> Result<bool, Error> {
        self.vt.alt_screen()
    }

    /// 查询一个 DEC 私有模式。
    pub fn mode(&self, mode: u16) -> Result<bool, Error> {
        self.vt.mode(mode)
    }
}
