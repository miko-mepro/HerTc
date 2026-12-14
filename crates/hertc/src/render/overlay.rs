//! 浮层的几何与文本框：居中、清底、边框与标题。
//!
//! 这里只产出纯文本与矩形，绘制到屏幕的调度由 `render::chrome` 与
//! `render::schedule` 负责，因此可在无终端的情况下验证。

mod release_notes;
mod worktree;

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use crate::i18n::{self, Language};
use crate::input::keys::KeyMap;
use crate::overlay::help;
use crate::overlay::integration;
use crate::overlay::navigator::Target as NavigatorTarget;
use crate::overlay::overlay::{Overlay, OverlayKind};
use crate::overlay::settings::SettingsSection;
use crate::render::navigator;
use crate::render::scrollbar::{self, Metrics};
use crate::workspace::model::Rect;

/// help 浮层的目标宽度。
const HELP_WIDTH: u16 = 76;
/// help 浮层的目标高度。
const HELP_HEIGHT: u16 = 22;
/// 空矩形，表示没有这个命中区域。
const EMPTY: Rect = Rect {
    x: 0,
    y: 0,
    w: 0,
    h: 0,
};

/// 一次绘制后可命中的区域。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayHits {
    /// 整个浮层框。
    pub popup: Rect,
    /// 当前浮层文本输入框的宿主光标位置。
    pub editor_cursor: Option<(u16, u16)>,
    /// 确认按钮；没有按钮时为空矩形。
    pub confirm: Rect,
    /// Rename 的清空按钮。
    pub clear: Rect,
    /// 取消或关闭按钮；没有按钮时为空矩形。
    pub cancel: Rect,
    /// 滚动条轨道与几何；没有滚动条时为空。
    pub scrollbar: Option<(Rect, Metrics)>,
    settings: Option<SettingsHits>,
    context_rows: Rect,
    menu_actions: Vec<crate::overlay::global_menu::GlobalMenuAction>,
    pub(super) navigator: Option<navigator::Hits>,
    worktree: Option<worktree::Hits>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SettingsHits {
    sections: [Rect; SettingsSection::ALL.len()],
    choices: Vec<(Rect, usize)>,
}

/// 鼠标落在浮层的哪个区域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayHit {
    /// 浮层之外。
    Outside,
    /// 框内正文。
    Body,
    /// 确认按钮。
    Confirm,
    Clear,
    /// 取消或关闭按钮。
    Cancel,
    /// 滚动条。
    Scrollbar,
}

impl OverlayHits {
    /// 没有浮层时的空命中集。
    pub fn empty() -> Self {
        Self {
            popup: EMPTY,
            editor_cursor: None,
            confirm: EMPTY,
            clear: EMPTY,
            cancel: EMPTY,
            scrollbar: None,
            settings: None,
            context_rows: EMPTY,
            menu_actions: Vec::new(),
            navigator: None,
            worktree: None,
        }
    }

    pub fn settings_section(&self, col: u16, row: u16) -> Option<SettingsSection> {
        self.settings.as_ref()?
            .sections
            .iter()
            .zip(SettingsSection::ALL)
            .find_map(|(rect, section)| inside(*rect, col, row).then_some(section))
    }

    pub fn worktree_mouse(&self, overlay: &mut Overlay, mouse: &crossterm::event::MouseEvent) -> crate::overlay::overlay::OverlayOutcome {
        worktree::mouse(self, overlay, mouse)
    }

    pub fn settings_row(&self, col: u16, row: u16) -> Option<usize> {
        self.settings
            .as_ref()?
            .choices
            .iter()
            .find_map(|&(rect, index)| inside(rect, col, row).then_some(index))
    }

    /// 当前帧鼠标命中的右键菜单条目。
    pub fn context_row(&self, col: u16, row: u16) -> Option<usize> {
        inside(self.context_rows, col, row).then(|| usize::from(row - self.context_rows.y))
    }

    pub fn menu_action(&self, col: u16, row: u16) -> Option<crate::overlay::global_menu::GlobalMenuAction> {
        self.menu_actions.get(self.context_row(col, row)?).copied()
    }

    pub fn is_navigator(&self) -> bool {
        self.navigator.is_some()
    }

    pub fn navigator_search(&self, col: u16, row: u16) -> bool {
        self.navigator
            .as_ref()
            .and_then(|hits| hits.search)
            .is_some_and(|rect| inside(rect, col, row))
    }

    /// 命中行的标识来自最后绘制的一帧。
    pub fn navigator_target(&self, col: u16, row: u16) -> Option<&NavigatorTarget> {
        self.navigator
            .as_ref()?
            .rows
            .iter()
            .find_map(|(rect, target)| inside(*rect, col, row).then_some(target))
    }

    /// 判断一个单元格落在哪个区域；按钮优先于框架，滚动条优先于正文。
    pub fn hit(&self, col: u16, row: u16) -> OverlayHit {
        if inside(self.confirm, col, row) {
            return OverlayHit::Confirm;
        }
        if inside(self.clear, col, row) {
            return OverlayHit::Clear;
        }
        if inside(self.cancel, col, row) {
            return OverlayHit::Cancel;
        }
        if let Some((track, _)) = self.scrollbar
            && inside(track, col, row)
        {
            return OverlayHit::Scrollbar;
        }
        if inside(self.popup, col, row) {
            return OverlayHit::Body;
        }
        OverlayHit::Outside
    }
}

fn inside(rect: Rect, col: u16, row: u16) -> bool {
    rect.w > 0
        && rect.h > 0
        && col >= rect.x
        && col < rect.x.saturating_add(rect.w)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.h)
}

/// 浮层在内容区里居中后的矩形：不超过内容区，也不小于 `1x1`。
pub fn centered(content: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(content.w).max(1);
    let h = height.min(content.h).max(1);
    Rect {
        x: content.x + content.w.saturating_sub(w) / 2,
        y: content.y + content.h.saturating_sub(h) / 2,
        w,
        h,
    }
}

/// 菜单条目左右留白与边框占宽。
const MENU_PADDING: u16 = 4;
/// 右键菜单的最小宽度。
const CONTEXT_MENU_MIN_WIDTH: u16 = 14;

