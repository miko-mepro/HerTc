//! worktree 浮层的布局参照 herdr `client/shell/worktree_overlays.rs`（Apache-2.0）。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect as ScreenRect;

use super::*;
use crate::i18n;
use crate::overlay::overlay::OverlayOutcome;
use crate::render::{layout, theme::Palette};
use crate::worktree::model::Source;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Hits {
    kind: OverlayKind,
    source: Option<Source>,
    remove_path: Option<String>,
    force: bool,
    search: Rect,
    rows: Vec<(Rect, String)>,
}

pub(super) fn area(overlay: &Overlay, screen: Rect) -> Rect {
    match overlay.kind() {
        OverlayKind::WorktreeCreate => popup_area(screen, 68, 12),
        OverlayKind::WorktreeRemove => popup_area(screen, 72, 10),
        _ => {
            let count = overlay.worktree_list().map_or(0, |(_, entries)| entries.len());
            popup_area(screen, 96, (count.min(10) as u16 * 2 + 7).clamp(12, 26))
        }
    }
}

pub(super) fn draw(buf: &mut Buffer, overlay: &Overlay, screen: Rect, theme: &Palette) -> OverlayHits {
    let rect = area(overlay, screen);
    let mut hits = OverlayHits { popup: rect, ..OverlayHits::empty() };
    if rect == EMPTY { return hits; }

    let inner = ScreenRect::new(rect.x + 1, rect.y + 1, rect.w - 2, rect.h - 2);
    let normal = Style::default().fg(theme.text).bg(theme.panel_bg);
    let bold = normal.add_modifier(Modifier::BOLD);
    let removing = overlay.kind() == OverlayKind::WorktreeRemove;
    let accent = if removing { theme.red } else { theme.accent };
    fill_panel(buf, rect, theme);
    draw_menu_border(buf, rect, normal.fg(accent));
    let title = overlay.title();
    let title_style = if removing { bold.fg(accent) } else { bold };
    write_line(buf, inner.x, inner.y, &title, inner.width, title_style);

    let mut targets = Hits {
        kind: overlay.kind(), source: overlay.worktree_source().cloned(),
        remove_path: overlay.remove_entry().map(|entry| entry.path.clone()),
        force: overlay.remove_requires_force(), search: EMPTY, rows: Vec::new(),
    };
    let last = inner.height - 1;
    let (label, width, progress, status_row) = match overlay.kind() {
        _ if overlay.worktree_busy && overlay.worktree_source().is_none() => {
            ("", 0, i18n::text("opening…", "打开中…"), last.saturating_sub(1))
        }
        OverlayKind::WorktreeOpen => {
            draw_list(buf, overlay, inner, &mut targets, &mut hits.editor_cursor, theme);
            (i18n::text(" ↵ open ", " ↵ 打开 "), 10, i18n::text("opening…", "打开中…"), last.saturating_sub(2).max(1))
        }
        OverlayKind::WorktreeCreate => {
            let compact = inner.height < 10;
            let field = if compact { 2 } else { 3 };
            let checkout = if compact { 3 } else { 5 };
            let line = |buf: &mut Buffer, offset, text: &str, style| {
                if offset < last { write_line(buf, inner.x, inner.y + offset, text, inner.width, style); }
            };
            if let Some(source) = overlay.worktree_source() {
                line(buf, field - 1, &format!(" {}   {}", i18n::text("branch", "分支"), source.repo_root), normal.fg(theme.overlay0));
            }
            if field < last && let Some(input) = overlay.input() {
                let y = inner.y + field;
                let style = normal.bg(theme.surface0);
                buf.set_style(ScreenRect::new(inner.x, y, inner.width, 1), style);
                hits.editor_cursor = draw_editor(buf, ScreenRect::new(inner.x + 1, y, inner.width - 1, 1), input, style);
            }
            line(buf, checkout, " checkout", normal.fg(theme.overlay0));
            let preview = overlay.checkout_preview().unwrap_or_else(|| i18n::text("path unavailable", "路径不可用").into());
            line(buf, checkout + 1, &format!(" {preview}"), normal.fg(theme.subtext0));
            (i18n::text(" ↵ create and open ", " ↵ 创建并打开 "), 20, i18n::text("creating…", "创建中…"), last.saturating_sub(1))
        }
        _ => {
            if let Some(entry) = overlay.remove_entry() {
                let details = [i18n::text(" This removes the checkout folder:", " 这会删除 checkout 目录：").to_owned(), format!(" {}", entry.path),
                    format!(" {}   {}", entry.label(), entry.status_label())];
                for (i, detail) in details.iter().enumerate() {
                    let row = i as u16 + 1;
                    if row < last { write_line(buf, inner.x, inner.y + row, detail, inner.width, normal); }
                }
            }
            let label = if targets.force {
                i18n::text(" ↵ delete anyway ", " ↵ 强制删除 ")
            } else {
                i18n::text(" ↵ remove ", " ↵ 删除 ")
            };
            (label, 18, i18n::text("removing…", "删除中…"), 5.min(last.saturating_sub(1)))
        }
    };
    if overlay.worktree_busy { hits.editor_cursor = None; }
    if status_row > 0 && status_row < last {
        let status = if overlay.worktree_busy { Some((progress, theme.accent)) }
            else { overlay.error().map(|reason| (reason, theme.red)) };
        if let Some((text, color)) = status {
            write_line(buf, inner.x, inner.y + status_row, &format!(" {text}"), inner.width, normal.fg(color));
        }
    }
    [hits.confirm, hits.cancel] = button_row(inner, [width, 12], last);
    if overlay.worktree_source().is_none() || overlay.remove_entry().is_some_and(|entry| !entry.is_linked) {
        hits.confirm = EMPTY;
    } else {
        let foreground = if removing { theme.fill_foreground() } else { theme.accent_foreground() };
        settings_button(buf, hits.confirm, label, bold.fg(foreground).bg(accent));
    }
    settings_button(buf, hits.cancel, i18n::text(" esc cancel ", " esc 取消 "), bold.bg(theme.surface0));
    hits.worktree = Some(targets);
    hits
}

