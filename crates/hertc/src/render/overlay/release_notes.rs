//! 发布浮层的尺寸、Markdown 样式与输入区域取自 herdr 0.9.5 的
//! src/ui/release_notes.rs 和 src/client/shell/overlays.rs（Apache-2.0）。

use ratatui::layout::Rect as ScreenRect;
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget, Wrap};

use super::*;
use crate::i18n;
use crate::overlay::overlay::ReleaseOverlay;
use crate::release_notes::ReleaseContent;
use crate::render::theme::Palette;

pub(super) fn area(content: Rect, kind: OverlayKind) -> Rect {
    let w = if kind == OverlayKind::ProductAnnouncement {
        88
    } else {
        80
    };
    let w = w.min(content.w.saturating_sub(4));
    let h = 24.min(content.h.saturating_sub(2));
    if w < 4 || h < 4 {
        EMPTY
    } else {
        centered(content, w, h)
    }
}

fn inline<'a>(mut text: &'a str, base: Style, code: Style) -> Vec<Span<'a>> {
    let mut spans = Vec::new();
    while let Some((before, rest)) = text.split_once('`') {
        let Some((literal, after)) = rest.split_once('`') else {
            break;
        };
        spans.push(Span::styled(before, base));
        spans.push(if literal.contains('=') {
            Span::styled(literal.replace(' ', "\u{a0}"), code)
        } else {
            Span::styled(literal, code)
        });
        text = after;
    }
    spans.push(Span::styled(text, base));
    spans
}

fn lines<'a>(content: &'a ReleaseContent, theme: &Palette) -> Vec<Line<'a>> {
    let base = Style::default().fg(theme.text);
    let accent = Style::default().fg(theme.accent);
    let code = accent.bg(theme.surface0).add_modifier(Modifier::BOLD);
    let mut out = Vec::new();
    if let ReleaseContent::ReleaseNotes {
        preview: true,
        update_install_command,
        ..
    } = content
    {
        out.push(Line::from(vec![
            Span::raw(" "),
            Span::styled("●", accent.add_modifier(Modifier::BOLD)),
            Span::styled(i18n::text(" update ready", " 更新就绪"), base.add_modifier(Modifier::BOLD)),
        ]));
        if let Some(command) = update_install_command {
            out.push(Line::from(vec![
                Span::styled(i18n::text(" detach, run ", " 先脱离，运行 "), base),
                Span::styled(command.as_str(), code),
                Span::styled(i18n::text(", then run hertc again to reconnect", "，再运行 hertc 重新连接"), base),
            ]));
        }
        out.push(Line::default());
    }
    let mut fenced = false;
    for text in content.body().lines() {
        if text.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if fenced {
            out.push(Line::from(vec![
                Span::styled("▏", accent.bg(theme.surface1)),
                Span::styled(format!(" {text}"), base.bg(theme.surface1)),
            ]));
        } else if let Some(heading) = text.strip_prefix("### ") {
            out.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    heading.trim().to_uppercase(),
                    accent.add_modifier(Modifier::BOLD),
                ),
            ]));
        } else if text.is_empty() {
            out.push(Line::default());
        } else {
            let (prefix, text) = text
                .strip_prefix("- ")
                .map_or((Span::raw(" "), text), |s| (Span::styled(" • ", accent), s));
            let mut spans = vec![prefix];
            spans.extend(inline(text, base, code));
            out.push(Line::from(spans));
        }
    }
    out
}

pub(super) fn draw(
    buf: &mut Buffer,
    rect: Rect,
    release: &mut ReleaseOverlay,
    theme: &Palette,
) -> OverlayHits {
    let mut hits = OverlayHits {
        popup: rect,
        ..OverlayHits::empty()
    };
    if rect == EMPTY {
        return hits;
    }
    fill_panel(buf, rect, theme);
    let base = Style::default()
        .bg(theme.panel_bg)
        .remove_modifier(Modifier::DIM);
    draw_menu_border(buf, rect, base.fg(theme.accent));
    let inner = ScreenRect::new(rect.x + 1, rect.y + 1, rect.w - 2, rect.h - 2);
    if inner.height < 8 || inner.width < 20 {
        return hits;
    }
    let (title, subtitle) = match release.content.as_ref() {
        ReleaseContent::ProductAnnouncement { title, version, .. } => (
            title.clone(),
            format!(
                "{} · v{version}",
                i18n::text("product announcement", "产品公告")
            ),
        ),
        ReleaseContent::ReleaseNotes {
            version, preview, ..
        } => (
            format!("v{}", version.strip_prefix('v').unwrap_or(version)),
            if *preview {
                i18n::text("update ready", "更新就绪")
            } else {
                i18n::text("what's new in this release", "本版新内容")
            }
            .to_owned(),
        ),
    };
    write_line(
        buf,
        inner.x + 1,
        inner.y,
        &title,
        inner.width - 2,
        base.fg(theme.text).add_modifier(Modifier::BOLD),
    );
    write_line(
        buf,
        inner.x + 1,
        inner.y + 1,
        &subtitle,
        inner.width - 2,
        base.fg(theme.overlay1),
    );
    let close = i18n::text(" esc close ", " esc 关闭 ");
    hits.cancel = Rect {
        x: inner.right() - close.len() as u16,
        y: inner.y,
        w: close.len() as u16,
        h: 1,
    };
    settings_button(
        buf,
        hits.cancel,
        close,
        base.bg(theme.accent)
            .fg(theme.accent_foreground())
            .add_modifier(Modifier::BOLD),
    );

    let mut body = ScreenRect::new(inner.x, inner.y + 3, inner.width, inner.height - 5);
    let paragraph = Paragraph::new(lines(&release.content, theme)).wrap(Wrap { trim: false });
    let height = usize::from(body.height);
    let mut rows = paragraph.line_count(body.width);
    if rows > height {
        body.width -= 1;
        rows = paragraph.line_count(body.width);
    }
    release.max_scroll = rows.saturating_sub(height).min(usize::from(u16::MAX));
    release.scroll = release.scroll.min(release.max_scroll);
    paragraph
        .scroll((release.scroll as u16, 0))
        .render(body, buf);
    if release.max_scroll > 0 {
        let track = Rect {
            x: body.right(),
            y: body.y,
            w: 1,
            h: body.height,
        };
        let metrics = Metrics {
            offset: release.scroll,
            max_offset: release.max_scroll,
            viewport_rows: body.height,
        };
        scrollbar::draw(buf, track, metrics, theme.overlay0, theme.overlay1, "▐");
        hits.scrollbar = Some((track, metrics));
    }
    let muted = base.fg(theme.overlay0);
    let text = base.fg(theme.text);
    Line::from(vec![
        Span::styled(i18n::text(" scroll ", " 滚动 "), muted),
        Span::styled(i18n::text("wheel ↑↓", "滚轮 ↑↓"), text),
        Span::styled(i18n::text("  ·  close", "  ·  关闭"), muted),
        Span::styled(i18n::text(" esc / enter ", " esc / enter "), text),
    ])
    .render(
        ScreenRect::new(inner.x, inner.bottom() - 1, inner.width, 1),
        buf,
    );
    hits
}