/// 绘制菜单条目：`rows` 是逐行文案与是否为选中项。
///
/// 全局菜单在内容区居中，返回绘制后的框矩形。
pub fn draw_global_menu(buf: &mut Buffer, content: Rect, rows: &[(&str, bool)]) -> OverlayHits {
    if content.w == 0 || content.h == 0 {
        return OverlayHits::empty();
    }
    let (width, height) = menu_size(rows, content, 0);
    let rect = centered(content, width, height);
    draw_menu(buf, rect, rows);
    OverlayHits {
        popup: rect,
        ..OverlayHits::empty()
    }
}

/// 右键菜单以整屏裁剪落点，返回边框与可见条目的命中区域。
pub fn draw_context_menu(
    buf: &mut Buffer,
    anchor: (u16, u16),
    rows: &[(&str, bool)],
    theme: &crate::render::theme::Palette,
) -> OverlayHits {
    let rect = context_menu_area(crate::render::layout::from_ratatui(buf.area), anchor, rows);
    if rect.w < 2 || rect.h < 2 {
        return OverlayHits::empty();
    }
    fill_panel(buf, rect, theme);
    let border = Style::default().fg(theme.accent).bg(theme.panel_bg);
    draw_menu_border(buf, rect, border);
    let inner = Rect { x: rect.x + 1, y: rect.y + 1, w: rect.w - 2, h: rect.h - 2 };
    for (index, &(label, selected)) in rows.iter().take(usize::from(inner.h)).enumerate() {
        let y = inner.y + index as u16;
        let style = if selected {
            Style::default().fg(theme.accent_foreground()).bg(theme.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text).bg(theme.panel_bg)
        };
        buf.set_style(ratatui::layout::Rect::new(inner.x, y, inner.w, 1), style);
        write_line(buf, inner.x, y, label, inner.w, style);
    }
    OverlayHits {
        popup: rect,
        context_rows: inner,
        ..OverlayHits::empty()
    }
}

fn context_menu_area(screen: Rect, anchor: (u16, u16), rows: &[(&str, bool)]) -> Rect {
    let (w, h) = menu_size(rows, screen, CONTEXT_MENU_MIN_WIDTH);
    if w < 2 || h < 2 {
        return EMPTY;
    }
    Rect {
        x: anchor.0.clamp(screen.x, screen.x + screen.w - w),
        y: anchor.1.clamp(screen.y, screen.y + screen.h - h),
        w,
        h,
    }
}

/// 菜单框尺寸：宽取最长条目加留白，高取条目数加边框，都不超过内容区。
fn menu_size(rows: &[(&str, bool)], content: Rect, min_width: u16) -> (u16, u16) {
    let text_width = rows
        .iter()
        .map(|(label, _)| display_width(label) as u16)
        .max()
        .unwrap_or(0);
    let width = text_width
        .saturating_add(MENU_PADDING)
        .max(min_width)
        .min(content.w)
        .max(1);
    let height = (rows.len() as u16)
        .saturating_add(2)
        .min(content.h)
        .max(1);
    (width, height)
}

/// 把菜单画进 `rect`：清底后画边框，逐行条目按选中项反色。
fn draw_menu(buf: &mut Buffer, rect: Rect, rows: &[(&str, bool)]) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }
    clear(buf, rect);
    if rect.w < 2 || rect.h < 2 {
        for index in 0..rect.h as usize {
            let y = rect.y.saturating_add(index as u16);
            if y < buf.area.bottom() {
                buf.set_stringn(rect.x, y, "│", rect.w as usize, Style::default());
            }
        }
        return;
    }

    draw_menu_border(buf, rect, Style::default());
    let inner_w = rect.w - 2;
    let inner_h = rect.h - 2;
    for index in 0..inner_h as usize {
        let y = rect.y + 1 + index as u16;
        let (label, selected) = rows.get(index).copied().unwrap_or(("", false));
        let style = if selected {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        let line = menu_row(label, inner_w as usize);
        write_line(buf, rect.x + 1, y, &line, inner_w, style);
    }
}

fn draw_menu_border(buf: &mut Buffer, rect: Rect, style: Style) {
    let horizontal = "─".repeat(usize::from(rect.w - 2));
    write_line(buf, rect.x, rect.y, &format!("┌{horizontal}┐"), rect.w, style);
    write_line(buf, rect.x, rect.y + rect.h - 1, &format!("└{horizontal}┘"), rect.w, style);
    for y in rect.y + 1..rect.y + rect.h - 1 {
        write_line(buf, rect.x, y, "│", 1, style);
        write_line(buf, rect.x + rect.w - 1, y, "│", 1, style);
    }
}

/// 一行的框内文本：一个前导空格、截断后的文案与补齐到内宽的空白。
fn menu_row(label: &str, inner: usize) -> String {
    if inner == 0 {
        return String::new();
    }
    let content = take_width(label, inner.saturating_sub(1));
    let used = display_width(&content);
    format!(
        " {content}{}",
        " ".repeat(inner.saturating_sub(1).saturating_sub(used))
    )
}

/// 写一行文本；超出缓冲区下边界的部分跳过。
fn write_line(buf: &mut Buffer, x: u16, y: u16, text: &str, width: u16, style: Style) {
    if y >= buf.area.bottom() || width == 0 {
        return;
    }
    buf.set_stringn(x, y, text, width as usize, style);
}

/// 关闭确认框的目标尺寸。
const CONFIRM_WIDTH: u16 = 64;
/// 关闭确认框的目标高度。
const CONFIRM_HEIGHT: u16 = 6;

/// 上游 popup 在整屏水平留四列、垂直留两行。
fn popup_area(screen: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(screen.w.saturating_sub(4));
    let height = height.min(screen.h.saturating_sub(2));
    if width < 4 || height < 4 { return EMPTY; }
    centered(screen, width, height)
}

