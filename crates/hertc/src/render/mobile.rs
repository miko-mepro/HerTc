//! 单列布局：header 两行内容、`switch` 按钮与全屏 switcher 的几何与绘制。
//!
//! 几何与绘制分开：`header_layout`/`switcher_layout` 只算矩形，`draw_header`/
//! `draw_switcher` 只按矩形画。命中阶段读同一份布局结论，因此画出来的位置与
//! 能点到的位置由构造保证一致。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::agent::aggregate::{active_agent_view, aggregate_agent_rows};
use crate::agent::board::{AgentBoard, Attention};
use crate::config::{AgentPanelSort, StatusIndicatorStyle};
use crate::endpoint::{ClientEndpointId, EndpointState};
use crate::git::board::GitBoard;
use crate::input::navigate::NavEntry;
use crate::overlay::global_menu;
use crate::render::chrome::{attention_color, endpoint_status_presentation, status_icon};
use crate::render::scrollbar::{self, Metrics};
use crate::render::theme::Palette;
use crate::workspace::model::Workspace;
use hertc_agent::agent::agent_label;

/// `switch` 与 `close` 按钮的宽度（列）。
pub const MOBILE_BUTTON_WIDTH: u16 = 10;

/// 连接状态占用单列 header 之后一行的右侧。
pub fn draw_lifecycle_banner(
    buffer: &mut Buffer,
    area: Rect,
    label: &str,
    state: &str,
    detail: &str,
    theme: &Palette,
) -> Option<Rect> {
    if area.is_empty() {
        return None;
    }
    let (glyph, color) = endpoint_status_presentation(state, theme);
    let text = format!("{glyph} {label} · {detail}");
    let width = (text.width() + 2).min(usize::from(area.width)) as u16;
    let row = Rect::new(area.right() - width, area.y, width, 1);
    let style = Style::default().bg(theme.surface0);
    Clear.render(row, buffer);
    buffer.set_style(row, style);
    if row.width > 2 {
        put_text(buffer, row.x + 1, row.y, row.width - 2, &text, style.fg(color));
    }
    Some(row)
}

/// 单列底部提示使用调用方保留的一行。
pub fn draw_notice_banner(
    buffer: &mut Buffer,
    row: Rect,
    title: &str,
    body: Option<&str>,
    dot: Color,
    theme: &Palette,
) {
    let style = Style::default().bg(theme.surface0);
    Clear.render(row, buffer);
    buffer.set_style(row, style);
    let right = row.right();
    let x = put_segment(buffer, row.x, row.y, right, " ", style);
    let x = put_segment(buffer, x, row.y, right, "● ", style.fg(dot));
    let x = put_segment(buffer, x, row.y, right, title, style.fg(theme.text).add_modifier(Modifier::BOLD));
    if let Some(body) = body.filter(|body| !body.is_empty()) {
        let style = style.fg(theme.overlay0);
        let x = put_segment(buffer, x, row.y, right, " · ", style);
        put_text(buffer, x, row.y, right.saturating_sub(x), body, style);
    }
}

/// header 与 switcher 绘制所需的事实。
pub struct MobileFacts<'a> {
    /// 全部 space 与 tab 的结构。
    pub workspace: &'a Workspace,
    /// 当前 space 的下标。
    pub active_space: usize,
    /// 当前 tab 的下标。
    pub active_tab: usize,
    /// agent 检测结果板。
    pub board: &'a AgentBoard,
    /// git 事实板。
    pub git: &'a GitBoard,
    /// `[ui] git` 开关。
    pub git_enabled: bool,
    /// 主题。
    pub theme: &'a Palette,
    /// 状态图标档位。
    pub status_indicators: StatusIndicatorStyle,
    pub agent_panel_sort: AgentPanelSort,
}

/// header 的几何：整体、左侧状态区与右侧按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MobileHeader {
    /// header 整体。
    pub area: Rect,
    /// 左侧状态区。
    pub status: Rect,
    /// 右侧 `switch` 按钮。
    pub button: Rect,
}

