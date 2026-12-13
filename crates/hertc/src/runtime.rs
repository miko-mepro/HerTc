//! 运行时视图：pane 到 VT 实例的映射、输出喂入、视图滚动与整屏绘制。

use std::collections::BTreeMap;
use std::time::Instant;

use hc_vt::{Error, Link};
use hc_vt::kitty::{ImageData, KittyError, Placement};
use ratatui::buffer::Buffer;

use crate::host::HostTheme;
use crate::input::link;
use crate::render::pane;
use crate::render::vt::{PaneVt, Scrollback};
use crate::workspace::model::Rect;

/// 保留滚动条那一列的最小 pane 宽度；再窄的 pane 不缩内容。
pub const GUTTER_MIN_WIDTH: u16 = 4;

/// 一个 pane 的矩形拆分。
///
/// 这是「pane 的矩形」的唯一来源：`content` 是 VT 的尺寸来源，`gutter` 是
/// 滚动条那一列，其余下游都从这里取，不再各自从 `outer` 推算。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneFrame {
    /// 扣掉边框后的 pane 矩形，包含 gutter。
    pub outer: Rect,
    /// 内容区：VT 的行列数取它。
    pub content: Rect,
    /// 滚动条那一列；不留 gutter 时为 `None`。
    pub gutter: Option<Rect>,
}

impl PaneFrame {
    /// 从扣掉边框的矩形划出 VT 内容区和 gutter。
    pub fn new(outer: Rect, gutter: bool) -> Self {
        let gutter = (gutter && outer.w > GUTTER_MIN_WIDTH).then(|| Rect {
            x: outer.x + (outer.w - 1),
            y: outer.y,
            w: 1,
            h: outer.h,
        });
        let content = Rect {
            w: outer.w - u16::from(gutter.is_some()),
            ..outer
        };
        Self {
            outer,
            content,
            gutter,
        }
    }
}

/// 每个 pane 的 VT 视图。
pub struct View {
    panes: BTreeMap<String, PaneVt>,
    scrollback: usize,
    gutter: bool,
    /// 当前配置的单元格像素尺寸；`None` 表示不出图。
    cell_px: Option<(u32, u32)>,
    link_hover: Option<LinkHover>,
}

/// 由命中帧的内容区换算得出的链接高亮。
struct LinkHover {
    pane: String,
    content: Rect,
    regions: Vec<Rect>,
}

impl View {
    /// `scrollback` 是每个 pane 保留的历史**字节**上限；`gutter` 决定 pane
    /// 右侧是否固定留出滚动条那一列。
    pub fn new(scrollback: usize, gutter: bool) -> Self {
        Self {
            panes: BTreeMap::new(),
            scrollback,
            gutter,
            cell_px: None,
            link_hover: None,
        }
    }

    /// 设置是否保留滚动条那一列。
    pub fn set_gutter(&mut self, gutter: bool) {
        self.gutter = gutter;
    }

    /// 当前是否保留滚动条那一列。
    pub fn gutter(&self) -> bool {
        self.gutter
    }

    /// 设置单元格像素尺寸并同步到已有 pane；`None` 不清洗底层 VT。
    ///
    /// 新建的 pane 在同步时按这里的当前值设置一次。
    pub fn set_cell_px(&mut self, cell_px: Option<(u32, u32)>) {
        self.cell_px = cell_px;
        if let Some((width, height)) = cell_px {
            for view in self.panes.values_mut() {
                view.vt_mut().set_cell_px(width, height);
            }
        }
    }

    /// 当前配置的单元格像素尺寸。
    pub fn cell_px(&self) -> Option<(u32, u32)> {
        self.cell_px
    }

    /// 该 pane 底层 VT 实际使用的单元格像素尺寸。
    pub fn pane_cell_px(&self, pane: &str) -> Option<(u32, u32)> {
        self.panes.get(pane).map(|view| view.vt().cell_px())
    }

    /// 同步已有与本帧新建的 pane 的宿主颜色基准。
    pub fn set_host_theme(&mut self, theme: &HostTheme) -> Result<(), Error> {
        for pane in self.panes.values_mut() {
            pane.set_host_theme(theme)?;
        }
        Ok(())
    }

    /// 按 VT 的存储 generation 刷新该 pane 的 placement 快照。
    ///
    /// generation 未变时不迭代 placement；失败原因交给调用方写状态行。
    pub fn refresh_kitty(&mut self, pane: &str) -> Result<(), String> {
        match self.panes.get_mut(pane) {
            Some(view) => view.refresh_kitty(),
            None => Ok(()),
        }
    }