/// 当前浮层实际占用的框矩形。右键菜单以整屏为边界，其余浮层使用内容区。
pub fn area(overlay: &Overlay, content: Rect, map: &KeyMap) -> Rect {
    if content.w == 0 || content.h == 0 {
        return EMPTY;
    }
    match overlay.kind() {
        OverlayKind::Help => popup_area(content, HELP_WIDTH, HELP_HEIGHT),
        OverlayKind::ConfirmClose => popup_area(content, CONFIRM_WIDTH, CONFIRM_HEIGHT),
        OverlayKind::Rename => popup_area(content, 56, 7),
        OverlayKind::WorktreeCreate | OverlayKind::WorktreeOpen | OverlayKind::WorktreeRemove => worktree::area(overlay, content),
        OverlayKind::Onboarding => onboarding_area(content, &onboarding_prefix(map)),
        OverlayKind::Navigator => navigator::area(content),
        OverlayKind::GlobalMenu => global_menu_area(overlay, content),
        kind @ (OverlayKind::ProductAnnouncement | OverlayKind::ReleaseNotes) => release_notes::area(content, kind),
        OverlayKind::ContextMenu => {
            let rows = match overlay.context() {
                Some((target, highlighted)) => {
                    crate::overlay::context_menu::rows(target, highlighted)
                }
                None => Vec::new(),
            };
            let anchor = overlay.context_anchor().unwrap_or((content.x, content.y));
            context_menu_area(content, anchor, &rows)
        }
        _ => plain_layout(overlay, content).0,
    }
}

fn global_menu_area(overlay: &Overlay, screen: Rect) -> Rect {
    let items = overlay.menu();
    let width = items.items().map(|item| display_width(item.label) as u16 + 2 * u16::from(item.badge)).max().unwrap_or(0) + 4;
    let mut rect = centered(screen, width, items.items().count() as u16 + 2);
    if let Some(launcher) = overlay.menu_launcher {
        rect.x = (launcher.x + launcher.w).saturating_sub(rect.w).clamp(screen.x, screen.x + screen.w - rect.w);
        rect.y = launcher.y.saturating_sub(rect.h).clamp(screen.y, screen.y + screen.h - rect.h);
    }
    rect
}

fn draw_global_items(buf: &mut Buffer, overlay: &Overlay, screen: Rect, theme: &crate::render::theme::Palette) -> OverlayHits {
    let rect = global_menu_area(overlay, screen);
    if rect.w < 2 || rect.h < 2 { return OverlayHits::empty(); }
    fill_panel(buf, rect, theme);
    let normal = Style::default().fg(theme.text).bg(theme.panel_bg);
    let accent = normal.fg(theme.accent).add_modifier(Modifier::BOLD);
    let selected = accent.fg(theme.accent_foreground()).bg(theme.accent);
    draw_menu_border(buf, rect, normal.fg(theme.accent));
    let inner = Rect { x: rect.x + 1, y: rect.y + 1, w: rect.w - 2, h: rect.h - 2 };
    let mut hits = OverlayHits { popup: rect, context_rows: inner, ..OverlayHits::empty() };
    for (index, item) in overlay.menu().items().take(usize::from(inner.h)).enumerate() {
        let highlighted = index == overlay.menu_highlighted();
        let row = Rect { y: inner.y + index as u16, h: 1, ..inner };
        let style = if highlighted { selected } else { normal };
        let prefix = if item.badge { "   " } else { " " };
        settings_line(buf, row, &format!("{prefix}{}", item.label), style);
        if item.badge && row.w >= 2 { write_line(buf, row.x + 1, row.y, "●", 1, if highlighted { selected } else { accent }); }
        hits.menu_actions.push(item.action);
    }
    hits
}

/// 把标题与正文装进宽 `width` 的框，返回逐行文本（含上下边框）。
pub fn frame(title: &str, lines: &[String], width: u16) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    if width == 1 {
        let mut rows = vec!["┌".to_string()];
        rows.extend(lines.iter().map(|_| "│".to_string()));
        rows.push("└".to_string());
        return rows;
    }

    let inner = width as usize - 2;
    let title_part = if title.is_empty() {
        String::new()
    } else {
        take_width(&format!(" {title} "), inner)
    };
    let fill = inner - display_width(&title_part);
    let mut rows = vec![format!("┌{title_part}{}┐", "─".repeat(fill))];

    for line in lines {
        if inner == 0 {
            rows.push("││".to_string());
            continue;
        }
        let content = take_width(line, inner - 1);
        let used = display_width(&content);
        let padding = inner - 1 - used;
        rows.push(format!("│ {content}{}│", " ".repeat(padding)));
    }

    rows.push(format!("└{}┘", "─".repeat(inner)));
    rows
}

/// 把浮层画进 `content`：先按内容算居中框，框内清底后再画边框、标题与正文。
///
/// 返回这一帧的命中区域，调用方在鼠标事件里按它分派。
pub fn draw(
    buf: &mut Buffer,
    overlay: &mut Overlay,
    content: Rect,
    map: &KeyMap,
    theme: &crate::render::theme::Palette,
) -> OverlayHits {
    if overlay.kind() == OverlayKind::ContextMenu {
        let (Some((target, highlighted)), Some(anchor)) = (overlay.context(), overlay.context_anchor()) else {
            return OverlayHits::empty();
        };
        let rows = crate::overlay::context_menu::rows(target, highlighted);
        return draw_context_menu(buf, anchor, &rows, theme);
    }
    if content.w == 0 || content.h == 0 {
        return OverlayHits::empty();
    }
    if !matches!(overlay.kind(), OverlayKind::Navigator | OverlayKind::GlobalMenu) {
        buf.set_style(buf.area, Style::default().add_modifier(Modifier::DIM));
    }
    if overlay.kind() == OverlayKind::Help {
        return draw_help(buf, overlay, content, map, theme);
    }
    if overlay.kind() == OverlayKind::Rename {
        return draw_rename(buf, overlay, area(overlay, content, map), theme);
    }
    if overlay.kind() == OverlayKind::ConfirmClose {
        return draw_confirm_close(buf, overlay, content, theme);
    }
    if matches!(overlay.kind(), OverlayKind::WorktreeCreate | OverlayKind::WorktreeOpen | OverlayKind::WorktreeRemove) {
        return worktree::draw(buf, overlay, content, theme);
    }
    if overlay.kind() == OverlayKind::Settings {
        return draw_settings(buf, overlay, content, theme);
    }
    if overlay.kind() == OverlayKind::Onboarding {
        return draw_onboarding(buf, content, map, theme);
    }
    if let Some(state) = overlay.navigator_state_mut() {
        return navigator::draw(buf, state, content, theme);
    }
    if overlay.kind() == OverlayKind::GlobalMenu {
        return draw_global_items(buf, overlay, content, theme);
    }
    let kind = overlay.kind();
    if let Some(release) = &mut overlay.release {
        return release_notes::draw(buf, release_notes::area(content, kind), release, theme);
    }
    draw_plain(buf, overlay, content, theme)
}