/// switcher 的几何与命中。
#[derive(Debug, Clone, Default)]
pub struct MobileSwitcher {
    /// 头部两行（高度不足时为实际高度）。
    pub header: Rect,
    /// 右上角关闭按钮。
    pub close: Rect,
    /// 头部下方的整行分隔线。
    pub rule: Rect,
    /// 条目区（含左缘滚动轨道那一列）。
    pub viewport: Rect,
    /// 每个可见条目的矩形与目标。
    pub targets: Vec<(Rect, NavEntry)>,
    /// 条目区滚动上限（行）。
    pub max_scroll: usize,
    /// 本帧采用的滚动位置（行）。
    pub scroll: usize,
    /// 条目总行数。
    pub total_rows: usize,
}

/// 一个 switcher 条目。
pub struct MobileItem {
    /// 条目的行文本。
    pub lines: Vec<Line<'static>>,
    /// 条目底色。
    pub background: Color,
    /// 确认目标；段名与提示行没有目标。
    pub target: Option<NavEntry>,
}

/// header 的几何。
pub fn header_layout(area: Rect) -> MobileHeader {
    let button_width = MOBILE_BUTTON_WIDTH.min(area.width);
    let button = Rect {
        x: area.x + area.width.saturating_sub(button_width),
        y: area.y,
        width: button_width,
        height: area.height,
    };
    let status = Rect {
        x: area.x,
        y: area.y,
        width: button.x.saturating_sub(area.x).saturating_sub(1),
        height: area.height,
    };
    MobileHeader {
        area,
        status,
        button,
    }
}

/// 按显示宽度截断，超出时以 `…` 结尾。
///
/// 前置条件：`max_width` 是可用列数。宽度足够时原样返回。
pub fn truncate_end(text: &str, max_width: usize) -> String {
    if UnicodeWidthStr::width(text) <= max_width {
        return text.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut width = 0usize;
    for character in text.chars() {
        let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
        if width + character_width > max_width - 1 {
            break;
        }
        width += character_width;
        out.push(character);
    }
    out.push('…');
    out
}

/// 状态的显示名，取值沿用上游 `status_text`。
pub fn status_text(attention: Attention) -> &'static str {
    crate::i18n::attention_label(attention)
}

/// 当前 space 的 tab 指示：`tab <标签>` 或 `tab <标签> · <序号>/<总数>`。
/// 一个 space 的 tab 指示；`active` 是聚焦 tab 的下标。
fn format_tab_status(space: &crate::workspace::model::Space, active: usize) -> String {
    let label = space
        .tabs
        .get(active)
        .map(|tab| tab.label.as_str())
        .unwrap_or("1");
    if space.tabs.len() <= 1 {
        format!("tab {label}")
    } else {
        format!("tab {label} · {}/{}", active + 1, space.tabs.len())
    }
}

/// 绘制 header：第一行状态标记、space 名与 tab 指示，第二行 agent 汇总。
///
/// 前置条件：`layout.area` 落在 `buffer` 内且与 `chrome::layout` 给出的
/// `mobile_header` 一致。
pub fn draw_header(buffer: &mut Buffer, layout: MobileHeader, facts: &MobileFacts<'_>) {
    if layout.area.width == 0 || layout.area.height == 0 {
        return;
    }
    let theme = facts.theme;
    buffer.set_style(layout.area, Style::default().bg(theme.panel_bg));
    draw_header_status(buffer, layout, facts);
    draw_header_button(buffer, layout.button, facts);
}

