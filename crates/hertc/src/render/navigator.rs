//! Navigator 的行窗口、状态呈现与同帧命中区域。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect as ScreenRect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Paragraph, Widget, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::config::StatusIndicatorStyle;
use crate::endpoint::MachineTarget;
use crate::overlay::navigator::{Navigator, Target, status_label};
use crate::render::chrome::{attention_color, endpoint_status_presentation, status_icon};
use crate::render::layout::from_ratatui;
use crate::render::overlay::{OverlayHits, centered, draw_editor, fill_panel};
use crate::render::scrollbar::{self, Metrics};
use crate::render::theme::Palette;
use crate::workspace::model::Rect;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Hits {
    pub search: Option<Rect>,
    pub rows: Vec<(Rect, Target)>,
}

pub(super) fn area(content: Rect) -> Rect {
    let width = content.w.saturating_sub(4).min(116);
    let height = content.h.saturating_sub(2).min(42);
    if width < 4 || height < 9 { return from_ratatui(ScreenRect::default()); }
    centered(content, width, height)
}

pub(super) fn draw(
    buf: &mut Buffer,
    state: &mut Navigator,
    content: Rect,
    theme: &Palette,
) -> OverlayHits {
    let popup = area(content);
    if popup.w == 0 { return OverlayHits::empty(); }
    let rect = ScreenRect::new(popup.x, popup.y, popup.w, popup.h);
    let text = Style::default().fg(theme.text).bg(theme.panel_bg);
    let muted = text.fg(theme.overlay0);
    let title = match state.diagnostic() {
        Some(MachineTarget::Endpoint(_)) => crate::i18n::text(
            " Machine diagnostics · enter connect · esc back ",
            " Machine 诊断 · enter 连接 · esc 返回 ",
        ),
        Some(_) => crate::i18n::text(
            " Machine diagnostics · esc back ",
            " Machine 诊断 · esc 返回 ",
        ),
        None => crate::i18n::text(" Go to ", " 跳转到 "),
    };
    let block = Block::bordered()
        .style(Style::default().bg(theme.panel_bg))
        .border_style(text.fg(theme.accent));
    let inner = block.inner(rect);
    fill_panel(buf, popup, theme);
    block.render(rect, buf);
    buf.set_stringn(rect.x + 2, rect.y, title, usize::from(rect.width - 4), text.fg(theme.accent));
    if let Some(detail) = state.diagnostic_detail() {
        Paragraph::new(detail)
            .style(text)
            .wrap(Wrap { trim: false })
            .render(inner, buf);
        let mut hits = OverlayHits::empty();
        hits.popup = popup;
        return hits;
    }

    let mut hits = Hits {
        search: None,
        rows: Vec::new(),
    };
    let mut scrollbar = None;
    let mut editor_cursor = None;
    if inner.width > 0 && inner.height > 0 {
        let search = u16::from(inner.height >= 2);
        let footer = u16::from(inner.height >= 3);
        let details = if inner.height >= 5 { 2 } else { 0 };
        let rule = u16::from(inner.height >= 6);
        let list_y = inner.y + search + rule;
        let height = inner.height - search - rule - footer - details;
        let visible = state.visible(usize::from(height));
        let selected = state.selected_index();
        let rows = state.rows();
        let max_scroll = rows.len().saturating_sub(usize::from(height));
        let track = max_scroll > 0 && inner.width > 1;
        let row_width = inner.width - u16::from(track);
        if search > 0 {
            let field = ScreenRect::new(inner.x, inner.y, inner.width, 1);
            let count = rows.iter().filter(|row| row.status.is_some()).count();
            let count = match crate::i18n::language() {
                crate::i18n::Language::En => format!(
                    "{count} {}",
                    if count == 1 { "terminal" } else { "terminals" }
                ),
                crate::i18n::Language::ZhHans => format!("{count} 个 terminal"),
            };
            let count_width = count.width().min(usize::from(field.width));
            let search_width = field.width.saturating_sub(count_width as u16 + 1);
            let label = if state.search_focused() {
                " / ".to_owned()
            } else if let Some(filter) = state.filter_label() {
                format!(" / {filter}")
            } else if state.query().value().is_empty() {
                crate::i18n::text(
                    " / search agents and terminals",
                    " / 搜索 agent 和 terminal",
                )
                .to_owned()
            } else {
                format!(" / {}", state.query().value())
            };
            let style = if state.search_focused() { text } else { muted };
            buf.set_stringn(field.x, field.y, label, usize::from(search_width), style);
            if state.search_focused() && search_width > 3 {
                editor_cursor = draw_editor(buf, ScreenRect::new(field.x + 3, field.y, search_width - 3, 1), state.query(), text);
            }
            right_text(buf, field, &count, muted);
            hits.search = Some(from_ratatui(field));
        }
        if rule > 0 {
            buf.set_stringn(
                inner.x,
                inner.y + search,
                "─".repeat(usize::from(inner.width)),
                usize::from(inner.width),
                text.fg(theme.surface1),
            );
        }
        if rows.is_empty() {
            buf.set_stringn(
                inner.x,
                list_y,
                crate::i18n::text(
                    " No matching agents or terminals",
                    " 无匹配的 agent 或 terminal",
                ),
                usize::from(row_width),
                muted,
            );
        }
        for index in visible.clone() {
            let row = &rows[index];
            let y = list_y + (index - visible.start) as u16;
            let row_rect = ScreenRect::new(inner.x, y, row_width, 1);
            let selected = Some(index) == selected;
            let style = if row.stale {
                muted
                    .bg(if selected {
                        theme.surface0
                    } else {
                        theme.panel_bg
                    })
                    .add_modifier(Modifier::DIM)
            } else if selected {
                text.fg(theme.accent_foreground())
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else if matches!(row.target, Target::Machine(_)) {
                text.fg(theme.subtext0)
            } else {
                text
            };
            let style = if row.status.is_none() {
                style.add_modifier(Modifier::BOLD)
            } else {
                style
            };
            buf.set_style(row_rect, style);
            let pane = row.status.is_some();
            let connector = if pane {
                if rows.get(index + 1).is_some_and(|row| row.status.is_some()) {
                    "├─ "
                } else {
                    "└─ "
                }
            } else {
                ""
            };
            let pad = usize::from(row.depth.saturating_sub(u8::from(pane))) * 2 + 1;
            let current = if row.current { "◆ " } else { "" };
            let prefix = format!("{}{connector}{current}", " ".repeat(pad));
            let dot = row
                .status
                .map(|status| status_icon(status, StatusIndicatorStyle::Dots));
            let mut label = format!(
                "{prefix}{}{}",
                dot.map(|dot| format!("{dot} ")).unwrap_or_default(),
                row.label
            );
            let highlight = row.stale || selected;
            let cell_style = if highlight { style } else { muted };
            let columns = match (pane, row_width) {
                (true, 64..) => 24,
                (true, 36..) => 12,
                _ => 0,
            };
            let mut label_width = usize::from(row_width - columns);
            if let Target::Machine(MachineTarget::Endpoint(id)) = &row.target {
                if !matches!(id, crate::endpoint::ClientEndpointId::Local) || row.stale {
                    let (glyph, color) = endpoint_status_presentation(&row.meta, theme);
                    let signal = if row.stale {
                        format!("{glyph} {}", row.meta)
                    } else {
                        glyph.to_owned()
                    };
                    label_width = label_width.saturating_sub(signal.width() + 1);
                    right_text(
                        buf,
                        row_rect,
                        &signal,
                        if selected {
                            style
                        } else {
                            cell_style.fg(color)
                        },
                    );
                }
            } else if matches!(row.target, Target::Machine(_)) {
                label.push_str(" · ");
                label.push_str(&row.meta);
            } else if !pane && !row.meta.is_empty() {
                let used = (label.width() + 1).min(usize::from(row_width)) as u16;
                let room = ScreenRect::new(row_rect.x + used, y, row_width - used, 1);
                right_text(buf, room, &row.meta, style);
            }
            buf.set_stringn(inner.x, y, label, label_width, style);
            if let (Some(status), Some(dot)) = (row.status, dot) {
                let width = usize::from(row_width);
                if pad + 2 <= width {
                    buf.set_stringn(row_rect.x + pad as u16, y, connector, 2, cell_style);
                }
                if prefix.width() + dot.width() <= width {
                    let dot_style = if highlight {
                        style
                    } else {
                        muted.fg(attention_color(theme, status).unwrap_or(theme.overlay0))
                    };
                    buf.set_stringn(
                        row_rect.x + prefix.width() as u16,
                        y,
                        dot,
                        dot.width(),
                        dot_style,
                    );
                }
                if columns > 0 {
                    buf.set_stringn(
                        row_rect.right() - columns + 1,
                        y,
                        row.agent.unwrap_or("terminal"),
                        11,
                        cell_style,
                    );
                }
                if columns == 24 {
                    let status = row.agent.map_or("shell", |_| status_label(status));
                    buf.set_stringn(row_rect.right() - 11, y, status, 11, cell_style);
                }
            }
            hits.rows.push((from_ratatui(row_rect), row.target.clone()));
        }
        if track {
            let track = Rect {
                x: inner.right() - 1,
                y: list_y,
                w: 1,
                h: height,
            };
            let metrics = Metrics {
                offset: visible.start,
                max_offset: max_scroll,
                viewport_rows: height,
            };
            scrollbar::draw(buf, track, metrics, theme.overlay0, theme.overlay1, "▐");
            scrollbar = Some((track, metrics));
        }
        if details > 0
            && let Some(row) = selected.and_then(|index| rows.get(index))
        {
            let y = list_y + height;
            let detail = row.detail.lines().next().unwrap_or_default();
            buf.set_stringn(
                inner.x,
                y,
                format!(" {detail}"),
                usize::from(inner.width),
                text.fg(theme.subtext0),
            );
            buf.set_stringn(
                inner.x,
                y + 1,
                format!(" {}", row.meta),
                usize::from(inner.width),
                muted,
            );
        }
        if footer > 0 {
            let footer = if state.search_focused() {
                crate::i18n::text(
                    " search type · move ↑↓/ctrl+n/p · open enter · back esc",
                    " 输入搜索 · 移动 ↑↓/ctrl+n/p · 打开 enter · 返回 esc",
                )
            } else {
                crate::i18n::text(
                    " ↑↓/j/k rows · ←→ workspace · / search · a/b/w/i/d filter · enter open · esc close",
                    " ↑↓/j/k 行 · ←→ workspace · / 搜索 · a/b/w/i/d 过滤 · enter 打开 · esc 关闭",
                )
            };
            buf.set_stringn(
                inner.x,
                inner.bottom() - 1,
                footer,
                usize::from(inner.width),
                muted,
            );
        }
    }
    let mut overlay_hits = OverlayHits::empty();
    overlay_hits.popup = popup;
    overlay_hits.editor_cursor = editor_cursor;
    overlay_hits.scrollbar = scrollbar;
    overlay_hits.navigator = Some(hits);
    overlay_hits
}

fn right_text(buf: &mut Buffer, rect: ScreenRect, text: &str, style: Style) {
    let width = text.width().min(usize::from(rect.width));
    if width > 0 {
        buf.set_stringn(rect.right() - width as u16, rect.y, text, width, style);
    }
}