// Onboarding 的文案与几何取自 herdr 0.9.5 的 src/ui/onboarding.rs 和 src/client/shell/overlays.rs（Apache-2.0）。
fn onboarding_prefix_suffix() -> &'static str {
    i18n::text(" enters prefix mode · ", " 进入前缀模式 · ")
}
const ONBOARDING_HELP_LABEL: &str = "?";
fn onboarding_help_suffix() -> &'static str {
    i18n::text(" shows keybinds and settings", " 显示快捷键和设置")
}

fn onboarding_prefix(map: &KeyMap) -> String {
    use crossterm::event::{KeyCode, KeyModifiers};

    let Some(mut key) = map.prefix() else {
        return "unbound".to_owned();
    };
    if let KeyCode::Char(letter) = key.code
        && key.mods.contains(KeyModifiers::SHIFT)
    {
        key.code = KeyCode::Char(letter.to_ascii_lowercase());
    }
    key.label()
}

fn onboarding_area(content: Rect, prefix: &str) -> Rect {
    let hint_width = 2
        + display_width(prefix)
        + display_width(onboarding_prefix_suffix())
        + display_width(ONBOARDING_HELP_LABEL)
        + display_width(onboarding_help_suffix());
    let width = (hint_width.saturating_add(5) as u16).max(64).min(content.w.saturating_sub(3));
    let height = 16.min(content.h.saturating_sub(2));
    if width < 4 || height < 4 {
        return EMPTY;
    }
    centered(content, width, height)
}

fn draw_onboarding(
    buf: &mut Buffer,
    content: Rect,
    map: &KeyMap,
    theme: &crate::render::theme::Palette,
) -> OverlayHits {
    let prefix = onboarding_prefix(map);
    let rect = onboarding_area(content, &prefix);
    if rect == EMPTY {
        return OverlayHits::empty();
    }
    fill_panel(buf, rect, theme);
    let base = Style::default().bg(theme.panel_bg).remove_modifier(Modifier::DIM);
    draw_menu_border(buf, rect, base.fg(theme.accent));
    let mut hits = OverlayHits {
        popup: rect,
        ..OverlayHits::empty()
    };
    if rect.h < 13 {
        return hits;
    }
    let x = rect.x + 1;
    let width = rect.w - 2;
    let text = base.fg(theme.overlay1);
    let accent = base.fg(theme.accent).add_modifier(Modifier::BOLD);
    for (offset, line, style) in [
        (1, "  hertc", base.fg(theme.text).add_modifier(Modifier::BOLD)),
        (2, i18n::text(
            "  terminal workspace manager for coding agents",
            "  面向 coding agent 的 terminal workspace 管理器",
        ), base.fg(theme.overlay0)),
        (4, i18n::text("  this is a mouse-first terminal.", "  这是一个鼠标优先的 terminal。"), text),
        (5, i18n::text(
            "  click the sidebar to switch workspaces, drag pane",
            "  点侧栏切换 workspace，拖 pane",
        ), text),
        (6, i18n::text(
            "  borders to resize, right-click for context menus.",
            "  边框调整尺寸，右键打开菜单。",
        ), text),
        (9, i18n::text(
            "  next: install optional agent integrations for more reliable state",
            "  下一步：安装可选的 agent 集成，让状态更可靠",
        ), text),
    ] {
        write_line(buf, x, rect.y + offset, line, width, style);
    }
    let mut hint_x = x;
    let right = x + width;
    for (part, style) in [
        ("  ", base),
        (prefix.as_str(), accent),
        (onboarding_prefix_suffix(), text),
        (ONBOARDING_HELP_LABEL, accent),
        (onboarding_help_suffix(), text),
    ] {
        write_line(buf, hint_x, rect.y + 8, part, right.saturating_sub(hint_x), style);
        hint_x = hint_x.saturating_add(display_width(part) as u16);
    }
    let button = i18n::text(" ↵ continue ", " ↵ 继续 ");
    let button_width = (display_width(button) as u16).min(width);
    hits.confirm = Rect { x, y: rect.y + rect.h - 2, w: button_width, h: 1 };
    let style = base.fg(theme.accent_foreground()).bg(theme.accent).add_modifier(Modifier::BOLD);
    write_line(buf, x, hits.confirm.y, button, button_width, style);
    hits
}

/// 在正文里居中排列按钮，保留短视口中每个按钮实际可见的宽度。
fn button_row<const N: usize>(inner: ratatui::layout::Rect, widths: [u16; N], offset: u16) -> [Rect; N] {
    let total = widths.iter().sum::<u16>() + 2 * (N.saturating_sub(1) as u16);
    let mut x = inner.x + inner.width.saturating_sub(total) / 2;
    let y = inner.y + offset.min(inner.height.saturating_sub(1));
    widths.map(|width| {
        let button = Rect { x, y, w: width.min(inner.right().saturating_sub(x)), h: 1 };
        x = x.saturating_add(width + 2);
        button
    })
}