fn draw_header_status(buffer: &mut Buffer, layout: MobileHeader, facts: &MobileFacts<'_>) {
    let theme = facts.theme;
    let area = layout.status;
    if area.width == 0 {
        return;
    }
    let Some(space) = facts.workspace.spaces.get(facts.active_space) else {
        put_text(
            buffer,
            area.x,
            area.y,
            area.width,
            crate::i18n::text(" no workspace", " 无 space"),
            Style::default().fg(theme.text).bg(theme.panel_bg),
        );
        return;
    };
    let attention = aggregate_space(space, facts.board);
    let tab_status = format_tab_status(space, facts.active_tab);
    let tab_width = UnicodeWidthStr::width(tab_status.as_str())
        .saturating_add(1)
        .min(usize::from(area.width)) as u16;
    let name_width = area.width.saturating_sub(tab_width);
    let marker = status_icon(attention, facts.status_indicators);
    put_text(
        buffer,
        area.x,
        area.y,
        name_width.min(3),
        &format!(" {marker} "),
        Style::default()
            .fg(attention_color(theme, attention).unwrap_or(theme.overlay0))
            .bg(theme.panel_bg),
    );
    put_text(
        buffer,
        area.x.saturating_add(3),
        area.y,
        name_width.saturating_sub(3),
        &truncate_end(&space.label, usize::from(name_width.saturating_sub(4))),
        Style::default()
            .fg(theme.text)
            .bg(theme.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    put_text(
        buffer,
        area
            .x
            .saturating_add(area.width)
            .saturating_sub(tab_width)
            .saturating_add(1),
        area.y,
        tab_width.saturating_sub(1),
        &tab_status,
        Style::default().fg(theme.overlay1).bg(theme.panel_bg),
    );
    if area.height > 1 {
        draw_agent_summary(
            buffer,
            Rect {
                x: area.x,
                y: area.y + 1,
                width: area.width,
                height: 1,
            },
            facts,
        );
    }
}

/// 第二行的 agent 汇总。
fn draw_agent_summary(buffer: &mut Buffer, area: Rect, facts: &MobileFacts<'_>) {
    let theme = facts.theme;
    if area.width == 0 {
        return;
    }
    let counts = [
        (Attention::Blocked, 0usize),
        (Attention::Done, 0),
        (Attention::Working, 0),
        (Attention::Idle, 0),
    ]
    .map(|(attention, _)| (attention, count_agents(facts, attention)));
    let total = counts.iter().map(|(_, count)| count).sum::<usize>();
    let pending = counts[..3].iter().map(|(_, count)| count).sum::<usize>();
    if total == 0 {
        put_text(
            buffer,
            area.x,
            area.y,
            area.width,
            crate::i18n::text(" no agents", " 无 agent"),
            Style::default().fg(theme.overlay1).bg(theme.panel_bg),
        );
        return;
    }
    if pending == 0 {
        put_text(
            buffer,
            area.x,
            area.y,
            area.width,
            crate::i18n::text(" all idle", " 全部空闲"),
            Style::default().fg(theme.overlay1).bg(theme.panel_bg),
        );
        return;
    }

    let mut x = area.x.saturating_add(1);
    let right = area.x.saturating_add(area.width);
    let mut shown = 0usize;
    let mut omitted = false;
    for (attention, count) in counts {
        if count == 0 {
            continue;
        }
        let label = status_text(attention);
        let marker = match (facts.status_indicators, attention) {
            (StatusIndicatorStyle::Dots, Attention::Blocked) => Some("◉"),
            (StatusIndicatorStyle::Dots, Attention::Done) => Some("●"),
            (StatusIndicatorStyle::Dots, _) => None,
            (style, attention) => Some(status_icon(attention, style)),
        };
        let text = marker.map_or_else(
            || format!("{count} {label}"),
            |marker| format!("{marker} {count} {label}"),
        );
        let separator = if shown == 0 { "" } else { " · " };
        let needed = UnicodeWidthStr::width(separator) + UnicodeWidthStr::width(text.as_str());
        if usize::from(right.saturating_sub(x)) < needed {
            omitted = true;
            break;
        }
        if !separator.is_empty() {
            x = put_segment(
                buffer,
                x,
                area.y,
                right,
                separator,
                Style::default().fg(theme.overlay0).bg(theme.panel_bg),
            );
        }
        let color = if shown == 0 {
            attention_color(theme, attention).unwrap_or(theme.overlay1)
        } else {
            theme.overlay1
        };
        x = put_segment(
            buffer,
            x,
            area.y,
            right,
            &text,
            Style::default()
                .fg(color)
                .bg(theme.panel_bg)
                .add_modifier(if shown == 0 {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        );
        shown += 1;
    }
    if omitted && right.saturating_sub(x) >= 2 {
        put_text(
            buffer,
            x,
            area.y,
            2,
            " …",
            Style::default().fg(theme.overlay0).bg(theme.panel_bg),
        );
    }
}

fn draw_header_button(buffer: &mut Buffer, area: Rect, facts: &MobileFacts<'_>) {
    let theme = facts.theme;
    if area.width == 0 || area.height == 0 {
        return;
    }
    buffer.set_style(area, Style::default().bg(theme.surface0));
    for y in area.y..area.y.saturating_add(area.height) {
        put_text(
            buffer,
            area.x,
            y,
            1,
            "│",
            Style::default().fg(theme.surface_dim).bg(theme.surface0),
        );
    }
    let label = crate::i18n::text("switch", "切换");
    let label_width = UnicodeWidthStr::width(label) as u16;
    let label_y = if area.height > 1 { area.y + 1 } else { area.y };
    put_text(
        buffer,
        area.x
            .saturating_add(1)
            .saturating_add(area.width.saturating_sub(1 + label_width) / 2),
        label_y,
        area.width.saturating_sub(1),
        label,
        Style::default()
            .fg(theme.text)
            .bg(theme.surface0)
            .add_modifier(Modifier::BOLD),
    );
    if has_blocked_agent(facts) {
        put_text(
            buffer,
            area.x.saturating_add(area.width).saturating_sub(1),
            area.y,
            1,
            status_icon(Attention::Blocked, facts.status_indicators),
            Style::default().fg(theme.red).bg(theme.surface0),
        );
    }
}

/// 按登记和结构顺序构造 switcher 条目。
///
/// 前置条件：`content_width` 是条目区可用列数；`selected` 是当前选中目标。
pub fn items(
    facts: &MobileFacts<'_>,
    selected: Option<&NavEntry>,
    content_width: u16,
    endpoints: Option<(&[EndpointState], &ClientEndpointId)>,
    menu: global_menu::GlobalMenu,
) -> Vec<MobileItem> {
    let theme = facts.theme;
    let width = usize::from(content_width);
    let mut out = Vec::new();
    if let Some((entries, _)) = endpoints {
        let machines = entries
            .iter()
            .flat_map(|entry| entry.machine_rows(entries.len() > 1));
        for (index, row) in machines.enumerate() {
            if index == 0 {
                out.push(section("machines", theme));
            }
            let target = NavEntry::Machine(row.target);
            let background = entry_background(theme, selected == Some(&target), false);
            let (glyph, color) = endpoint_status_presentation(row.status, theme);
            let dim = if row.stale {
                Modifier::DIM
            } else {
                Modifier::empty()
            };
            let style = Style::default().bg(background).add_modifier(dim);
            out.push(MobileItem {
                lines: vec![
                    Line::from(vec![
                        Span::styled(format!("  {glyph} "), style.fg(color)),
                        Span::styled(
                            truncate_end(&row.label, width.saturating_sub(4)),
                            style.fg(theme.text).add_modifier(Modifier::BOLD),
                        ),
                    ]),
                    Line::from(Span::styled(
                        format!("    {}", row.status),
                        style.fg(theme.overlay0),
                    )),
                ],
                background,
                target: Some(target),
            });
        }
    }

    let focused_space = facts.workspace.spaces.get(facts.active_space);
    let focused_tab = focused_space.and_then(|space| space.tabs.get(facts.active_tab));
    let focus = focused_space.zip(focused_tab).map(|(space, tab)| (space.id.as_str(), tab.id.as_str()));
    let agents = aggregate_agent_rows(facts.workspace, facts.board, facts.agent_panel_sort, endpoints, focus);
    let view_label = active_agent_view(endpoints).map(|view| view.label());
    if !agents.is_empty() || view_label.is_some() {
        let title = view_label.map_or_else(|| "agents".into(), |label| format!("agents · {label}"));
        out.push(section(&title, theme));
        if agents.is_empty() {
            out.push(MobileItem {
                lines: vec![Line::from(Span::styled(
                    truncate_end(crate::i18n::text("  no matching agents", "  无匹配的 agent"), width),
                    Style::default().fg(theme.overlay0).bg(theme.panel_bg).add_modifier(Modifier::DIM),
                ))],
                background: theme.panel_bg,
                target: None,
            });
        }
        for row in agents {
            let target = row.target().map_or_else(
                || NavEntry::Agent {
                    space: row.space.id.clone(), tab: row.tab.id.clone(), pane: row.pane.to_owned(),
                },
                NavEntry::EndpointAgent,
            );
            let focused = row.current && focused_tab
                .is_some_and(|tab| std::ptr::eq(tab, row.tab) && tab.focus == row.pane);
            let background = entry_background(
                theme,
                selected == Some(&target),
                focused,
            );
            let attention = row.agent.attention();
            let mut detail = Vec::new();
            if let Some(tab_label) = row.tab_label() {
                detail.push(tab_label);
            }
            detail.push(status_text(attention));
            detail.push(row.agent.agent.map(agent_label).unwrap_or("agent"));
            let stale = row.stale();
            if let Some(entry) = row.endpoint.filter(|_| stale) {
                detail.push(entry.status());
            }
            let style = Style::default().bg(background).add_modifier(if stale { Modifier::DIM } else { Modifier::empty() });
            out.push(MobileItem {
                lines: vec![
                    Line::from(vec![
                        Span::styled("  ", style),
                        Span::styled(
                            status_icon(attention, facts.status_indicators),
                            style.fg(if stale { theme.overlay0 } else { attention_color(theme, attention).unwrap_or(theme.overlay0) }),
                        ),
                        Span::styled(" ", style),
                        Span::styled(
                            truncate_end(&row.space.label, width.saturating_sub(5)),
                            style.fg(if stale { theme.overlay0 } else { theme.text })
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]),
                    Line::from(Span::styled(
                        truncate_end(&format!("  {}", detail.join(" · ")), width),
                        style.fg(theme.overlay0),
                    )),
                ],
                background,
                target: Some(target),
            });
        }
    }

    out.push(section("spaces", theme));
    out.push(action(crate::i18n::text("  + new workspace", "  + 新建 workspace"), NavEntry::NewWorkspace, theme));
    if let Some((entries, active)) = endpoints.filter(|(entries, _)| !entries.is_empty()) {
        for entry in entries {
            let current = entry.id == *active;
            let workspace = if current {
                Some(facts.workspace)
            } else {
                entry.snapshot.as_ref().and_then(|snapshot| snapshot.workspace.as_ref())
            };
            if let Some(workspace) = workspace {
                out.extend(space_items(facts, workspace, Some(entry), current, selected, width));
            }
        }
    } else {
        out.extend(space_items(facts, facts.workspace, None, true, selected, width));
    }

    if let Some(space) = facts.workspace.spaces.get(facts.active_space) {
        out.push(section("tabs", theme));
        out.push(action(crate::i18n::text("  + new tab", "  + 新建 tab"), NavEntry::NewTab, theme));
        for (index, tab) in space.tabs.iter().enumerate() {
            let target = NavEntry::Tab {
                space: space.id.clone(),
                tab: tab.id.clone(),
            };
            let background =
                entry_background(theme, selected == Some(&target), index == facts.active_tab);
            let label = if tab.custom_label {
                format!("{} · {}", index + 1, tab.label)
            } else {
                format!("tab {}", tab.label)
            };
            out.push(MobileItem {
                lines: vec![Line::from(Span::styled(
                    truncate_end(&format!("  {label}"), width.saturating_sub(3)),
                    Style::default()
                        .fg(theme.text)
                        .bg(background)
                        .add_modifier(Modifier::BOLD),
                ))],
                background,
                target: Some(target),
            });
        }
    }

    out.push(section(crate::i18n::text("menu", "菜单"), theme));
    for item in menu.items() {
        let target = NavEntry::Menu(item.action);
        let background = entry_background(theme, selected == Some(&target), false);
        out.push(MobileItem {
            lines: vec![Line::from(Span::styled(
                format!("  {}", item.label),
                Style::default().fg(theme.overlay1).bg(background),
            ))],
            background,
            target: Some(target),
        });
    }
    out
}

fn space_items<'a>(
    facts: &'a MobileFacts<'a>,
    workspace: &'a Workspace,
    endpoint: Option<&'a EndpointState>,
    active_endpoint: bool,
    selected: Option<&'a NavEntry>,
    width: usize,
) -> impl Iterator<Item = MobileItem> + 'a {
    let theme = facts.theme;
    workspace
        .spaces
        .iter()
        .enumerate()
        .map(move |(index, space)| {
            let background_endpoint = endpoint.filter(|_| !active_endpoint);
            let target = background_endpoint.map_or_else(
                || NavEntry::Space(space.id.clone()),
                |entry| NavEntry::EndpointSpace {
                    endpoint: entry.id.clone(),
                    space: space.id.clone(),
                },
            );
            let current = active_endpoint && index == facts.active_space;
            let background = entry_background(
                theme,
                selected == Some(&target),
                current && (selected.is_none() || theme.surface0 != Color::Reset),
            );
            let board = background_endpoint.map_or(facts.board, |entry| &entry.agents);
            let attention = aggregate_space(space, board);
            let git = background_endpoint.map_or(facts.git, |entry| &entry.git);
            let branch = facts.git_enabled.then(|| git.space_facts(space))
                .flatten().and_then(|facts| facts.branch_or_sha()).unwrap_or("shell");
            let active_tab = if current { facts.active_tab } else { 0 };
            let stale = endpoint.filter(|entry| entry.connection().is_none());
            let label = endpoint.map_or_else(|| space.label.clone(), |entry| format!("{} · {}", entry.label, space.label));
            let mut detail = format!("  {branch} · {}", format_tab_status(space, active_tab));
            if let Some(entry) = stale {
                detail.push_str(" · ");
                detail.push_str(entry.status());
            }
            let dim = if stale.is_some() {
                Modifier::DIM
            } else {
                Modifier::empty()
            };
            let foreground = if stale.is_some() {
                theme.overlay0
            } else {
                theme.text
            };
            let status = if stale.is_some() {
                theme.overlay0
            } else {
                attention_color(theme, attention).unwrap_or(theme.overlay0)
            };
            let style = Style::default().bg(background).add_modifier(dim);
            MobileItem {
                lines: vec![
                    Line::from(vec![
                        Span::styled("  ", style.fg(theme.overlay0)),
                        Span::styled(
                            status_icon(attention, facts.status_indicators),
                            style.fg(status),
                        ),
                        Span::styled(" ", Style::default().bg(background)),
                        Span::styled(
                            truncate_end(&label, width.saturating_sub(5)),
                            style.fg(foreground).add_modifier(Modifier::BOLD),
                        ),
                    ]),
                    Line::from(Span::styled(
                        truncate_end(&detail, width),
                        style.fg(theme.overlay0),
                    )),
                ],
                background,
                target: Some(target),
            }
        })
}

/// 条目的底色：选中项取 `surface0`（为 `Reset` 时取 `active_row_bg`），
/// 当前所在项未选中时取 `surface_dim`，其余取 `panel_bg`。
fn entry_background(theme: &Palette, selected: bool, current: bool) -> Color {
    if selected {
        if theme.surface0 == Color::Reset {
            theme.active_row_bg
        } else {
            theme.surface0
        }
    } else if current {
        theme.surface_dim
    } else {
        theme.panel_bg
    }
}

fn section(label: &str, theme: &Palette) -> MobileItem {
    MobileItem {
        lines: vec![Line::from(Span::styled(
            format!(" {label} "),
            Style::default()
                .fg(theme.overlay1)
                .bg(theme.panel_bg)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        ))],
        background: theme.panel_bg,
        target: None,
    }
}

fn action(label: &str, target: NavEntry, theme: &Palette) -> MobileItem {
    MobileItem {
        lines: vec![Line::from(Span::styled(
            label.to_string(),
            Style::default()
                .fg(theme.accent)
                .bg(theme.panel_bg)
                .add_modifier(Modifier::BOLD),
        ))],
        background: theme.panel_bg,
        target: Some(target),
    }
}

/// switcher 的几何：头部、分隔线、条目区、每个可见条目的矩形与滚动上限。
///
/// 前置条件：`area` 是整屏矩形；`selected` 是当前选中目标，`reveal` 为真时
/// 把选中项夹进视口。
pub fn switcher_layout(
    area: Rect,
    items: &[MobileItem],
    scroll: usize,
    reveal: bool,
    selected: Option<&NavEntry>,
) -> MobileSwitcher {
    let mut layout = MobileSwitcher::default();
    if area.width == 0 || area.height == 0 {
        return layout;
    }
    if area.height <= 2 {
        layout.rule = Rect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: 1,
        };
        return layout;
    }
    let header_height = area.height.min(2);
    let close_width = MOBILE_BUTTON_WIDTH.min(area.width);
    layout.header = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: header_height,
    };
    layout.close = Rect {
        x: area.x + area.width.saturating_sub(close_width),
        y: area.y,
        width: close_width,
        height: header_height,
    };
    layout.rule = Rect {
        x: area.x,
        y: area.y + header_height,
        width: area.width,
        height: 1,
    };
    layout.viewport = Rect {
        x: area.x,
        y: area.y + header_height + 1,
        width: area.width,
        height: area.height.saturating_sub(header_height + 1),
    };
    if layout.viewport.height == 0 {
        return layout;
    }

    let total_rows = items.iter().map(|item| item.lines.len()).sum::<usize>();
    let max_scroll = total_rows.saturating_sub(usize::from(layout.viewport.height));
    let mut scroll = scroll.min(max_scroll);
    if reveal && let Some(selected) = selected {
        let mut start = 0usize;
        for item in items {
            let end = start.saturating_add(item.lines.len());
            if item.target.as_ref() == Some(selected) {
                if start < scroll {
                    scroll = start;
                } else if end > scroll.saturating_add(usize::from(layout.viewport.height)) {
                    scroll = end
                        .saturating_sub(usize::from(layout.viewport.height))
                        .min(max_scroll);
                }
                break;
            }
            start = end;
        }
    }
    layout.max_scroll = max_scroll;
    layout.scroll = scroll;
    layout.total_rows = total_rows;

    let content_x = layout.viewport.x.saturating_add(1);
    let content_width = layout.viewport.width.saturating_sub(1);
    let viewport_start = scroll;
    let viewport_end = scroll.saturating_add(usize::from(layout.viewport.height));
    let mut row = 0usize;
    for item in items {
        let start = row;
        let end = start.saturating_add(item.lines.len());
        let visible_start = start.max(viewport_start);
        let visible_end = end.min(viewport_end);
        if visible_start < visible_end && content_width > 0 {
            let y = layout
                .viewport
                .y
                .saturating_add(u16::try_from(visible_start - viewport_start).unwrap_or(u16::MAX));
            let height = u16::try_from(visible_end - visible_start).unwrap_or(u16::MAX);
            if let Some(target) = item.target.clone() {
                layout.targets.push((
                    Rect {
                        x: content_x,
                        y,
                        width: content_width,
                        height,
                    },
                    target,
                ));
            }
        }
        row = end;
    }
    layout
}

/// 绘制 switcher：头部 ` switch` 与关闭按钮、整行分隔线、条目区与滚动条。
pub fn draw_switcher(
    buffer: &mut Buffer,
    screen: Rect,
    layout: &MobileSwitcher,
    items: &[MobileItem],
    theme: &Palette,
) {
    if screen.width == 0 || screen.height == 0 {
        return;
    }
    Clear.render(screen, buffer);
    buffer.set_style(screen, Style::default().bg(theme.panel_bg));
    if layout.rule.width == 0 {
        return;
    }
    if layout.header.height == 0 {
        put_text(
            buffer,
            layout.rule.x,
            layout.rule.y,
            layout.rule.width,
            &"─".repeat(usize::from(layout.rule.width)),
            Style::default()
                .fg(theme.surface_dim)
                .bg(theme.panel_bg),
        );
        return;
    }
    put_text(
        buffer,
        layout.header.x,
        layout.header.y,
        layout.close.x.saturating_sub(layout.header.x),
        " switch",
        Style::default()
            .fg(theme.text)
            .bg(theme.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    draw_close_button(buffer, layout.close, theme);
    put_text(
        buffer,
        layout.rule.x,
        layout.rule.y,
        layout.rule.width,
        &"─".repeat(usize::from(layout.rule.width)),
        Style::default()
            .fg(theme.surface_dim)
            .bg(theme.panel_bg),
    );
    if layout.viewport.height == 0 || layout.total_rows == 0 {
        return;
    }

    let viewport = layout.viewport;
    let content_x = viewport.x.saturating_add(1);
    let content_width = viewport.width.saturating_sub(1);
    if layout.max_scroll > 0 {
        draw_left_scrollbar(buffer, layout, theme);
    }
    if content_width == 0 {
        return;
    }
    let viewport_start = layout.scroll;
    let viewport_end = viewport_start.saturating_add(usize::from(viewport.height));
    let mut row = 0usize;
    for item in items {
        let start = row;
        let end = start.saturating_add(item.lines.len());
        let visible_start = start.max(viewport_start);
        let visible_end = end.min(viewport_end);
        if visible_start < visible_end {
            let y = viewport
                .y
                .saturating_add(u16::try_from(visible_start - viewport_start).unwrap_or(u16::MAX));
            let height = u16::try_from(visible_end - visible_start).unwrap_or(u16::MAX);
            buffer.set_style(
                Rect {
                    x: content_x,
                    y,
                    width: content_width,
                    height,
                },
                Style::default().bg(item.background),
            );
            for line_row in visible_start..visible_end {
                let line = item.lines[line_row - start].clone();
                let row_y = viewport.y
                    .saturating_add(u16::try_from(line_row - viewport_start).unwrap_or(u16::MAX));
                draw_line(buffer, content_x, row_y, content_width, line);
            }
        }
        row = end;
    }
}

fn draw_close_button(buffer: &mut Buffer, area: Rect, theme: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    buffer.set_style(area, Style::default().bg(theme.surface0));
    for y in area.y..area.y.saturating_add(area.height) {
        put_text(
            buffer,
            area.x,
            y,
            1,
            "│",
            Style::default().fg(theme.surface_dim).bg(theme.surface0),
        );
    }
    let label = crate::i18n::text("close", "关闭");
    let label_width = UnicodeWidthStr::width(label) as u16;
    put_text(
        buffer,
        area
            .x
            .saturating_add(1)
            .saturating_add(area.width.saturating_sub(1 + label_width) / 2),
        area.y,
        area.width.saturating_sub(1),
        label,
        Style::default()
            .fg(theme.overlay1)
            .bg(theme.surface0)
            .add_modifier(Modifier::BOLD),
    );
    if area.height > 1 {
        put_text(
            buffer,
            area.x.saturating_add(area.width / 2),
            area.y + 1,
            1,
            "×",
            Style::default()
                .fg(theme.text)
                .bg(theme.surface0)
                .add_modifier(Modifier::BOLD),
        );
    }
}

fn draw_left_scrollbar(buffer: &mut Buffer, layout: &MobileSwitcher, theme: &Palette) {
    let viewport = layout.viewport;
    let track = Rect {
        x: viewport.x,
        y: viewport.y,
        width: 1,
        height: viewport.height,
    };
    for y in track.y..track.y.saturating_add(track.height) {
        put_text(
            buffer,
            track.x,
            y,
            1,
            "│",
            Style::default()
                .fg(theme.surface_dim)
                .bg(theme.panel_bg),
        );
    }
    let metrics = Metrics {
        offset: layout.scroll,
        max_offset: layout.max_scroll,
        viewport_rows: viewport.height,
    };
    if let Some(thumb) = scrollbar::thumb(
        crate::workspace::model::Rect {
            x: track.x,
            y: track.y,
            w: track.width,
            h: track.height,
        },
        metrics,
    ) {
        for y in thumb.y..thumb.y.saturating_add(thumb.h) {
            put_text(
                buffer,
                thumb.x,
                y,
                1,
                "▌",
                Style::default().fg(theme.accent).bg(theme.panel_bg),
            );
        }
    }
}

fn draw_line(buffer: &mut Buffer, x: u16, y: u16, width: u16, line: Line<'static>) {
    let mut cursor = x;
    let right = x.saturating_add(width);
    for span in line.spans {
        if cursor >= right {
            break;
        }
        cursor = put_segment(buffer, cursor, y, right, &span.content, span.style);
    }
}

fn put_text(buffer: &mut Buffer, x: u16, y: u16, width: u16, text: &str, style: Style) {
    if width == 0 {
        return;
    }
    buffer.set_stringn(x, y, text, usize::from(width), style);
}

/// 从 `x` 开始写一段文本，返回写入后的下一个空列。
fn put_segment(
    buffer: &mut Buffer,
    x: u16,
    y: u16,
    right: u16,
    text: &str,
    style: Style,
) -> u16 {
    if x >= right {
        return x;
    }
    let available = usize::from(right - x);
    let width = UnicodeWidthStr::width(text).min(available);
    buffer.set_stringn(x, y, text, width, style);
    x.saturating_add(width as u16)
}

fn count_agents(facts: &MobileFacts<'_>, attention: Attention) -> usize {
    facts
        .board
        .panes()
        .filter(|(_, entry)| entry.agent.is_some() && entry.attention() == attention)
        .count()
}

fn has_blocked_agent(facts: &MobileFacts<'_>) -> bool {
    facts
        .board
        .panes()
        .any(|(_, entry)| entry.agent.is_some() && entry.attention() == Attention::Blocked)
}

fn aggregate_space(space: &crate::workspace::model::Space, board: &AgentBoard) -> Attention {
    let mut panes = Vec::new();
    for tab in &space.tabs {
        tab.tree.panes(&mut panes);
    }
    board.aggregate(panes.iter().map(|(pane, _)| *pane))
}