    /// 该 pane 的 placement generation 与已缓存的快照。
    pub fn kitty(&self, pane: &str) -> Option<(u64, Option<&[Placement]>)> {
        self.panes.get(pane).map(PaneVt::kitty)
    }

    /// 丢弃每 pane 的 placement 快照，下一次刷新重新读取。
    pub fn reset_kitty(&mut self) {
        for view in self.panes.values_mut() {
            view.reset_kitty();
        }
    }

    /// 该 pane 某张图像的解码数据。
    pub fn image(&self, pane: &str, id: u32) -> Result<ImageData, KittyError> {
        let view = self.panes.get(pane).ok_or(KittyError::Invalid)?;
        view.image(id)
    }

    /// 该 pane 某张图像自身的 generation。
    pub fn image_generation(&self, pane: &str, id: u32) -> Result<u64, KittyError> {
        let view = self.panes.get(pane).ok_or(KittyError::Invalid)?;
        view.image_generation(id)
    }

    /// 按当前配置把 pane 内框拆成内容区与 gutter。
    pub fn frame(&self, outer: Rect) -> PaneFrame {
        PaneFrame::new(outer, self.gutter)
    }

    /// pane 的内容矩形：保留 gutter 时去掉最右一列。
    pub fn content_rect(&self, rect: Rect) -> Rect {
        self.frame(rect).content
    }

    /// 滚动条那一列的轨道矩形；不留 gutter 时为 `None`。
    pub fn gutter_rect(&self, rect: Rect) -> Option<Rect> {
        self.frame(rect).gutter
    }

    /// 按当前布局同步视图：新建缺失的、调整已有尺寸、删除不在布局里的。
    pub fn sync(&mut self, rects: &[(&str, Rect)]) {
        let keep: Vec<String> = rects.iter().map(|(pane, _)| pane.to_string()).collect();
        self.sync_visible(rects, &keep);
    }

    /// 按本帧可见的 pane 同步视图：新建缺失的、调整已有尺寸，只保留 `keep` 里的视图。
    ///
    /// 前置条件：`rects` 是本帧可见的 pane，`keep` 是结构里仍存在的全部 pane。
    /// 不在 `rects` 里但在 `keep` 里的 pane 保留视图、已有 scrollback 与尺寸，只从
    /// 绘制与命中里退出；zoom 期间被遮住的 pane 靠这条继续接收输出，退出 zoom 后
    /// 按原尺寸恢复。
    pub fn sync_visible(&mut self, rects: &[(&str, Rect)], keep: &[String]) {
        if self.link_hover.as_ref().is_some_and(|hover| {
            !rects.contains(&(hover.pane.as_str(), hover.content))
        }) {
            self.clear_link_hover();
        }
        for (pane, rect) in rects {
            match self.panes.get_mut(*pane) {
                Some(view) => {
                    if view.size() != (rect.w, rect.h) {
                        let _ = view.resize(rect.w, rect.h);
                    }
                }
                None => {
                    let mut created = PaneVt::new(rect.w, rect.h, self.scrollback);
                    if let Some((width, height)) = self.cell_px {
                        created.vt_mut().set_cell_px(width, height);
                    }
                    self.panes.insert(pane.to_string(), created);
                }
            }
        }
        self.panes.retain(|pane, _| keep.contains(pane));
    }

    /// 把终端字节喂给对应 pane；该 pane 没有视图时返回 false。
    pub fn feed(&mut self, pane: &str, bytes: &[u8]) -> bool {
        if !bytes.is_empty() {
            self.invalidate_link_hover(pane);
        }
        match self.panes.get_mut(pane) {
            Some(view) => {
                view.feed(bytes);
                true
            }
            None => false,
        }
    }

    /// 被同步输出压住的字节最早何时到点；全部没压帧时为 `None`。
    ///
    /// 事件循环把它并进等待上限，超时到了就调 [`Self::release_sync`]，
    /// 不阻塞其它 pane 的输出与输入。
    pub fn sync_wake(&self) -> Option<Instant> {
        self.panes.values().filter_map(PaneVt::sync_wake).min()
    }

    /// 释放每个 pane 到点的同步块；任一 pane 有字节落地就返回 `true`。
    pub fn release_sync(&mut self, now: Instant) -> bool {
        let mut released = false;
        for view in self.panes.values_mut() {
            released |= view.release_sync(now);
        }
        released
    }

    /// 用 attach 首帧重建 VT，并沿用该 pane 的尺寸和宿主基准。
    pub fn repaint(&mut self, pane: &str, bytes: &[u8], theme: &HostTheme) -> Result<(), Error> {
        let Some(view) = self.panes.get_mut(pane) else {
            return Ok(());
        };
        let (cols, rows) = view.size();
        let mut fresh = PaneVt::new(cols, rows, self.scrollback);
        if let Some((width, height)) = self.cell_px {
            fresh.vt_mut().set_cell_px(width, height);
        }
        fresh.set_host_theme(theme)?;
        fresh.feed(bytes);
        *view = fresh;
        self.invalidate_link_hover(pane);
        Ok(())
    }