/// Rename 的布局取自 herdr 0.9.5 client/shell/overlays.rs（Apache-2.0）。
fn draw_rename(
    buf: &mut Buffer,
    overlay: &Overlay,
    rect: Rect,
    theme: &crate::render::theme::Palette,
) -> OverlayHits {
    use ratatui::layout::Rect as ScreenRect;
    let mut hits = OverlayHits { popup: rect, ..OverlayHits::empty() };
    if rect == EMPTY { return hits; }
    fill_panel(buf, rect, theme);
    let normal = Style::default().fg(theme.text).bg(theme.panel_bg);
    draw_menu_border(buf, rect, normal.fg(theme.accent));
    let inner = ScreenRect::new(rect.x + 1, rect.y + 1, rect.w - 2, rect.h - 2);
    write_line(buf, inner.x, inner.y, &overlay.title(), inner.width, normal.add_modifier(Modifier::BOLD));
    let field = normal.bg(theme.surface0);
    let y = inner.y + 2;
    buf.set_style(ScreenRect::new(inner.x, y, inner.width, 1), field);
    if let Some(input) = overlay.input() {
        hits.editor_cursor = draw_editor(buf, ScreenRect::new(inner.x + 1, y, inner.width - 1, 1), input, field);
    }
    [hits.confirm, hits.clear, hits.cancel] = button_row(inner, [8, 10, 12], 3);
    let bold = field.add_modifier(Modifier::BOLD);
    settings_button(buf, hits.confirm, i18n::text(" ↵ save ", " ↵ 保存 "), bold.fg(theme.accent_foreground()).bg(theme.accent));
    settings_button(buf, hits.clear, i18n::text(" ^c clear ", " ^c 清除 "), bold);
    settings_button(buf, hits.cancel, i18n::text(" esc cancel ", " esc 取消 "), bold);
    hits
}

/// 关闭确认框：64x6 的框，一行说明与确认、取消两个按钮。
fn draw_confirm_close(
    buf: &mut Buffer,
    overlay: &Overlay,
    content: Rect,
    theme: &crate::render::theme::Palette,
) -> OverlayHits {
    let rect = popup_area(content, CONFIRM_WIDTH, CONFIRM_HEIGHT);
    let mut hits = OverlayHits { popup: rect, ..OverlayHits::empty() };
    if rect == EMPTY { return hits; }
    fill_panel(buf, rect, theme);
    let normal = Style::default().fg(theme.text).bg(theme.panel_bg);
    let red = normal.fg(theme.red);
    draw_menu_border(buf, rect, red);
    let inner = ratatui::layout::Rect::new(rect.x + 1, rect.y + 1, rect.w - 2, rect.h - 2);
    write_line(buf, inner.x, inner.y, &format!(" {}", overlay.title()), inner.width, red.add_modifier(Modifier::BOLD));
    if let Some(detail) = overlay.body_visible(1).first() {
        write_line(buf, inner.x, inner.y + 1, &format!(" {detail}"), inner.width, normal);
    }
    [hits.confirm, hits.cancel] = button_row(inner, [13, 12], 3);
    let bold = normal.add_modifier(Modifier::BOLD);
    settings_button(buf, hits.confirm, i18n::text(" ↵ confirm ", " ↵ 确认 "), bold.fg(theme.fill_foreground()).bg(theme.red));
    settings_button(buf, hits.cancel, i18n::text(" esc cancel ", " esc 取消 "), bold.bg(theme.surface0));
    hits
}