fn draw_list(buf: &mut Buffer, overlay: &Overlay, inner: ScreenRect, hits: &mut Hits,
    cursor: &mut Option<(u16, u16)>, theme: &Palette) {
    let Some((list, entries)) = overlay.worktree_list() else { return; };
    if inner.height < 3 { return; }
    let filtered = list.filtered_indices();
    let count = match i18n::language() {
        i18n::Language::En => {
            if filtered.len() == entries.len() { format!("{} checkouts", entries.len()) }
            else { format!("{}/{} checkouts", filtered.len(), entries.len()) }
        }
        i18n::Language::ZhHans => {
            if filtered.len() == entries.len() { format!("{} 个 checkout", entries.len()) }
            else { format!("{}/{} 个 checkout", filtered.len(), entries.len()) }
        }
    };
    let search = ScreenRect::new(inner.x, inner.y + 1, inner.width, 1);
    hits.search = layout::from_ratatui(search);
    let normal = Style::default().fg(theme.text).bg(theme.panel_bg);
    let muted = normal.fg(theme.overlay0);
    let count_width = (display_width(&count) as u16).min(search.width);
    let left = search.width - count_width;
    if let Some(input) = overlay.input() {
        write_line(buf, search.x, search.y, " / ", left, normal);
        *cursor = draw_editor(buf, ScreenRect::new(search.x + 3, search.y, left.saturating_sub(4), 1), input, normal);
    } else {
        write_line(buf, search.x, search.y, i18n::text(" / filter worktrees", " / 过滤 worktree"), left, muted);
    }
    write_line(buf, search.x + left, search.y, &count, count_width, muted);
    if inner.height < 5 { return; }
    write_line(buf, inner.x, inner.y + 2, &"─".repeat(inner.width.into()), inner.width, normal.fg(theme.surface1));
    // 短视口只登记实际画出的行，底行留给按钮，有诊断时另留一行。
    let y = inner.y + 3;
    let status = inner.bottom() - 3;
    let bottom = if overlay.error().is_some() || overlay.worktree_busy { status } else { inner.bottom() - 1 };
    let height = bottom.saturating_sub(y);
    if height == 0 { return; }
    let visible = (inner.height.saturating_sub(6) / 2).max(1);
    for (slot, (selected, index)) in list.visible_indices(&filtered, visible).enumerate() {
        let row = y + slot as u16 * 2;
        let entry = &entries[index];
        let rect = ScreenRect::new(inner.x, row, inner.width, (bottom - row).min(2));
        let style = if selected { normal.fg(theme.accent_foreground()).bg(theme.accent) } else { normal };
        buf.set_style(rect, style);
        let status = entry.status_label();
        let status_width = (display_width(&status) as u16).min(rect.width);
        write_line(buf, rect.x, row, &format!(" {}", entry.label()), rect.width - status_width, style.add_modifier(Modifier::BOLD));
        write_line(buf, rect.right() - status_width, row, &status, status_width, style);
        if rect.height == 2 {
            write_line(buf, rect.x, row + 1, &format!(" {}", entry.path), rect.width, if selected { style } else { muted });
        }
        hits.rows.push((layout::from_ratatui(rect), entry.path.clone()));
    }
    if filtered.is_empty() { write_line(buf, inner.x, y, i18n::text(" no matching worktrees", " 无匹配的 worktree"), inner.width, muted); }
}

pub(super) fn mouse(frame: &OverlayHits, overlay: &mut Overlay, mouse: &MouseEvent) -> OverlayOutcome {
    let Some(hits) = &frame.worktree else { return OverlayOutcome::None; };
    if hits.kind != overlay.kind() || hits.source.as_ref() != overlay.worktree_source()
        || hits.remove_path.as_deref() != overlay.remove_entry().map(|entry| entry.path.as_str()) {
        return OverlayOutcome::None;
    }
    let (x, y) = (mouse.column, mouse.row);
    let code = match mouse.kind {
        MouseEventKind::ScrollUp if hits.kind == OverlayKind::WorktreeOpen => KeyCode::Up,
        MouseEventKind::ScrollDown if hits.kind == OverlayKind::WorktreeOpen => KeyCode::Down,
        MouseEventKind::Down(MouseButton::Left) => match frame.hit(x, y) {
            OverlayHit::Cancel => KeyCode::Esc,
            OverlayHit::Confirm if hits.force == overlay.remove_requires_force() => KeyCode::Enter,
            _ if inside(hits.search, x, y) => {
                overlay.focus_worktree_search();
                return OverlayOutcome::None;
            }
            _ => return hits.rows.iter().find(|(rect, _)| inside(*rect, x, y))
                .map_or(OverlayOutcome::None, |(_, path)| overlay.open_worktree_path(path)),
        },
        _ => return OverlayOutcome::None,
    };
    overlay.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}