    /// 从当前 viewport 解析命中帧内容区内的一个链接。
    pub fn link_at(&self, pane: &str, col: u16, row: u16) -> Result<Option<Link>, hc_vt::Error> {
        let Some(view) = self.panes.get(pane) else {
            return Ok(None);
        };
        link::resolve(view.vt(), col, row)
    }

    /// 按命中帧内容区内的指针位置给链接定位高亮。
    pub fn hover_link(
        &mut self,
        pane: &str,
        content: Rect,
        x: u16,
        y: u16,
    ) -> Result<(), hc_vt::Error> {
        if self.link_hover.as_ref().is_some_and(|hover| {
            hover.pane == pane
                && hover.content == content
                && hover.regions.iter().any(|rect| {
                    x >= rect.x && x - rect.x < rect.w && y == rect.y
                })
        }) {
            return Ok(());
        }
        self.clear_link_hover();
        let (Some(col), Some(row)) = (x.checked_sub(content.x), y.checked_sub(content.y)) else {
            return Ok(());
        };
        if col < content.w && row < content.h && let Some(link) = self.link_at(pane, col, row)? {
            let regions = link
                .regions
                .into_iter()
                .map(|region| Rect {
                    x: content.x + region.start_col,
                    y: content.y + region.row,
                    w: region.end_col - region.start_col + 1,
                    h: 1,
                })
                .collect();
            self.link_hover = Some(LinkHover {
                pane: pane.to_owned(),
                content,
                regions,
            });
        }
        Ok(())
    }

    pub fn link_hover_regions(&self) -> &[Rect] {
        self.link_hover.as_ref().map_or(&[], |hover| &hover.regions)
    }

    pub fn clear_link_hover(&mut self) -> bool {
        self.link_hover.take().is_some()
    }

    fn invalidate_link_hover(&mut self, pane: &str) {
        if self.link_hover.as_ref().is_some_and(|hover| hover.pane == pane) {
            self.clear_link_hover();
        }
    }