// Settings 的位置、分节和选项几何取自 herdr 0.9.5 的 settings_overlay.rs（Apache-2.0）。
fn draw_settings(
    buf: &mut Buffer,
    overlay: &Overlay,
    screen: Rect,
    theme: &crate::render::theme::Palette,
) -> OverlayHits {
    let Some(settings) = overlay.settings_state() else {
        return OverlayHits::empty();
    };
    let section = settings.section();
    let integrations = overlay.integration_state();

    let width = integration::WIDTH.min(screen.w.saturating_sub(4));
    let target_height = if section == SettingsSection::Integrations {
        let count = integrations.map_or(1, |state| state.rows().len().max(1)) as u16;
        14u16.saturating_add(count).max(integration::HEIGHT)
    } else {
        integration::HEIGHT
    };
    let height = target_height.min(screen.h.saturating_sub(2));
    if width < 4 || height < 4 {
        return OverlayHits::empty();
    }
    let rect = centered(screen, width, height);
    fill_panel(buf, rect, theme);
    let normal = Style::default().fg(theme.text).bg(theme.panel_bg);
    let muted = normal.fg(theme.overlay1);
    let selected = normal
        .fg(theme.accent_foreground())
        .bg(theme.accent)
        .add_modifier(Modifier::BOLD);
    draw_menu_border(buf, rect, normal.fg(theme.accent));
    let mut hits = OverlayHits {
        popup: rect,
        ..OverlayHits::empty()
    };
    let inner = Rect {
        x: rect.x + 1,
        y: rect.y + 1,
        w: width - 2,
        h: height - 2,
    };
    if inner.w < 20 || inner.h < 8 {
        return hits;
    }
    write_line(
        buf,
        inner.x,
        inner.y,
        i18n::text(" settings", " 设置"),
        inner.w,
        normal.add_modifier(Modifier::BOLD),
    );
    let integration_badge = integrations.is_some_and(|state| {
        state
            .rows()
            .iter()
            .any(|row| row.status == crate::integration::Status::Outdated)
    });
    let mut sections = [EMPTY; SettingsSection::ALL.len()];
    let mut x = inner.x;
    let right = inner.x + inner.w;
    for (hit, item) in sections.iter_mut().zip(SettingsSection::ALL) {
        let badge = item == SettingsSection::Integrations && integration_badge;
        let label = format!(" {}{} ", if badge { "● " } else { "" }, item.label());
        *hit = Rect {
            x,
            y: inner.y + 1,
            w: (display_width(&label) as u16).min(right.saturating_sub(x)),
            h: 1,
        };
        settings_line(
            buf,
            *hit,
            &label,
            if item == section { selected } else { muted },
        );
        if badge && item != section && hit.w >= 2 {
            write_line(
                buf,
                x + 1,
                hit.y,
                "●",
                1,
                muted.fg(theme.accent).add_modifier(Modifier::BOLD),
            );
        }
        x += hit.w + 1;
        if x >= right {
            break;
        }
    }
    write_line(
        buf,
        inner.x,
        inner.y + 2,
        &"─".repeat(inner.w as usize),
        inner.w,
        muted.fg(theme.surface0),
    );
    let content = Rect {
        y: inner.y + 4,
        h: inner.h - 7,
        ..inner
    };
    let mut choices = Vec::new();
    if section == SettingsSection::Theme {
        let visible = usize::from(content.h);
        for (offset, (index, name)) in settings
            .items()
            .iter()
            .enumerate()
            .skip(settings.scroll_top(visible))
            .take(visible)
            .enumerate()
        {
            let row = Rect {
                y: content.y + offset as u16,
                h: 1,
                ..content
            };
            let focused = index == settings.selected_index();
            let marker = if focused { "▸" } else { " " };
            let current = if index == settings.current_index() {
                " ✓"
            } else {
                ""
            };
            settings_line(
                buf,
                row,
                &format!(" {marker} {name}{current}"),
                if focused { selected } else { normal },
            );
            choices.push((row, index));
        }
    } else {
        let (title, description) = match section {
            SettingsSection::Language => (
                i18n::text("language", "界面语言"),
                i18n::text(
                    "choose the language for interface text",
                    "选择界面文字使用的语言",
                ),
            ),
            SettingsSection::Indicators => (
                i18n::text("agent status indicators", "agent 状态指示器"),
                i18n::text(
                    "choose color dots or distinct symbols for each state",
                    "为每种状态选择彩色圆点或区分符号",
                ),
            ),
            SettingsSection::Sound => (
                i18n::text("sound alerts", "声音提醒"),
                i18n::text(
                    "play sounds when agents change state in background",
                    "agent 在后台改变状态时播放声音",
                ),
            ),
            SettingsSection::Toast => (
                i18n::text("notification popups", "通知弹窗"),
                i18n::text(
                    "choose where background popup notifications should appear",
                    "选择后台弹窗通知出现的位置",
                ),
            ),
            SettingsSection::Integrations => (
                i18n::text("agent integrations", "agent 集成"),
                i18n::text(
                    "enable session restore and, where supported, direct status updates",
                    "启用 session 恢复，并在支持时直接上报状态",
                ),
            ),
            SettingsSection::Theme => unreachable!("Theme 绘制自己的列表"),
        };
        if section == SettingsSection::Integrations {
            let compact = content.h <= 3;
            let rows = if compact {
                content
            } else {
                write_line(
                    buf,
                    content.x,
                    content.y,
                    title,
                    content.w,
                    normal.add_modifier(Modifier::BOLD),
                );
                write_line(buf, content.x, content.y + 1, description, content.w, muted);
                if let Some(target) = overlay.integration_target().filter(|t| *t != "Local") {
                    write_line(buf, content.x, content.y + 2, target, content.w, muted);
                }
                Rect {
                    y: content.y + 3,
                    h: content.h.saturating_sub(3),
                    ..content
                }
            };
            if let Some(state) = integrations {
                let visible = usize::from(rows.h);
                let top = state.scroll_top(visible);
                for (offset, index) in (top..(top + visible).min(state.rows().len())).enumerate() {
                    let row = Rect {
                        y: rows.y + offset as u16,
                        h: 1,
                        ..rows
                    };
                    let item = state.rows()[index];
                    let focused = index == state.selected_index();
                    let row_bg = if focused { theme.surface0 } else { theme.panel_bg };
                    let (marker, status_text) = item.marker_and_status();
                    let marker_fg = match item.status {
                        crate::integration::Status::Current => theme.green,
                        crate::integration::Status::Outdated => theme.yellow,
                        crate::integration::Status::NotInstalled if item.available => theme.accent,
                        crate::integration::Status::NotInstalled => theme.overlay0,
                    };
                    let label_style = if focused {
                        Style::default()
                            .fg(theme.text)
                            .bg(row_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.subtext0).bg(row_bg)
                    };
                    let status_style = Style::default().fg(theme.overlay1).bg(row_bg);
                    settings_line(buf, row, "", Style::default().fg(theme.text).bg(row_bg));
                    write_line(
                        buf,
                        row.x,
                        row.y,
                        &format!(" {marker}"),
                        row.w.min(3),
                        Style::default().fg(marker_fg).bg(row_bg),
                    );
                    if row.w > 3 {
                        let label_w = 16.min(row.w.saturating_sub(3));
                        write_line(
                            buf,
                            row.x + 3,
                            row.y,
                            &format!("{:<15}", item.target.label()),
                            label_w,
                            label_style,
                        );
                    }
                    if row.w > 19 {
                        let status_full = match state.result(index) {
                            Some(result) => format!("{status_text} · {result}"),
                            None => status_text.to_string(),
                        };
                        write_line(
                            buf,
                            row.x + 19,
                            row.y,
                            &status_full,
                            row.w.saturating_sub(19),
                            status_style,
                        );
                    }
                    choices.push((row, index));
                }
            }
        } else {
            write_line(
                buf,
                content.x,
                content.y,
                title,
                content.w,
                normal.add_modifier(Modifier::BOLD),
            );
            write_line(buf, content.x, content.y + 1, description, content.w, muted);
            let rows = Rect {
                y: content.y + 3,
                h: content.h.saturating_sub(3),
                ..content
            };
            let stride = if section == SettingsSection::Toast {
                2
            } else {
                1
            };
            for (index, label) in settings.items().iter().enumerate() {
                let offset = index as u16 * stride;
                if offset >= rows.h {
                    break;
                }
                let row = Rect {
                    y: rows.y + offset,
                    h: 1,
                    ..rows
                };
                let focused = index == settings.selected_index();
                let marker = if focused { "▸" } else { " " };
                let current = if section == SettingsSection::Language
                    && index == settings.current_index()
                {
                    " ✓"
                } else {
                    ""
                };
                settings_line(
                    buf,
                    row,
                    &format!(" {marker} {label}{current}"),
                    if focused { selected } else { normal },
                );
                choices.push((row, index));
            }
        }
    }
    let show_apply = section != SettingsSection::Integrations
        || integrations.is_some_and(|state| !state.recommended().is_empty());
    let buttons_y = inner.y + inner.h - 1;
    let buttons_x = inner.x + inner.w.saturating_sub(if show_apply { 24 } else { 12 }) / 2;
    if show_apply {
        hits.confirm = Rect {
            x: buttons_x,
            y: buttons_y,
            w: 10,
            h: 1,
        };
        let label = if section == SettingsSection::Integrations {
            i18n::text(" ↵ install ", " ↵ 安装 ")
        } else {
            i18n::text(" ↵ apply ", " ↵ 应用 ")
        };
        settings_button(buf, hits.confirm, label, selected);
    }
    let close_x = buttons_x + if show_apply { 12 } else { 0 };
    hits.cancel = Rect {
        x: close_x,
        y: buttons_y,
        w: 12.min(right - close_x),
        h: 1,
    };
    settings_button(
        buf,
        hits.cancel,
        i18n::text(" esc close ", " esc 关闭 "),
        normal.bg(theme.surface0).add_modifier(Modifier::BOLD),
    );
    let hint = if section == SettingsSection::Integrations {
        integration::footer()
    } else {
        i18n::text(" ↑↓ select  tab section", " ↑↓ 选择  tab 切换分节")
    };
    write_line(
        buf,
        inner.x,
        buttons_y - 1,
        overlay.error().or_else(|| {
            (section == SettingsSection::Integrations)
                .then(|| overlay.integration_progress())
                .flatten()
        }).unwrap_or(hint),
        inner.w,
        muted,
    );
    hits.settings = Some(SettingsHits { sections, choices });
    if let Some(target) = overlay.integration_confirming() {
        return draw_integration_confirm(buf, rect, target.label());
    }
    hits
}

fn settings_line(buf: &mut Buffer, row: Rect, text: &str, style: Style) {
    buf.set_style(
        ratatui::layout::Rect::new(row.x, row.y, row.w, row.h),
        style,
    );
    write_line(buf, row.x, row.y, text, row.w, style);
}

fn settings_button(buf: &mut Buffer, row: Rect, text: &str, style: Style) {
    let width = (display_width(text) as u16).min(row.w);
    buf.set_style(
        ratatui::layout::Rect::new(row.x, row.y, row.w, row.h),
        style,
    );
    write_line(buf, row.x + (row.w - width) / 2, row.y, text, width, style);
}

/// 卸载确认小框：一行说明与确认、取消两个按钮，落在 integrations 框内。
fn draw_integration_confirm(buf: &mut Buffer, rect: Rect, label: &str) -> OverlayHits {
    let confirm_rect = centered(rect, 46, 6);
    clear(buf, confirm_rect);
    let lines = vec![
        match i18n::language() {
            Language::En => format!("remove {label} integration"),
            Language::ZhHans => format!("移除 {label} 集成"),
        },
        String::new(),
        String::new(),
        String::new(),
    ];
    let title = match i18n::language() {
        Language::En => format!("uninstall {label}?"),
        Language::ZhHans => format!("卸载 {label}？"),
    };
    let rows = frame(&title, &lines, confirm_rect.w);
    for (index, row) in rows.iter().take(confirm_rect.h as usize).enumerate() {
        let y = confirm_rect.y.saturating_add(index as u16);
        if y >= buf.area.bottom() {
            break;
        }
        buf.set_stringn(
            confirm_rect.x,
            y,
            row,
            confirm_rect.w as usize,
            Style::default(),
        );
    }

    let inner_w = confirm_rect.w.saturating_sub(2);
    if inner_w < 25 || confirm_rect.h < 5 {
        return OverlayHits {
            popup: rect,
            ..OverlayHits::empty()
        };
    }
    let confirm = Rect {
        x: confirm_rect.x + 2,
        y: confirm_rect.y + 3,
        w: 11,
        h: 1,
    };
    let cancel = Rect {
        x: confirm_rect.x + 15,
        y: confirm_rect.y + 3,
        w: 12,
        h: 1,
    };
    buf.set_stringn(
        confirm.x,
        confirm.y,
        i18n::text(" ↵ confirm ", " ↵ 确认 "),
        confirm.w as usize,
        Style::default(),
    );
    buf.set_stringn(
        cancel.x,
        cancel.y,
        i18n::text(" esc cancel ", " esc 取消 "),
        cancel.w as usize,
        Style::default(),
    );
    OverlayHits {
        popup: rect,
        confirm,
        cancel,
        ..OverlayHits::empty()
    }
}

/// 普通浮层：按正文宽高算居中框。
fn draw_plain(
    buf: &mut Buffer,
    overlay: &Overlay,
    content: Rect,
    theme: &crate::render::theme::Palette,
) -> OverlayHits {
    let (rect, lines) = plain_layout(overlay, content);
    let title = overlay.title();

    fill_panel(buf, rect, theme);
    let rows = frame(&title, &lines, rect.w);
    for (index, row) in rows.iter().take(rect.h as usize).enumerate() {
        let y = rect.y.saturating_add(index as u16);
        if y >= buf.area.bottom() {
            break;
        }
        buf.set_stringn(rect.x, y, row, rect.w as usize, Style::default());
    }

    OverlayHits {
        popup: rect,
        ..OverlayHits::empty()
    }
}

/// 普通浮层的框矩形与逐行正文；`area` 与 `draw` 共用这一份计算。
fn plain_layout(overlay: &Overlay, content: Rect) -> (Rect, Vec<String>) {
    let extra = overlay.input().is_some() as u16 + overlay.error().is_some() as u16;
    let list_height = content.h.saturating_sub(2).saturating_sub(extra);
    let mut lines = overlay.body_visible(list_height);
    if let Some(input) = overlay.input() {
        // 光标用单元格宽度的竖线标出，宽字符与中文都按字符边界切分。
        let (before, after) = input.value().split_at(input.cursor());
        let label = overlay.input_label();
        let head = if label.is_empty() {
            String::new()
        } else {
            format!("{label}: ")
        };
        lines.push(format!("{head}{before}▏{after}"));
    }
    if let Some(error) = overlay.error() {
        lines.push(format!("{}: {error}", i18n::text("error", "错误")));
    }

    let title = overlay.title();
    let mut text_width = display_width(&title);
    for line in &lines {
        text_width = text_width.max(display_width(line));
    }
    let width = (text_width + 4).min(content.w as usize).max(1) as u16;
    let height = (lines.len() as u16).saturating_add(2).min(content.h).max(1);
    (centered(content, width, height), lines)
}