    /// 绘制全部 pane；`focused` 的光标位置作为返回值。
    ///
    /// `overlay` 的第二个元素标出这份覆盖属于哪个 pane；只叠加到那个 pane，
    /// 其余 pane 只画终端内容。视图滚离底部时不给光标位置：用户看的是历史，
    /// 光标不在屏幕上。
    pub fn draw(
        &mut self,
        buffer: &mut Buffer,
        rects: &[(&str, Rect)],
        focused: Option<&str>,
        overlay: Option<(pane::Overlay<'_>, &str)>,
    ) -> Option<(u16, u16)> {
        self.draw_with_cursor(buffer, rects, focused, overlay)
            .map(|cursor| cursor.position)
    }

    /// 绘制 pane，并从同一帧取得聚焦 pane 的光标样式和位置。
    pub fn draw_with_cursor(
        &mut self,
        buffer: &mut Buffer,
        rects: &[(&str, Rect)],
        focused: Option<&str>,
        overlay: Option<(pane::Overlay<'_>, &str)>,
    ) -> Option<pane::HostCursor> {
        let mut caret = None;
        for (pane, rect) in rects {
            let Some(view) = self.panes.get_mut(*pane) else {
                continue;
            };
            let pane_overlay = overlay
                .as_ref()
                .filter(|(_, owner)| *owner == *pane)
                .map(|(overlay, _)| *overlay);
            let area = ratatui::layout::Rect {
                x: rect.x,
                y: rect.y,
                width: rect.w,
                height: rect.h,
            };
            match view.frame() {
                Ok(mut frame) => {
                    if pane_overlay.is_some() {
                        let shift = i32::try_from(view.viewport_start_row().unwrap_or(0))
                            .unwrap_or(i32::MAX);
                        for row in &mut frame.rows {
                            row.y = row.y.saturating_add(shift);
                        }
                    }
                    pane::draw(buffer, area, &frame, view.initial_colors(), pane_overlay);
                    if focused == Some(*pane) && view.offset_from_bottom() == 0 {
                        caret = pane::host_cursor(area, &frame);
                    }
                }
                Err(_) => continue,
            }
        }
        caret
    }

    /// 相对当前位置滚动该 pane 的视图；返回位置是否变化。
    pub fn scroll(&mut self, pane: &str, delta: isize) -> bool {
        let scrolled = self
            .panes
            .get_mut(pane)
            .is_some_and(|view| view.scroll(delta));
        if scrolled {
            self.invalidate_link_hover(pane);
        }
        scrolled
    }

    /// 把该 pane 的视图落到底部。
    pub fn scroll_to_bottom(&mut self, pane: &str) {
        if self.link_hover.as_ref().is_some_and(|hover| hover.pane == pane)
            && self
                .scrollback(pane)
                .is_none_or(|scroll| scroll.offset_from_bottom != 0)
        {
            self.clear_link_hover();
        }
        if let Some(view) = self.panes.get_mut(pane) {
            view.scroll_to_bottom();
        }
    }

    /// 把该 pane 的视图落到离顶部 `row` 行处（滚动条轨道用）。
    pub fn scroll_to_row(&mut self, pane: &str, row: usize) {
        self.invalidate_link_hover(pane);
        if let Some(view) = self.panes.get_mut(pane) {
            view.scroll_to_row(row);
        }
    }

    /// 取该 pane `[start, end_exclusive)` 绝对屏幕行的单元格与折行标记。
    pub fn rows_range(
        &self,
        pane: &str,
        start: usize,
        end: usize,
    ) -> Result<Vec<hc_vt::ScreenTextRow>, String> {
        let view = self
            .panes
            .get(pane)
            .ok_or_else(|| format!("pane {pane} 没有视图"))?;
        view.rows_range(start, end)
            .map_err(|error| error.to_string())
    }

    /// 该 pane 的滚动状态。
    pub fn scrollback(&self, pane: &str) -> Option<Scrollback> {
        self.panes.get(pane)?.scrollback()
    }

    /// 该 pane 的视图离底部多少行。
    pub fn offset_from_bottom(&self, pane: &str) -> usize {
        self.panes
            .get(pane)
            .map(PaneVt::offset_from_bottom)
            .unwrap_or(0)
    }

    /// 该 pane 的视口行数；没有视图时为 0。
    pub fn viewport_rows(&self, pane: &str) -> u16 {
        self.panes.get(pane).map_or(0, |view| view.size().1)
    }

    /// 该 pane 是否处于 alternate screen。
    pub fn alt_screen(&self, pane: &str) -> Option<bool> {
        self.panes.get(pane)?.alt_screen().ok()
    }

    /// 该 pane 的一个 DEC 私有模式。
    pub fn mode(&self, pane: &str, mode: u16) -> Option<bool> {
        self.panes.get(pane)?.mode(mode).ok()
    }

    /// 按该 pane 的终端模式编码一次按键。
    pub fn encode_key(&self, pane: &str, input: &hc_vt::KeyInput) -> Option<Vec<u8>> {
        self.panes.get(pane)?.encode_key(input).ok()
    }

    /// 按该 pane 的终端模式编码一次按键事件。
    pub fn encode_key_event(&self, pane: &str, spec: &hc_vt::VtKeyEvent) -> Option<Vec<u8>> {
        self.panes.get(pane)?.encode_key_event(spec).ok()
    }

    /// 按该 pane 的终端模式编码一次粘贴。
    pub fn encode_paste(&self, pane: &str, text: &[u8]) -> Option<Vec<u8>> {
        self.panes.get(pane)?.paste(text).ok()
    }

    /// 按该 pane 的终端模式编码一次鼠标事件。
    pub fn encode_mouse(&self, pane: &str, input: hc_vt::MouseInput) -> Option<Vec<u8>> {
        self.panes.get(pane)?.mouse(input).ok()
    }

    /// 该 pane 的终端是否请求了鼠标上报。
    pub fn mouse_tracking(&self, pane: &str) -> bool {
        self.panes
            .get(pane)
            .map(|view| view.mouse_tracking())
            .unwrap_or(false)
    }

    /// 某个 pane 的视图尺寸。
    pub fn size(&self, pane: &str) -> Option<(u16, u16)> {
        self.panes.get(pane).map(PaneVt::size)
    }

    /// 某个 pane 的视口屏幕文本，供规则引擎匹配。
    ///
    /// 返回 `None` 表示该 pane 没有本地视图；`Some(Err(..))` 是 VT 读取失败。
    pub fn screen_text(&self, pane: &str) -> Option<Result<String, hc_vt::Error>> {
        let view = self.panes.get(pane)?;
        let (_, rows) = view.size();
        Some(
            view.viewport_rows()
                .map(|cells| hc_vt::screen_text(&cells, rows as usize)),
        )
    }

    /// 视图数量。
    pub fn len(&self) -> usize {
        self.panes.len()
    }

    /// 没有视图。
    pub fn is_empty(&self) -> bool {
        self.panes.is_empty()
    }
}