/// 将文本与光标一起裁剪到同一行。位置交给宿主光标呈现路径。
pub(super) fn draw_editor(
    buf: &mut Buffer, area: ratatui::layout::Rect, input: &crate::overlay::text_input::TextInput, style: Style,
) -> Option<(u16, u16)> {
    let area = area.intersection(buf.area);
    if area.is_empty() { return None; }
    let (text, offset) = input.viewport(area.width);
    buf.set_style(area, style);
    write_line(buf, area.x, area.y, text, area.width, style);
    Some((area.x + offset, area.y))
}

/// help 的布局取自 herdr 0.9.5 client/shell/overlays.rs（Apache-2.0）。
fn draw_help(
    buf: &mut Buffer, overlay: &mut Overlay, content: Rect, map: &KeyMap, theme: &crate::render::theme::Palette,
) -> OverlayHits {
    use ratatui::{layout::Rect as ScreenRect, widgets::Widget};
    let rect = popup_area(content, HELP_WIDTH, HELP_HEIGHT);
    let mut hits = OverlayHits { popup: rect, ..OverlayHits::empty() };
    if rect == EMPTY { return hits; }
    fill_panel(buf, rect, theme);
    let normal = Style::default().fg(theme.text).bg(theme.panel_bg);
    let muted = normal.fg(theme.overlay0);
    draw_menu_border(buf, rect, normal.fg(theme.accent));
    let inner = ScreenRect::new(rect.x + 1, rect.y + 1, rect.w - 2, rect.h - 2);
    if inner.width < 20 || inner.height < 6 {
        overlay.set_help_geometry(0, 0);
        return hits;
    }
    let focused = overlay.help_search_focused();
    write_line(buf, inner.x, inner.y, i18n::text("keybinds", "快捷键"), inner.width, normal.add_modifier(Modifier::BOLD));
    hits.cancel = Rect { x: inner.right() - 13, y: inner.y, w: 13, h: 1 };
    settings_button(buf, hits.cancel, if focused {
        i18n::text(" esc back ", " esc 返回 ")
    } else {
        i18n::text(" esc close ", " esc 关闭 ")
    },
        normal.fg(theme.accent_foreground()).bg(theme.accent).add_modifier(Modifier::BOLD));
    let search_y = inner.y + 1;
    if focused {
        write_line(buf, inner.x, search_y, " / ", inner.width, normal);
        hits.editor_cursor = overlay.help_query().and_then(|input| draw_editor(buf,
            ScreenRect::new(inner.x + 3, search_y, inner.width - 3, 1), input, normal));
    } else {
        write_line(buf, inner.x, search_y, i18n::text(
            " / press / to filter by command or shortcut",
            " / 按 / 按命令或快捷键过滤",
        ), inner.width, muted);
    }
    let query = overlay.help_query().map_or("", |input| input.value());
    let paragraph = help::paragraph(map, query, theme);
    let mut body = ScreenRect::new(inner.x, inner.y + 3, inner.width, inner.height - 5);
    let scrolls = paragraph.line_count(body.width) > usize::from(body.height);
    if scrolls { body.width -= 1; }
    let max_offset = paragraph.line_count(body.width).saturating_sub(usize::from(body.height));
    overlay.set_help_geometry(max_offset, body.height);
    let offset = overlay.help_scroll();
    paragraph.scroll((u16::try_from(offset).unwrap_or(u16::MAX), 0)).render(body, buf);
    if scrolls {
        let track = Rect { x: body.right(), y: body.y, w: 1, h: body.height };
        let metrics = Metrics { offset, max_offset, viewport_rows: body.height };
        if let Some(thumb) = scrollbar::thumb(track, metrics) {
            for y in track.y..track.y + track.h {
                let color = if inside(thumb, track.x, y) { theme.overlay1 } else { theme.overlay0 };
                write_line(buf, track.x, y, "▐", 1, normal.fg(color));
            }
        }
        hits.scrollbar = Some((track, metrics));
    }
    let footer = if focused {
        i18n::text(
            " edit ←→/home/end · kill ^u/^k · yank ^y · scroll ↑↓ · back esc",
            " 编辑 ←→/home/end · 删除 ^u/^k · 粘贴 ^y · 滚动 ↑↓ · 返回 esc",
        )
    } else {
        i18n::text(
            " search / · scroll j/k/↑↓/pgup/pgdn · close esc/enter",
            " 搜索 / · 滚动 j/k/↑↓/pgup/pgdn · 关闭 esc/enter",
        )
    };
    write_line(buf, inner.x, inner.bottom() - 1, footer, inner.width, muted);
    hits
}

fn clear(buf: &mut Buffer, rect: Rect) {
    if rect.w == 0 {
        return;
    }
    for y in rect.y..rect.y.saturating_add(rect.h) {
        // 左边框可能落在双宽字符的尾格，首格也要清掉，否则 diff 会跳过边框。
        if let Some(x) = rect.x.checked_sub(1)
            && let Some(cell) = buf.cell_mut((x, y))
            && matches!(cell.diff_option, CellDiffOption::ForcedWidth(width) if width.get() == 2)
        {
            cell.reset();
        }
        for x in rect.x..rect.x.saturating_add(rect.w) {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.reset();
            }
        }
    }
}

/// 与上游 panel 一致，覆盖字符和底色，清除浮层背后的 DIM。
pub(super) fn fill_panel(buf: &mut Buffer, rect: Rect, theme: &crate::render::theme::Palette) {
    // 重置底层 pane 的列宽、尾格标记和样式，再绘制浮层。
    clear(buf, rect);
    buf.set_style(
        ratatui::layout::Rect::new(rect.x, rect.y, rect.w, rect.h),
        Style::default().bg(theme.panel_bg),
    );
}

fn display_width(text: &str) -> usize {
    Span::raw(text).width()
}

fn take_width(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for character in text.chars() {
        let width = Span::raw(character.to_string()).width();
        if used + width > max {
            break;
        }
        used += width;
        out.push(character);
    }
    out
}
