//! 侧栏渲染：两段几何、行组成、token 取值与宽度分配。
//! 区段分隔与滚动规则参考 herdr 的 ui/sidebar.rs 和 client/shell/scroll.rs（Apache-2.0）。

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use hc_proto::terminal::Terminal as TerminalRecord;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::agent::board::{AgentBoard, Attention};
use crate::agent::aggregate::{active_agent_view, aggregate_agent_rows};
use crate::config::sidebar::{
    SidebarCondition, SidebarConfig, SidebarRow, SidebarRule, SidebarToken, SidebarTokenKind,
    SidebarTokenStyle, default_grouped_agent_rows,
};
use crate::endpoint::{ActivateEndpoint, ClientEndpointId, EndpointState, MachineRow, MachineTarget};
use crate::git::board::GitBoard;
use crate::git::probe::{RepoFacts, machine_of};
use crate::render::chrome::{
    attention_color, attention_label, endpoint_status_presentation, status_icon,
};
use crate::render::hits::{Hits, MachineHit, SidebarViewport};
use crate::render::layout::from_ratatui;
use crate::render::scrollbar::{self, Metrics};
use crate::render::theme::Palette;
use crate::workspace::model::Workspace;
use crate::worktree::model::{WorktreeGroup, WorktreeSpaceMembership};
use hertc_agent::{Agent, agent_label};

/// 侧栏绘制所需的只读快照。
pub struct SidebarFacts<'a> {
    /// 全部 space 与 tab 的结构。
    pub workspace: &'a Workspace,
    /// 当前 space 的下标。
    pub active_space: usize,
    /// agent 检测结果板。
    pub board: &'a AgentBoard,
    /// git 事实板。
    pub git: &'a GitBoard,
    /// `[ui] git` 开关。
    pub git_enabled: bool,
    /// 取 git 事实用的当前时间。
    pub now: Instant,
    /// 终端地址到终端记录的归约快照。
    pub records: &'a BTreeMap<String, TerminalRecord>,
    /// 主题。
    pub theme: &'a Palette,
    /// 侧栏配置。
    pub config: &'a SidebarConfig,
    /// 导航模式选中的 space 标识；不在导航模式时为 `None`。
    pub navigate_selected: Option<&'a str>,
    /// footer `menu` 是否带注意力点：有可用更新时为 `true`。
    pub menu_attention: bool,
    /// 状态图标档位（`ui.status_indicators`）。
    pub status_indicators: crate::config::StatusIndicatorStyle,
    /// agent 面板的排序方式（`ui.agent_panel_sort`）。
    pub agent_panel_sort: crate::config::AgentPanelSort,
}

/// 两段的行文本。
#[derive(Debug, Default)]
pub struct SidebarRows {
    /// space 区。
    pub spaces: Vec<Line<'static>>,
    /// agent 区。
    pub agents: Vec<Line<'static>>,
}

/// 侧栏两段、分隔线与 footer 的矩形；分隔线与 footer 只在高度够时存在。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarSections {
    /// space 区，含标题行与 footer 那一行。
    pub spaces: Rect,
    /// agent 区，含分隔线那一行。
    pub agents: Rect,
    /// 两段之间的分隔线。
    pub divider: Option<Rect>,
    /// space 区最后一行：左侧 `new`、右侧 `menu`。
    pub footer: Option<Rect>,
    /// 右下角的收起把手 `«`。
    pub toggle: Option<Rect>,
}

impl SidebarSections {
    /// space 区标题行（` spaces`）。
    pub fn spaces_header(&self) -> Rect {
        Rect::new(
            self.spaces.x,
            self.spaces.y,
            self.spaces.width,
            SPACES_HEADER_ROWS.min(self.spaces.height),
        )
    }

    /// space 区里可放行组的矩形：标题行之后、footer 之前。
    pub fn spaces_body(&self) -> Rect {
        let reserved = SPACES_HEADER_ROWS + u16::from(self.footer.is_some());
        Rect::new(
            self.spaces.x,
            self.spaces.y.saturating_add(SPACES_HEADER_ROWS),
            self.spaces.width,
            self.spaces.height.saturating_sub(reserved),
        )
    }

    /// agent 区标题行（` agents` 与右侧排序词），在分隔线之下。
    pub fn agents_header(&self) -> Rect {
        Rect::new(
            self.agents.x,
            self.agents.y.saturating_add(1),
            self.agents.width,
            self.agents.height.saturating_sub(1).min(1),
        )
    }

    /// agent 区里可放行组的矩形：分隔线、标题与空行之后。
    pub fn agents_body(&self) -> Rect {
        Rect::new(
            self.agents.x,
            self.agents.y.saturating_add(AGENT_HEADER_ROWS),
            self.agents.width,
            self.agents.height.saturating_sub(AGENT_HEADER_ROWS),
        )
    }

    /// footer 里 `new` 的矩形。
    pub fn new_button(&self) -> Option<Rect> {
        let footer = self.footer?;
        Some(Rect::new(
            footer.x,
            footer.y,
            NEW_BUTTON_WIDTH.min(footer.width),
            footer.height,
        ))
    }

    /// footer 里 `menu` 的矩形。
    pub fn menu_button(&self) -> Option<Rect> {
        let footer = self.footer?;
        let new = self.new_button()?;
        let width = MENU_BUTTON_WIDTH.min(footer.width);
        let menu = Rect::new(
            footer.x + footer.width.saturating_sub(width),
            footer.y,
            width,
            footer.height,
        );
        (menu.x >= new.right()).then_some(menu)
    }
}

/// space 区标题占的行数（` spaces` 与一个空行）。
pub const SPACES_HEADER_ROWS: u16 = 2;
/// agent 区标题占的行数（分隔线、` agents` 与一个空行）。
pub const AGENT_HEADER_ROWS: u16 = 3;
/// footer 里 `new` 的列宽。
pub const NEW_BUTTON_WIDTH: u16 = 5;
/// footer 里 `menu` 的列宽。
pub const MENU_BUTTON_WIDTH: u16 = 6;
/// 侧栏两区的初始分隔比例。
pub const DEFAULT_SECTION_SPLIT: f32 = 0.5;

/// 侧栏两段之一。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarRegion {
    /// space 区。
    Spaces,
    /// agent 区。
    Agents,
}

/// `agents` 区按 `(endpoint, space)` 一层分组的稳定键。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct AgentGroupKey {
    pub endpoint: Option<ClientEndpointId>,
    pub space: String,
}

/// 两区的滚动位置，以各自首个可见行组为准。
#[derive(Debug, Default)]
pub struct Scroll {
    spaces: usize,
    agents: usize,
    focused_space: Option<(Option<ClientEndpointId>, String)>,
    collapsed_endpoints: BTreeSet<ClientEndpointId>,
    collapsed_worktrees: BTreeSet<(Option<ClientEndpointId>, WorktreeGroup)>,
    agent_groups_initialized: bool,
    agent_focus_group: Option<AgentGroupKey>,
    agent_focus_pane: Option<(Option<ClientEndpointId>, String)>,
    expanded_agent_groups: BTreeSet<AgentGroupKey>,
}

impl Scroll {
    /// 读取或设置指定区段的滚动位置。
    pub fn offset(&mut self, region: SidebarRegion) -> &mut usize {
        match region {
            SidebarRegion::Spaces => &mut self.spaces,
            SidebarRegion::Agents => &mut self.agents,
        }
    }

    pub fn toggle_endpoint(&mut self, endpoint: ClientEndpointId) {
        if !self.collapsed_endpoints.remove(&endpoint) {
            self.collapsed_endpoints.insert(endpoint);
        }
    }

    pub fn worktree_collapsed(&self, endpoint: Option<ClientEndpointId>, group: WorktreeGroup) -> bool {
        self.collapsed_worktrees.contains(&(endpoint, group))
    }

    pub fn toggle_worktree(&mut self, endpoint: Option<ClientEndpointId>, group: WorktreeGroup) {
        let key = (endpoint, group);
        if !self.collapsed_worktrees.remove(&key) {
            self.collapsed_worktrees.insert(key);
        }
    }

    /// 反转指定 `(endpoint, space)` 分组的展开态，不改变已追踪的活动 `space`。
    pub fn toggle_agent_group(&mut self, key: AgentGroupKey) {
        if !self.expanded_agent_groups.remove(&key) {
            self.expanded_agent_groups.insert(key);
        }
    }

    /// 查询指定 `(endpoint, space)` 分组当前是否展开。
    pub fn agent_group_expanded(&self, key: &AgentGroupKey) -> bool {
        self.expanded_agent_groups.contains(key)
    }

    /// 退出分组视图时清空运行期初始化标记，切回 `grouped` 时重新收敛到当前活动 `space`。
    fn reset_agent_groups(&mut self) {
        self.agent_groups_initialized = false;
        self.agent_focus_group = None;
        self.agent_focus_pane = None;
        self.expanded_agent_groups.clear();
    }
}

/// 按初始分隔比例切出两段。
pub fn sections(area: Rect) -> SidebarSections {
    split_sections(area, DEFAULT_SECTION_SPLIT)
}

/// 按高度和分隔比例切出两段。agent 区包含分隔线，最后一列是内容区分界列。
fn split_sections(area: Rect, split_ratio: f32) -> SidebarSections {
    let width = area.width.saturating_sub(1);
    let height = area.height;
    let content = Rect::new(area.x, area.y, width, height);
    let toggle = (area.width > 1 && height > 0).then(|| {
        Rect::new(
            area.x + area.width.saturating_sub(2),
            area.y + height - 1,
            1,
            1,
        )
    });
    if height == 0 || width == 0 {
        return SidebarSections {
            spaces: Rect::new(area.x, area.y, width, 0),
            agents: Rect::new(area.x, area.y, width, 0),
            divider: None,
            footer: None,
            toggle: None,
        };
    }
    if height < 6 {
        let spaces_height = height.div_ceil(2);
        return SidebarSections {
            spaces: Rect::new(area.x, area.y, width, spaces_height),
            agents: Rect::new(
                area.x,
                area.y + spaces_height,
                width,
                height - spaces_height,
            ),
            divider: None,
            footer: footer_rect(content, spaces_height),
            toggle,
        };
    }
    let split = (f32::from(height) * split_ratio.clamp(0.1, 0.9)).round() as u16;
    let spaces_height = split.clamp(3, height - 3);
    SidebarSections {
        spaces: Rect::new(area.x, area.y, width, spaces_height),
        agents: Rect::new(
            area.x,
            area.y + spaces_height,
            width,
            height - spaces_height,
        ),
        divider: Some(Rect::new(area.x, area.y + spaces_height, width, 1)),
        footer: footer_rect(content, spaces_height),
        toggle,
    }
}

/// space 区最后一行。
fn footer_rect(area: Rect, spaces_height: u16) -> Option<Rect> {
    (spaces_height > 0).then(|| Rect::new(area.x, area.y + spaces_height - 1, area.width, 1))
}

/// 侧栏与内容区之间的分界列。
///
/// 前置条件：`area` 是侧栏占用的矩形；宽度为零时返回空矩形。
pub fn divider_column(area: Rect) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    Rect::new(area.x + area.width - 1, area.y, 1, area.height)
}

/// 两段在给定宽度下的行文本；agent 区不标记焦点。
pub fn rows(facts: &SidebarFacts<'_>, width: u16) -> SidebarRows {
    SidebarRows {
        spaces: section_lines(facts, SidebarRegion::Spaces, usize::MAX, width),
        agents: section_lines(facts, SidebarRegion::Agents, usize::MAX, width),
    }
}

/// 一个区段在给定宽度下的行文本与 token 样式。
pub fn section_lines(
    facts: &SidebarFacts<'_>,
    region: SidebarRegion,
    active_tab: usize,
    width: u16,
) -> Vec<Line<'static>> {
    match region {
        SidebarRegion::Spaces => group_lines(
            &build_space_groups(facts),
            facts.config.spaces.row_gap,
            Some(usize::from(width)),
            facts.theme,
        ),
        SidebarRegion::Agents => group_lines(
            &build_agent_groups(facts, Some(active_tab), None),
            facts.config.agents.row_gap,
            Some(usize::from(width)),
            facts.theme,
        ),
    }
}

/// 绘制 compact sidebar 的编号、状态与展开按钮，保留展开时的滚动位置。
pub fn render_collapsed(
    frame: &mut Frame,
    area: Rect,
    facts: &SidebarFacts<'_>,
    active_tab: usize,
    scroll: &mut Scroll,
    endpoints: Option<(&[EndpointState], &ClientEndpointId)>,
) -> Hits {
    fill_background(frame.buffer_mut(), area, facts.theme);
    draw_separator(frame, divider_column(area), facts.theme);
    let width = area.width.saturating_sub(1);
    if width == 0 {
        return Hits {
            sidebar: Some(from_ratatui(area)),
            ..Hits::default()
        };
    }
    let spaces_height = if area.height < 7 {
        area.height
    } else {
        area.height.div_ceil(2)
    };
    let agents_y = area.y + spaces_height + u16::from(area.height >= 7);
    let agents_height = area.bottom().saturating_sub(agents_y).saturating_sub(1);
    let mut hits = Hits {
        sidebar: Some(from_ratatui(area)),
        ..Hits::default()
    };
    hits.sidebar_spaces_viewport = Some(render_space_rows(
        frame, Rect::new(area.x, area.y, width, spaces_height), facts, scroll, endpoints, true, &mut hits,
    ));
    let agents = build_agent_groups(facts, Some(active_tab), endpoints);
    for (index, group) in agents.into_iter().take(usize::from(agents_height)).enumerate() {
        let rect = Rect::new(area.x, agents_y + index as u16, width, 1);
        draw_compact_group(frame.buffer_mut(), rect, facts, &group, index + 1, group.stale, false);
        agent_hit(&mut hits, rect, &group);
    }
    if area.height >= 7 {
        frame.buffer_mut().set_stringn(
            area.x,
            agents_y - 1,
            "─".repeat(usize::from(width)),
            usize::from(width),
            Style::default().fg(facts.theme.surface_dim),
        );
    }
    let toggle = Rect::new(area.x + width / 2, area.bottom() - 1, 1, 1);
    frame.buffer_mut().set_stringn(
        toggle.x,
        toggle.y,
        "»",
        1,
        Style::default().fg(facts.theme.overlay0),
    );
    hits.sidebar_toggle = Some(from_ratatui(toggle));
    hits
}

fn selection_background(theme: &Palette) -> Color {
    if theme.selection_bg == Color::Reset {
        theme.active_row_bg
    } else {
        theme.selection_bg
    }
}

fn active_background(facts: &SidebarFacts<'_>) -> Color {
    if facts.navigate_selected.is_some() && facts.theme.selection_bg == Color::Reset {
        facts.theme.sidebar_bg
    } else {
        facts.theme.active_row_bg
    }
}

/// 把两段与分隔线画进 `area`，各自裁剪和校正滚动位置。
///
/// 整块先铺 `sidebar_bg`（`Reset` 时保留外层终端底色），再画分隔线、
/// 焦点行底色与两段文本，返回本帧画出的行组与控件矩形。
pub fn render(
    frame: &mut Frame,
    area: Rect,
    facts: &SidebarFacts<'_>,
    active_tab: usize,
    split_ratio: f32,
    scroll: &mut Scroll,
    endpoints: Option<(&[EndpointState], &ClientEndpointId)>,
) -> Hits {
    if area.is_empty() {
        return Hits::default();
    }
    fill_background(frame.buffer_mut(), area, facts.theme);
    let separator = divider_column(area);
    draw_separator(frame, separator, facts.theme);
    let sections = split_sections(area, split_ratio);
    let header_style = Style::default()
        .fg(facts.theme.overlay0)
        .add_modifier(Modifier::BOLD);
    frame.buffer_mut().set_stringn(
        sections.spaces.x,
        sections.spaces.y,
        if endpoints.is_some_and(|(entries, _)| entries.len() > 1) { " machines" } else { " spaces" },
        usize::from(sections.spaces.width),
        header_style,
    );

    if !sections.agents.is_empty() {
        let divider = Rect::new(
            sections.agents.x,
            sections.agents.y,
            sections.agents.width,
            1,
        );
        let text = "─".repeat(usize::from(divider.width));
        frame.buffer_mut().set_stringn(
            divider.x,
            divider.y,
            text,
            usize::from(divider.width),
            Style::default().fg(facts.theme.surface_dim),
        );
    }
    let view_label = active_agent_view(endpoints).map(|view| view.label());
    let mut agent_sort_toggle = None;
    if sections.agents_header().height > 0 {
        frame.buffer_mut().set_stringn(
            sections.agents.x,
            sections.agents.y.saturating_add(1),
            " agents",
            usize::from(sections.agents.width),
            header_style,
        );
        let sort = view_label.unwrap_or(match facts.agent_panel_sort {
            crate::config::AgentPanelSort::Spaces => crate::i18n::text("grouped", "分组"),
            crate::config::AgentPanelSort::Priority => crate::i18n::text("priority", "优先级"),
        });
        let width = UnicodeWidthStr::width(sort) as u16;
        if width <= sections.agents.width || view_label.is_some() {
            let width = width.min(sections.agents.width);
            let x = sections.agents.right() - width;
            let y = sections.agents.y.saturating_add(1);
            frame.buffer_mut().set_stringn(
                x,
                y,
                sort,
                usize::from(width),
                if view_label.is_some() {
                    header_style.fg(facts.theme.accent)
                } else {
                    header_style
                },
            );
            if view_label.is_none() {
                agent_sort_toggle = Some(from_ratatui(Rect::new(x, y, width, 1)));
            }
        }
    }
    let new = sections.new_button();
    let menu = sections.menu_button();
    draw_footer(frame, new, menu, facts.theme, facts.menu_attention);
    let mut hits = Hits {
        sidebar: Some(from_ratatui(area)),
        agent_sort_toggle,
        sidebar_divider: Some(from_ratatui(separator)),
        sidebar_splitter: sections.divider.map(from_ratatui),
        sidebar_toggle: sections.toggle.map(from_ratatui),
        sidebar_new: new.map(from_ratatui),
        sidebar_menu: menu.map(from_ratatui),
        ..Hits::default()
    };
    let (agents_body, icons) = crate::extensions::layout(sections.agents_body(), sections.toggle);
    hits.sidebar_icons = icons;
    hits.sidebar_agents_viewport = Some(if agent_grouping_active(facts, endpoints) {
        let groups = build_agent_space_groups(facts, Some(active_tab), endpoints);
        if view_label.is_some() && groups.is_empty() && !agents_body.is_empty() {
            draw_no_matching_agents(frame, agents_body, facts.theme);
        }
        render_grouped_agent_rows(
            frame,
            agents_body,
            facts,
            active_tab,
            groups,
            scroll,
            endpoints,
            &mut hits,
        )
    } else {
        scroll.reset_agent_groups();
        let agent_groups = build_agent_groups(facts, Some(active_tab), endpoints);
        if view_label.is_some() && agent_groups.is_empty() && !agents_body.is_empty() {
            draw_no_matching_agents(frame, agents_body, facts.theme);
        }
        render_agent_groups(
            frame,
            agents_body,
            facts.config.agents.row_gap,
            agent_groups,
            &mut scroll.agents,
            facts.theme,
            &mut hits,
        )
    });
    hits.sidebar_spaces_viewport = Some(render_space_rows(
        frame,
        sections.spaces_body(),
        facts,
        scroll,
        endpoints,
        false,
        &mut hits,
    ));
    // 低高度下列表可以占用底行，收起按钮的绘制优先级与命中优先级一致。
    draw_toggle(frame, &sections, facts.theme);
    hits
}

enum SpaceRow<'a> {
    Machine {
        row: MachineRow<'a>,
        number: usize,
        collapsed: bool,
    },
    Space {
        group: RowGroup,
        endpoint: Option<&'a EndpointState>,
        current: bool,
        number: usize,
        parent: Option<(WorktreeGroup, bool)>,
        child: Option<bool>,
    },
}

fn render_space_rows(
    frame: &mut Frame,
    area: Rect,
    facts: &SidebarFacts<'_>,
    scroll: &mut Scroll,
    endpoints: Option<(&[EndpointState], &ClientEndpointId)>,
    compact: bool,
    hits: &mut Hits,
) -> SidebarViewport {
    let mut rows = Vec::new();
    let federated = endpoints.is_some_and(|(entries, _)| entries.len() > 1);
    let focus = facts
        .workspace
        .spaces
        .get(facts.active_space)
        .map(|space| (endpoints.map(|(_, id)| id.clone()), space.id.clone()));
    let reveal = !area.is_empty() && scroll.focused_space != focus;
    if !area.is_empty() {
        scroll.focused_space = focus;
    }
    if let Some((entries, active)) = endpoints.filter(|(entries, _)| !entries.is_empty()) {
        for (index, entry) in entries.iter().enumerate() {
            let current = entry.id == *active;
            let collapsed = scroll.collapsed_endpoints.contains(&entry.id);
            rows.extend(entry.machine_rows(federated).filter_map(|row| {
                (!collapsed || matches!(row.target, MachineTarget::Endpoint(_))).then_some(
                    SpaceRow::Machine {
                        row,
                        number: index + 1,
                        collapsed,
                    },
                )
            }));
            if collapsed {
                continue;
            }
            let workspace = if current {
                Some(facts.workspace)
            } else {
                entry
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.workspace.as_ref())
            };
            if let Some(workspace) = workspace {
                rows.extend(space_rows(facts, workspace, current, Some(entry), scroll, hits));
            }
        }
    } else {
        rows.extend(space_rows(facts, facts.workspace, true, None, scroll, hits));
    }
    let reveal = if reveal {
        rows.iter()
            .position(|row| matches!(row, SpaceRow::Space { group, .. } if group.focused))
    } else {
        None
    };
    let heights: Vec<_> = rows.iter().enumerate().map(|(index, row)| {
        let SpaceRow::Space { group, endpoint, .. } = row else { return (1, 0) };
        if compact {
            return (1, 0);
        }
        let adjacent = matches!(rows.get(index + 1), Some(SpaceRow::Space { endpoint: next, child: None, .. })
            if endpoint.map(|entry| &entry.id) == next.map(|entry| &entry.id));
        let height = group.rows.len().min(usize::from(area.height)) as u16;
        (height, u16::from(adjacent) * facts.config.spaces.row_gap)
    }).collect();
    let (visible, viewport) = group_window(area, &heights, &mut scroll.spaces, reveal);
    for (rect, index) in visible {
        match &rows[index] {
            SpaceRow::Machine {
                row,
                number,
                collapsed,
            } => {
                hits.sidebar_machines.push(draw_machine(
                    frame.buffer_mut(),
                    rect,
                    row,
                    *number,
                    *collapsed,
                    compact,
                    facts.theme,
                ));
            }
            SpaceRow::Space {
                group,
                endpoint,
                current,
                number,
                parent,
                child,
            } => {
                let stale = endpoint.is_some_and(|entry| entry.connection().is_none());
                let selected = *current && facts.navigate_selected == Some(group.key.as_str());
                if compact {
                    draw_compact_group(
                        frame.buffer_mut(),
                        rect,
                        facts,
                        group,
                        *number,
                        stale,
                        selected,
                    );
                } else {
                    let indent = usize::from(federated) * 2;
                    let lines = group
                        .rows
                        .iter()
                        .enumerate()
                        .map(|(row, tokens)| {
                            let prefix = match (child, row) {
                                (Some(true), 0) => "   └─ ",
                                (Some(false), 0) => "   ├─ ",
                                (Some(false), _) => "   │    ",
                                (Some(true), _) => "        ",
                                (None, 0) => " ",
                                (None, _) => "   ",
                            };
                            let pad = indent + UnicodeWidthStr::width(prefix);
                            let mut line = compose_line(
                                tokens,
                                Some(usize::from(rect.width.saturating_sub(u16::from(row == 0 && parent.is_some())))),
                                facts.theme,
                                pad,
                            );
                            if child.is_some() {
                                line.spans[0] = Span::styled(
                                    format!("{}{prefix}", " ".repeat(indent)),
                                    Style::default().fg(facts.theme.overlay0),
                                );
                            }
                            if stale {
                                for span in &mut line.spans {
                                    span.style = span
                                        .style
                                        .fg(facts.theme.overlay0)
                                        .add_modifier(Modifier::DIM);
                                }
                            }
                            line
                        })
                        .collect::<Vec<_>>();
                    frame.render_widget(Paragraph::new(lines), rect);
                    if selected || group.focused {
                        let bg = if selected {
                            selection_background(facts.theme)
                        } else {
                            active_background(facts)
                        };
                        frame.buffer_mut().set_style(rect, Style::default().bg(bg));
                    }
                }
                if let Some((group, collapsed)) = parent {
                    let toggle = Rect::new(rect.right().saturating_sub(1), rect.y, 1, 1);
                    frame.buffer_mut().set_stringn(
                        toggle.x, toggle.y, if *collapsed { "▸" } else { "▾" },
                        1, Style::default().fg(facts.theme.accent),
                    );
                    hits.sidebar_worktree_groups.push((
                        from_ratatui(toggle), endpoint.map(|entry| entry.id.clone()), group.clone(),
                    ));
                }
                if let Some(entry) = endpoint.filter(|_| !current) {
                    hits.sidebar_endpoint_spaces.push((
                        from_ratatui(rect),
                        entry.id.clone(),
                        group.key.clone(),
                    ));
                } else {
                    hits.sidebar_spaces
                        .push((from_ratatui(rect), group.key.clone()));
                }
            }
        }
    }
    draw_group_scrollbar(frame, &viewport, facts.theme);
    viewport
}

/// 侧栏和右键菜单共用同一份 checkout 归属。
pub fn worktree_membership(space: &crate::workspace::model::Space, git: &GitBoard) -> Option<WorktreeSpaceMembership> {
    space.worktree.clone().or_else(|| {
        if let Some(facts) = git.space_facts(space) {
            return Some(WorktreeSpaceMembership::from_facts(facts, git.space_place(space)?.machine));
        }
        let (place, facts) = git.worktree_facts(&space.id)?;
        Some(WorktreeSpaceMembership::from_facts(facts, place.machine.clone()))
    })
}

fn space_rows<'a>(
    facts: &SidebarFacts<'_>,
    workspace: &Workspace,
    current: bool,
    endpoint: Option<&'a EndpointState>,
    scroll: &Scroll,
    hits: &mut Hits,
) -> Vec<SpaceRow<'a>> {
    let git = endpoint.map_or(facts.git, |entry| &entry.git);
    let memberships: Vec<_> = workspace.spaces.iter()
        .map(|space| worktree_membership(space, git)).collect();
    let mut groups = BTreeMap::<WorktreeGroup, (Vec<usize>, Vec<usize>)>::new();
    for (index, membership) in memberships.iter().enumerate() {
        if let Some(membership) = membership {
            let (parents, children) = groups.entry(membership.group()).or_default();
            if membership.is_linked_worktree {
                children.push(index);
            } else {
                parents.push(index);
            }
        }
    }
    let mut rows = Vec::new();
    let mut emitted = BTreeSet::new();
    let mut push = |index, parent, child: Option<bool>, folded: &[usize]| {
        let board = endpoint.map_or(facts.board, |entry| &entry.agents);
        let group = build_space_group(facts, workspace, index, current, git, board, child.is_some(), folded);
        if !group.rows.is_empty() {
            rows.push(SpaceRow::Space { group, endpoint, current, number: index + 1, parent, child });
        }
    };
    for (index, membership) in memberships.iter().enumerate() {
        let Some(key) = membership.as_ref().map(WorktreeSpaceMembership::group) else {
            push(index, None, None, &[]);
            continue;
        };
        let (parents, children) = &groups[&key];
        if parents.is_empty() || children.is_empty() {
            push(index, None, None, &[]);
            continue;
        }
        if !emitted.insert(key.clone()) {
            continue;
        }
        if current {
            // 保留折叠或滚出 viewport 的成员，跨组拖动时按整个分组落位。
            let ids = parents.iter().chain(children)
                .map(|&i| workspace.spaces[i].id.clone()).collect();
            hits.sidebar_space_groups.push((parents.len(), ids));
        }
        let collapsed = scroll.worktree_collapsed(endpoint.map(|entry| entry.id.clone()), key.clone());
        for &parent in parents {
            push(parent, Some((key.clone(), collapsed)), None, if collapsed { children } else { &[] });
        }
        if collapsed {
            if current && children.contains(&facts.active_space) {
                push(facts.active_space, None, Some(true), &[]);
            }
        } else {
            for (position, &child) in children.iter().enumerate() {
                push(child, None, Some(position + 1 == children.len()), &[]);
            }
        }
    }
    rows
}

fn draw_compact_group(
    buffer: &mut Buffer,
    rect: Rect,
    facts: &SidebarFacts<'_>,
    group: &RowGroup,
    number: usize,
    stale: bool,
    selected: bool,
) {
    let (fg, bg) = if selected {
        (facts.theme.overlay1, selection_background(facts.theme))
    } else if group.focused {
        (facts.theme.text, active_background(facts))
    } else {
        (facts.theme.overlay0, facts.theme.sidebar_bg)
    };
    let dim = if stale {
        Modifier::DIM
    } else {
        Modifier::empty()
    };
    buffer.set_style(rect, Style::default().bg(bg));
    buffer.set_stringn(
        rect.x,
        rect.y,
        format!("{number:<2}"),
        usize::from(rect.width.min(2)),
        Style::default().fg(fg).add_modifier(dim),
    );
    if rect.width > 2 {
        let color = if stale {
            fg
        } else {
            attention_color(facts.theme, group.attention).unwrap_or(facts.theme.overlay0)
        };
        buffer.set_stringn(
            rect.x + 2,
            rect.y,
            status_icon(group.attention, facts.status_indicators),
            usize::from(rect.width - 2),
            Style::default().fg(color).add_modifier(dim),
        );
    }
}

fn draw_machine(
    buffer: &mut Buffer,
    rect: Rect,
    row: &MachineRow<'_>,
    number: usize,
    collapsed: bool,
    compact: bool,
    theme: &Palette,
) -> MachineHit {
    let endpoint = matches!(row.target, MachineTarget::Endpoint(_));
    let local = matches!(row.target, MachineTarget::Endpoint(ClientEndpointId::Local));
    let marker = if !endpoint {
        " "
    } else if collapsed {
        "▸"
    } else {
        "▾"
    };
    let name = if compact && endpoint {
        if local {
            "L".to_owned()
        } else {
            number.to_string()
        }
    } else {
        row.label.clone()
    };
    let (glyph, color) = endpoint_status_presentation(row.status, theme);
    let badge = ((!local || row.stale || row.reason.is_some()) && rect.width > 1)
        .then(|| Rect::new(rect.right() - 1, rect.y, 1, 1));
    let label = if compact {
        format!("{marker}{name}")
    } else {
        format!(" {marker} {name}")
    };
    let style = if row.stale {
        Style::default()
            .fg(theme.overlay0)
            .add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(theme.text)
    };
    buffer.set_stringn(
        rect.x,
        rect.y,
        label,
        usize::from(rect.width) - usize::from(badge.is_some()),
        style,
    );
    if let Some(badge) = badge {
        buffer.set_stringn(badge.x, badge.y, glyph, 1, style.fg(color));
    }
    let marker_offset = u16::from(!compact);
    let toggle = (endpoint && rect.width > marker_offset + u16::from(badge.is_some()))
        .then(|| Rect::new(rect.x + marker_offset, rect.y, 1, 1));
    MachineHit {
        rect: from_ratatui(rect),
        collapse_toggle: toggle.map(from_ratatui),
        status_badge: badge.map(from_ratatui),
        target: row.target.clone(),
    }
}

/// 以同一批行组矩形裁剪绘制与命中。
fn group_window(
    area: Rect,
    heights: &[(u16, u16)],
    offset: &mut usize,
    reveal: Option<usize>,
) -> (Vec<(Rect, usize)>, SidebarViewport) {
    let mut max_offset = 0;
    if !area.is_empty() {
        let mut used = 0;
        for (index, &(height, gap)) in heights.iter().enumerate().rev() {
            used += u32::from(height) + u32::from(gap);
            if used > u32::from(area.height) {
                break;
            }
            max_offset = index;
        }
    }
    *offset = (*offset).min(max_offset);
    if let Some(target) = reveal {
        let mut next = target;
        let mut used = u32::from(heights[target].0);
        while next > *offset {
            let (height, gap) = heights[next - 1];
            used += u32::from(height) + u32::from(gap);
            if used > u32::from(area.height) {
                break;
            }
            next -= 1;
        }
        *offset = next.min(max_offset);
    }
    let track = (max_offset > 0 && area.width > 1)
        .then(|| Rect::new(area.right() - 1, area.y, 1, area.height));
    let width = area.width.saturating_sub(u16::from(track.is_some()));
    let mut targets = Vec::new();
    let mut y = u32::from(area.y);
    for (index, &(height, gap)) in heights.iter().enumerate().skip(*offset) {
        if height == 0 || width == 0 || y + u32::from(height) > u32::from(area.bottom()) {
            break;
        }
        let rect = Rect::new(area.x, y as u16, width, height);
        targets.push((rect, index));
        y += u32::from(height) + u32::from(gap);
    }
    let metrics = Metrics {
        offset: *offset,
        max_offset,
        viewport_rows: targets.len() as u16,
    };
    (
        targets,
        SidebarViewport {
            body: from_ratatui(area),
            metrics,
            scrollbar: track.map(from_ratatui),
        },
    )
}

fn draw_group_scrollbar(frame: &mut Frame, viewport: &SidebarViewport, theme: &Palette) {
    if let Some(track) = viewport.scrollbar {
        scrollbar::draw(
            frame.buffer_mut(),
            track,
            viewport.metrics,
            theme.surface_dim,
            theme.overlay0,
            "▕",
        );
    }
}

fn draw_no_matching_agents(frame: &mut Frame, area: Rect, theme: &Palette) {
    frame.buffer_mut().set_stringn(
        area.x,
        area.y,
        crate::i18n::text(" no matching agents", " 无匹配的 agent"),
        usize::from(area.width),
        Style::default().fg(theme.overlay0),
    );
}

fn agent_grouping_active(
    facts: &SidebarFacts<'_>,
    endpoints: Option<(&[EndpointState], &ClientEndpointId)>,
) -> bool {
    facts.agent_panel_sort == crate::config::AgentPanelSort::Spaces
        && active_agent_view(endpoints).is_none_or(|view| view.sort.is_empty())
}

struct AgentSpaceGroup {
    key: AgentGroupKey,
    label: String,
    attention: Attention,
    stale: bool,
    children: Vec<RowGroup>,
}

enum AgentTreeRow {
    Header {
        key: AgentGroupKey,
        label: String,
        summary: String,
        attention: Attention,
        active: bool,
        expanded: bool,
        stale: bool,
    },
    Child {
        group: RowGroup,
        is_last: bool,
    },
}

/// 按注意力优先级从高到低汇总组内各状态数量（例如 `1 working · 2 idle`）。
fn agent_group_summary(children: &[RowGroup]) -> String {
    let mut counts = [0usize; 5];
    for child in children {
        let slot = match child.attention {
            Attention::Blocked => 0,
            Attention::Done => 1,
            Attention::Working => 2,
            Attention::Idle => 3,
            Attention::Unknown => 4,
        };
        counts[slot] += 1;
    }
    const ORDER: [Attention; 5] = [
        Attention::Blocked,
        Attention::Done,
        Attention::Working,
        Attention::Idle,
        Attention::Unknown,
    ];
    ORDER
        .into_iter()
        .zip(counts)
        .filter(|&(_, count)| count > 0)
        .map(|(attention, count)| format!("{count} {}", attention_label(attention)))
        .collect::<Vec<_>>()
        .join(" · ")
}

#[allow(clippy::too_many_arguments)]
fn render_grouped_agent_rows(
    frame: &mut Frame,
    area: Rect,
    facts: &SidebarFacts<'_>,
    active_tab: usize,
    groups: Vec<AgentSpaceGroup>,
    scroll: &mut Scroll,
    endpoints: Option<(&[EndpointState], &ClientEndpointId)>,
    hits: &mut Hits,
) -> SidebarViewport {
    let active_endpoint = endpoints.map(|(_, active)| active.clone());
    let current_group = facts
        .workspace
        .spaces
        .get(facts.active_space)
        .map(|space| AgentGroupKey {
            endpoint: active_endpoint.clone(),
            space: space.id.clone(),
        });
    let current_pane = facts
        .workspace
        .spaces
        .get(facts.active_space)
        .and_then(|space| space.tabs.get(active_tab))
        .map(|tab| (active_endpoint, tab.focus.clone()));

    let mut need_reveal = false;
    if !area.is_empty() {
        if !scroll.agent_groups_initialized || scroll.agent_focus_group != current_group {
            scroll.agent_groups_initialized = true;
            scroll.agent_focus_group = current_group.clone();
            scroll.expanded_agent_groups.clear();
            if let Some(key) = current_group.clone() {
                scroll.expanded_agent_groups.insert(key);
            }
            need_reveal = true;
        }
        if scroll.agent_focus_pane != current_pane {
            scroll.agent_focus_pane = current_pane;
            need_reveal = true;
        }
    }

    let mut items = Vec::new();
    for group in groups {
        let active = current_group.as_ref() == Some(&group.key);
        let expanded = scroll.expanded_agent_groups.contains(&group.key);
        let count = group.children.len();
        let summary = agent_group_summary(&group.children);
        items.push(AgentTreeRow::Header {
            key: group.key,
            label: group.label,
            summary,
            attention: group.attention,
            active,
            expanded,
            stale: group.stale,
        });
        if expanded {
            for (index, child) in group.children.into_iter().enumerate() {
                items.push(AgentTreeRow::Child {
                    group: child,
                    is_last: index + 1 == count,
                });
            }
        }
    }

    let row_gap = facts.config.agents.row_gap;
    let heights: Vec<_> = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let height = match item {
                AgentTreeRow::Header { .. } => 2u16.min(area.height),
                AgentTreeRow::Child { group, .. } => {
                    group.rows.len().min(usize::from(area.height)) as u16
                }
            };
            let next_is_header = matches!(items.get(index + 1), Some(AgentTreeRow::Header { .. }));
            (height, u16::from(next_is_header) * row_gap)
        })
        .collect();

    let reveal_pair = if need_reveal {
        if let Some(child_index) = items
            .iter()
            .position(|item| matches!(item, AgentTreeRow::Child { group, .. } if group.focused))
        {
            let header_index = items[..child_index]
                .iter()
                .rposition(|item| matches!(item, AgentTreeRow::Header { .. }));
            Some((header_index, child_index))
        } else {
            items
                .iter()
                .position(|item| matches!(item, AgentTreeRow::Header { active: true, .. }))
                .map(|header_index| (None, header_index))
        }
    } else {
        None
    };
    if let Some((Some(header_index), _)) = reveal_pair
        && scroll.agents > header_index
    {
        scroll.agents = header_index;
    }
    let reveal = reveal_pair.map(|(_, target)| target);
    let (visible, viewport) = group_window(area, &heights, &mut scroll.agents, reveal);

    for (rect, index) in visible {
        match &items[index] {
            AgentTreeRow::Header {
                key,
                label,
                summary,
                attention,
                active,
                expanded,
                stale,
            } => {
                draw_agent_group_header(
                    frame,
                    rect,
                    facts,
                    label,
                    summary,
                    *attention,
                    *active,
                    *expanded,
                    *stale,
                );
                hits.sidebar_agent_groups
                    .push((from_ratatui(rect), key.clone()));
            }
            AgentTreeRow::Child { group, is_last } => {
                draw_agent_group_child(frame, rect, facts, group, *is_last);
                agent_hit(hits, rect, group);
            }
        }
    }
    draw_group_scrollbar(frame, &viewport, facts.theme);
    viewport
}

#[allow(clippy::too_many_arguments)]
fn draw_agent_group_header(
    frame: &mut Frame,
    rect: Rect,
    facts: &SidebarFacts<'_>,
    label: &str,
    summary: &str,
    attention: Attention,
    active: bool,
    expanded: bool,
    stale: bool,
) {
    if rect.is_empty() {
        return;
    }
    let theme = facts.theme;
    let width = usize::from(rect.width);
    let left_max = width.saturating_sub(1);
    let text_max = if left_max > 3 { left_max - 1 } else { left_max };
    let icon = status_icon(attention, facts.status_indicators);
    let icon_width = display_width(icon);
    let stale_style = Style::default()
        .fg(theme.overlay0)
        .add_modifier(Modifier::DIM);
    let icon_style = if stale {
        stale_style
    } else {
        Style::default().fg(attention_color(theme, attention).unwrap_or(theme.overlay0))
    };
    let label_style = if stale {
        stale_style
    } else {
        Style::default()
            .fg(if active { theme.text } else { theme.subtext0 })
            .add_modifier(Modifier::BOLD)
    };
    let summary_style = if stale {
        stale_style
    } else {
        Style::default().fg(theme.overlay0)
    };

    let mut title_spans = Vec::new();
    if text_max >= 1 + icon_width {
        title_spans.push(Span::raw(" "));
        title_spans.push(Span::styled(icon.to_string(), icon_style));
        let rem = text_max - 1 - icon_width;
        if !label.is_empty() && rem >= 2 {
            let truncated = crate::render::mobile::truncate_end(label, rem - 1);
            title_spans.push(Span::raw(" "));
            title_spans.push(Span::styled(truncated, label_style));
        }
    } else if left_max >= icon_width {
        title_spans.push(Span::styled(icon.to_string(), icon_style));
    }

    let summary_line = if !summary.is_empty() && width > 3 {
        let truncated = crate::render::mobile::truncate_end(summary, width - 3);
        Line::from(vec![
            Span::raw("   "),
            Span::styled(truncated, summary_style),
        ])
    } else {
        Line::default()
    };

    frame.render_widget(
        Paragraph::new(vec![Line::from(title_spans), summary_line]),
        rect,
    );
    let marker_style = if stale {
        stale_style
    } else {
        Style::default().fg(theme.accent)
    };
    frame.buffer_mut().set_stringn(
        rect.right() - 1,
        rect.y,
        if expanded { "▾" } else { "▸" },
        1,
        marker_style,
    );
    if stale {
        frame.buffer_mut().set_style(rect, stale_style);
    }
    if active && !expanded {
        frame
            .buffer_mut()
            .set_style(rect, Style::default().bg(theme.active_row_bg));
    }
}

fn draw_agent_group_child(
    frame: &mut Frame,
    rect: Rect,
    facts: &SidebarFacts<'_>,
    child: &RowGroup,
    is_last: bool,
) {
    let theme = facts.theme;
    let lines: Vec<Line<'static>> = child
        .rows
        .iter()
        .enumerate()
        .map(|(row, tokens)| {
            let prefix = match (is_last, row) {
                (true, 0) => "   └─ ",
                (false, 0) => "   ├─ ",
                (false, _) => "   │    ",
                (true, _) => "        ",
            };
            let pad = display_width(prefix);
            let mut line = compose_line(tokens, Some(usize::from(rect.width)), theme, pad);
            if !line.spans.is_empty() {
                line.spans[0] = Span::styled(prefix, Style::default().fg(theme.overlay0));
            }
            if child.stale {
                for span in &mut line.spans {
                    span.style = span
                        .style
                        .fg(theme.overlay0)
                        .add_modifier(Modifier::DIM);
                }
            }
            line
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), rect);
    if child.focused {
        frame
            .buffer_mut()
            .set_style(rect, Style::default().bg(theme.active_row_bg));
    }
}

fn render_agent_groups(
    frame: &mut Frame,
    area: Rect,
    row_gap: u16,
    mut groups: Vec<RowGroup>,
    offset: &mut usize,
    theme: &Palette,
    hits: &mut Hits,
) -> SidebarViewport {
    groups.retain(|group| !group.rows.is_empty());
    let heights: Vec<_> = groups
        .iter()
        .enumerate()
        .map(|(index, group)| {
            (
                group.rows.len().min(usize::from(area.height)) as u16,
                u16::from(index + 1 < groups.len()) * row_gap,
            )
        })
        .collect();
    let (visible, viewport) = group_window(area, &heights, offset, None);
    for (rect, index) in visible {
        let group = &groups[index];
        let lines = group_lines(std::slice::from_ref(group), 0, Some(usize::from(rect.width)), theme);
        let row_style = if group.focused {
            Style::default().bg(theme.active_row_bg)
        } else {
            Style::default()
        };
        frame.render_widget(Paragraph::new(lines).style(row_style), rect);
        if group.stale {
            let style = Style::default().fg(theme.overlay0).add_modifier(Modifier::DIM);
            frame.buffer_mut().set_style(rect, style);
        }
        agent_hit(hits, rect, group);
    }
    draw_group_scrollbar(frame, &viewport, theme);
    viewport
}

fn agent_hit(hits: &mut Hits, rect: Rect, group: &RowGroup) {
    if let Some(target) = &group.agent_target {
        hits.sidebar_endpoint_agents.push((from_ratatui(rect), target.clone()));
    } else {
        hits.sidebar_agents.push((from_ratatui(rect), group.key.clone()));
    }
}

/// 侧栏与内容区之间的分界列：整列画 `│`。
fn draw_separator(frame: &mut Frame, rect: Rect, theme: &Palette) {
    for y in rect.y..rect.bottom() {
        frame
            .buffer_mut()
            .set_stringn(rect.x, y, "│", 1, Style::default().fg(theme.surface_dim));
    }
}

/// 右下角的收起把手 `«`。
fn draw_toggle(frame: &mut Frame, sections: &SidebarSections, theme: &Palette) {
    let Some(toggle) = sections.toggle else {
        return;
    };
    frame.buffer_mut().set_stringn(
        toggle.x,
        toggle.y,
        "«",
        usize::from(toggle.width),
        Style::default().fg(theme.overlay0),
    );
}

/// 侧栏整块底色：`sidebar_bg` 为 `Reset` 时保持外层终端底色。
fn fill_background(buffer: &mut Buffer, area: Rect, theme: &Palette) {
    if theme.sidebar_bg == Color::Reset {
        return;
    }
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_bg(theme.sidebar_bg);
            }
        }
    }
}

/// footer 行：左侧 ` new`，右侧 `menu`；宽度不够时按顺序让位。
fn draw_footer(
    frame: &mut Frame,
    new: Option<Rect>,
    menu: Option<Rect>,
    theme: &Palette,
    attention: bool,
) {
    let style = Style::default().fg(theme.overlay0);
    let Some(new) = new else {
        return;
    };
    frame
        .buffer_mut()
        .set_stringn(new.x, new.y, crate::i18n::text(" new", " 新建"), usize::from(new.width), style);
    let Some(menu) = menu else {
        return;
    };
    if attention {
        frame.buffer_mut().set_stringn(
            menu.x,
            menu.y,
            "● ",
            2,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
    }
    let text = crate::i18n::text("menu", "菜单");
    let width = UnicodeWidthStr::width(text).min(usize::from(menu.width));
    frame.buffer_mut().set_stringn(
        menu.x + menu.width.saturating_sub(width as u16),
        menu.y,
        text,
        width,
        style,
    );
}

/// 一个行组的解析结果。
#[derive(Clone)]
struct RowGroup {
    attention: Attention,
    /// 组内的行；空行已在解析时去掉。
    rows: Vec<Vec<ResolvedToken>>,
    /// 该组是否属于焦点。
    focused: bool,
    /// 该组代表的标识：space 区是 space 标识，agent 区是 pane 标识。
    key: String,
    agent_target: Option<ActivateEndpoint>,
    stale: bool,
}

/// 一个 token 已解析出的值。
#[derive(Clone)]
enum ResolvedKind {
    /// 状态标记。
    StateIcon {
        /// 该行的注意力状态。
        attention: Attention,
        /// 图标档位。
        style: crate::config::StatusIndicatorStyle,
    },
    /// 状态词。
    StateText { text: String, attention: Attention },
    /// 机器前缀。
    Machine(String),
    /// space 名。
    Workspace(String),
    /// tab 名。
    Tab(String),
    /// pane 标签。
    Pane(String),
    /// agent 名。
    Agent(String),
    /// 终端标题。
    TerminalTitle(String),
    /// 去掉控制序列的终端标题。
    TerminalTitleStripped(String),
    /// 分支名。
    Branch(String),
    /// 领先/落后。
    GitStatus { ahead: u32, behind: u32 },
    /// 自定义标签值。
    Custom(String),
}

impl ResolvedKind {
    /// 有文本值的 token；状态标记与 git 状态没有文本值。
    fn text_value(&self) -> Option<&str> {
        match self {
            Self::StateText { text, .. }
            | Self::Machine(text)
            | Self::Workspace(text)
            | Self::Tab(text)
            | Self::Pane(text)
            | Self::Agent(text)
            | Self::TerminalTitle(text)
            | Self::TerminalTitleStripped(text)
            | Self::Branch(text)
            | Self::Custom(text) => Some(text),
            Self::StateIcon { .. } | Self::GitStatus { .. } => None,
        }
    }

    /// 图形 token 按固定宽度保留。
    fn fixed(&self) -> bool {
        matches!(self, Self::StateIcon { .. } | Self::GitStatus { .. })
    }
}

/// 一个解析后的 token：值、基础样式与配置给出的样式补丁。
#[derive(Clone)]
struct ResolvedToken {
    kind: ResolvedKind,
    base: Style,
    patch: SidebarTokenStyle,
}

/// space 行的取值上下文。
struct SpaceContext<'a> {
    label: &'a str,
    attention: Attention,
    git: Option<&'a RepoFacts>,
    status_indicators: crate::config::StatusIndicatorStyle,
}

/// agent 行的取值上下文。
struct PaneContext<'a> {
    space_label: &'a str,
    tab_label: Option<&'a str>,
    pane_label: &'a str,
    agent: Option<Agent>,
    attention: Attention,
    address: &'a str,
    endpoint_label: Option<&'a str>,
    record: Option<&'a TerminalRecord>,
    git: Option<&'a RepoFacts>,
    status_indicators: crate::config::StatusIndicatorStyle,
}

fn build_space_groups<'a>(facts: &SidebarFacts<'a>) -> Vec<RowGroup> {
    (0..facts.workspace.spaces.len())
        .map(|index| build_space_group(facts, facts.workspace, index, true, facts.git, facts.board, false, &[]))
        .collect()
}

fn build_space_group(
    facts: &SidebarFacts<'_>, workspace: &Workspace, index: usize, current: bool,
    git: &GitBoard, board: &AgentBoard, child: bool, folded: &[usize],
) -> RowGroup {
    let space = &workspace.spaces[index];
    let mut panes = Vec::new();
    for member in std::iter::once(space).chain(folded.iter().map(|index| &workspace.spaces[*index])) {
        for tab in &member.tabs {
            tab.tree.panes(&mut panes);
        }
    }
    let attention = board.aggregate(panes.into_iter().map(|(pane, _)| pane));
    let context = SpaceContext {
        label: &space.label,
        attention,
        git: if facts.git_enabled && !child { git.space_facts(space) } else { None },
        status_indicators: facts.status_indicators,
    };
    let focused = current && index == facts.active_space;
    let rows = facts.config.spaces.rows.iter()
        .filter_map(|row| resolve_row(row, facts.theme, SidebarRegion::Spaces, focused, |kind| space_kind(kind, &context)))
        .filter(|row| !row.is_empty())
        .collect();
    RowGroup {
        attention, rows, focused, key: space.id.clone(),
        agent_target: None, stale: false,
    }
}

fn build_agent_space_groups(
    facts: &SidebarFacts<'_>,
    active_tab: Option<usize>,
    endpoints: Option<(&[EndpointState], &ClientEndpointId)>,
) -> Vec<AgentSpaceGroup> {
    let federated = endpoints.is_some_and(|(entries, _)| entries.len() > 1);
    let focused_space = facts.workspace.spaces.get(facts.active_space);
    let focused_tab = active_tab.and_then(|index| focused_space?.tabs.get(index));
    let focus = focused_space
        .zip(focused_tab)
        .map(|(space, tab)| (space.id.as_str(), tab.id.as_str()));
    let compact_rows = default_grouped_agent_rows();

    let mut groups: Vec<AgentSpaceGroup> = Vec::new();
    let mut index_by_key: BTreeMap<AgentGroupKey, usize> = BTreeMap::new();
    for row in aggregate_agent_rows(
        facts.workspace,
        facts.board,
        facts.agent_panel_sort,
        endpoints,
        focus,
    ) {
        let git = row.endpoint.map_or(facts.git, |entry| &entry.git);
        let record = if row.current {
            facts.records.get(row.terminal)
        } else {
            row.record
        };
        let endpoint_label = row
            .endpoint
            .filter(|_| federated)
            .map(|entry| entry.label.as_str());
        let context = PaneContext {
            space_label: &row.space.label,
            tab_label: row.tab_label(),
            pane_label: row.tab.tree.pane_label(row.pane).unwrap_or(row.pane),
            agent: row.agent.agent,
            attention: row.agent.attention(),
            address: row.terminal,
            record,
            git: facts.git_enabled.then(|| git.facts(row.pane)).flatten(),
            status_indicators: facts.status_indicators,
            endpoint_label,
        };
        let focused = row.current
            && focused_tab
                .is_some_and(|tab| std::ptr::eq(tab, row.tab) && tab.focus == row.pane);
        let template = if facts.config.agents.uses_default_rows(context.agent) {
            compact_rows.as_slice()
        } else {
            facts.config.agents.rows_for_agent(context.agent)
        };
        let rows: Vec<_> = template
            .iter()
            .filter_map(|tokens| {
                resolve_row(tokens, facts.theme, SidebarRegion::Agents, focused, |kind| {
                    pane_kind(kind, &context)
                })
            })
            .filter(|tokens| !tokens.is_empty())
            .collect();
        if rows.is_empty() {
            continue;
        }
        let stale = row.stale();
        let child = RowGroup {
            attention: context.attention,
            rows,
            focused,
            key: row.pane.to_owned(),
            agent_target: if row.current { None } else { row.target() },
            stale,
        };
        let key = AgentGroupKey {
            endpoint: row.endpoint.map(|entry| entry.id.clone()),
            space: row.space.id.clone(),
        };
        if let Some(&group_index) = index_by_key.get(&key) {
            let group = &mut groups[group_index];
            group.attention = group.attention.max(context.attention);
            group.stale = group.stale || stale;
            group.children.push(child);
        } else {
            let label = match endpoint_label {
                Some(ep) if !ep.is_empty() && !row.space.label.is_empty() => {
                    format!("{ep} · {}", row.space.label)
                }
                Some(ep) if !ep.is_empty() => ep.to_owned(),
                _ => row.space.label.clone(),
            };
            index_by_key.insert(key.clone(), groups.len());
            groups.push(AgentSpaceGroup {
                key,
                label,
                attention: context.attention,
                stale,
                children: vec![child],
            });
        }
    }
    groups
}

fn build_agent_groups(
    facts: &SidebarFacts<'_>,
    active_tab: Option<usize>,
    endpoints: Option<(&[EndpointState], &ClientEndpointId)>,
) -> Vec<RowGroup> {
    let focused_space = facts.workspace.spaces.get(facts.active_space);
    let focused_tab = active_tab.and_then(|index| focused_space?.tabs.get(index));
    let focus = focused_space.zip(focused_tab).map(|(space, tab)| (space.id.as_str(), tab.id.as_str()));
    aggregate_agent_rows(facts.workspace, facts.board, facts.agent_panel_sort, endpoints, focus)
        .into_iter()
        .map(|row| {
            let git = row.endpoint.map_or(facts.git, |entry| &entry.git);
            let record = if row.current { facts.records.get(row.terminal) } else { row.record };
            let context = PaneContext {
                space_label: &row.space.label,
                tab_label: row.tab_label(),
                pane_label: row.tab.tree.pane_label(row.pane).unwrap_or(row.pane),
                agent: row.agent.agent,
                attention: row.agent.attention(),
                address: row.terminal,
                record,
                git: facts.git_enabled.then(|| git.facts(row.pane)).flatten(),
                status_indicators: facts.status_indicators,
                endpoint_label: row.endpoint.filter(|_| endpoints.is_some_and(|(entries, _)| entries.len() > 1))
                    .map(|entry| entry.label.as_str()),
            };
            let focused = row.current && focused_tab.is_some_and(|tab| std::ptr::eq(tab, row.tab) && tab.focus == row.pane);
            let rows = facts.config.agents.rows_for_agent(context.agent).iter()
                .filter_map(|tokens| resolve_row(tokens, facts.theme, SidebarRegion::Agents, focused, |kind| pane_kind(kind, &context)))
                .filter(|tokens| !tokens.is_empty())
                .collect();
            RowGroup {
                attention: context.attention,
                rows,
                focused,
                key: row.pane.to_owned(),
                agent_target: if row.current { None } else { row.target() },
                stale: row.stale(),
            }
        })
        .collect()
}

fn resolve_row<F>(row: &SidebarRow, theme: &Palette, region: SidebarRegion, focused: bool, mut value: F) -> Option<Vec<ResolvedToken>>
where
    F: FnMut(&SidebarTokenKind) -> Option<ResolvedKind>,
{
    let mut out = Vec::new();
    for token in row {
        let Some(kind) = value(&token.kind) else {
            continue;
        };
        let Some(patch) = effective_patch(token, kind.text_value()) else {
            continue;
        };
        let base = base_style(&kind, theme, region, focused);
        out.push(ResolvedToken { kind, base, patch });
    }
    Some(out)
}

fn space_kind(kind: &SidebarTokenKind, context: &SpaceContext<'_>) -> Option<ResolvedKind> {
    match kind {
        SidebarTokenKind::StateIcon => Some(ResolvedKind::StateIcon {
            attention: context.attention,
            style: context.status_indicators,
        }),
        SidebarTokenKind::StateText => Some(ResolvedKind::StateText {
            text: attention_label(context.attention).to_string(),
            attention: context.attention,
        }),
        SidebarTokenKind::Workspace => nonempty(context.label).map(ResolvedKind::Workspace),
        SidebarTokenKind::Branch => context.git.and_then(RepoFacts::branch_or_sha).map(|label| ResolvedKind::Branch(label.to_owned())),
        SidebarTokenKind::GitStatus => context
            .git
            .and_then(git_counts)
            .map(|(ahead, behind)| ResolvedKind::GitStatus { ahead, behind }),
        SidebarTokenKind::Custom(_)
        | SidebarTokenKind::Machine
        | SidebarTokenKind::Tab
        | SidebarTokenKind::Pane
        | SidebarTokenKind::Agent
        | SidebarTokenKind::TerminalTitle
        | SidebarTokenKind::TerminalTitleStripped => None,
    }
}

fn pane_kind(kind: &SidebarTokenKind, context: &PaneContext<'_>) -> Option<ResolvedKind> {
    match kind {
        SidebarTokenKind::StateIcon => Some(ResolvedKind::StateIcon {
            attention: context.attention,
            style: context.status_indicators,
        }),
        SidebarTokenKind::StateText => Some(ResolvedKind::StateText {
            text: attention_label(context.attention).to_string(),
            attention: context.attention,
        }),
        SidebarTokenKind::Machine => machine_of(context.address).map(|(machine, _)| machine)
            .or(context.endpoint_label)
            .map(|machine| ResolvedKind::Machine(machine.to_owned())),
        SidebarTokenKind::Workspace => nonempty(context.space_label).map(ResolvedKind::Workspace),
        SidebarTokenKind::Tab => context.tab_label.and_then(nonempty).map(ResolvedKind::Tab),
        SidebarTokenKind::Pane => nonempty(context.pane_label).map(ResolvedKind::Pane),
        SidebarTokenKind::Agent => context
            .agent
            .map(|agent| ResolvedKind::Agent(agent_label(agent).to_string())),
        SidebarTokenKind::TerminalTitle => context
            .record
            .and_then(|record| nonempty(&record.title))
            .map(ResolvedKind::TerminalTitle),
        SidebarTokenKind::TerminalTitleStripped => context
            .record
            .and_then(|record| nonempty(&strip_control_sequences(&record.title)))
            .map(ResolvedKind::TerminalTitleStripped),
        SidebarTokenKind::Branch => context.git.and_then(RepoFacts::branch_or_sha).map(|label| ResolvedKind::Branch(label.to_owned())),
        SidebarTokenKind::GitStatus => context
            .git
            .and_then(git_counts)
            .map(|(ahead, behind)| ResolvedKind::GitStatus { ahead, behind }),
        SidebarTokenKind::Custom(name) => context
            .record
            .and_then(|record| record.labels.get(name))
            .and_then(|value| nonempty(value))
            .map(ResolvedKind::Custom),
    }
}

fn base_style(kind: &ResolvedKind, theme: &Palette, region: SidebarRegion, focused: bool) -> Style {
    let space = region == SidebarRegion::Spaces;
    let color = match kind {
        ResolvedKind::StateIcon { attention, .. } | ResolvedKind::StateText { attention, .. } => {
            attention_color(theme, *attention).unwrap_or(theme.overlay0)
        }
        ResolvedKind::Workspace(_) => {
            let name = Style::default().fg(if focused { theme.text } else { theme.subtext0 });
            return if focused || !space { name.add_modifier(Modifier::BOLD) } else { name };
        }
        ResolvedKind::Machine(_) | ResolvedKind::Tab(_) | ResolvedKind::Pane(_)
        | ResolvedKind::Agent(_) | ResolvedKind::Branch(_) if space && focused => theme.mauve,
        ResolvedKind::TerminalTitle(_) | ResolvedKind::TerminalTitleStripped(_)
        | ResolvedKind::Custom(_) if space => theme.overlay1,
        _ => theme.overlay0,
    };
    Style::default().fg(color)
}

/// 把配置样式逐字段叠加到基础样式上。
fn apply_patch(mut style: Style, patch: SidebarTokenStyle) -> Style {
    if let Some(foreground) = patch.fg {
        style = style.fg(foreground);
    }
    if let Some(bold) = patch.bold {
        style = if bold {
            style.add_modifier(Modifier::BOLD)
        } else {
            style.remove_modifier(Modifier::BOLD)
        };
    }
    if let Some(dim) = patch.dim {
        style = if dim {
            style.add_modifier(Modifier::DIM)
        } else {
            style.remove_modifier(Modifier::DIM)
        };
    }
    style
}

/// 配置样式按字段覆盖，规则按顺序取第一条命中并继续按字段覆盖；命中 `hide` 时不绘制。
fn effective_patch(token: &SidebarToken, value: Option<&str>) -> Option<SidebarTokenStyle> {
    let patch = token.style;
    let Some(value) = value else {
        return Some(patch);
    };
    let mut numeric = None;
    for rule in &token.rules {
        if !rule_matches(rule, value, &mut numeric) {
            continue;
        }
        if rule.hide {
            return None;
        }
        return Some(SidebarTokenStyle {
            fg: rule.style.fg.or(patch.fg),
            bold: rule.style.bold.or(patch.bold),
            dim: rule.style.dim.or(patch.dim),
        });
    }
    Some(patch)
}

fn rule_matches(rule: &SidebarRule, value: &str, numeric: &mut Option<Option<f64>>) -> bool {
    match &rule.condition {
        SidebarCondition::Equals(expected) => {
            if rule.ignore_case {
                value.eq_ignore_ascii_case(expected)
            } else {
                value == expected
            }
        }
        SidebarCondition::StartsWith(expected) => {
            if rule.ignore_case {
                value
                    .as_bytes()
                    .get(..expected.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(expected.as_bytes()))
            } else {
                value.starts_with(expected)
            }
        }
        SidebarCondition::Contains(expected) => {
            if rule.ignore_case {
                expected.is_empty()
                    || value
                        .as_bytes()
                        .windows(expected.len())
                        .any(|part| part.eq_ignore_ascii_case(expected.as_bytes()))
            } else {
                value.contains(expected)
            }
        }
        SidebarCondition::GreaterThan(threshold) | SidebarCondition::LessThan(threshold) => {
            let parsed = numeric.get_or_insert_with(|| {
                value
                    .parse::<f64>()
                    .ok()
                    .filter(|number| number.is_finite())
            });
            parsed.is_some_and(|number| match rule.condition {
                SidebarCondition::GreaterThan(_) => number > *threshold,
                _ => number < *threshold,
            })
        }
    }
}

fn group_lines(
    groups: &[RowGroup],
    row_gap: u16,
    width: Option<usize>,
    theme: &Palette,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut first = true;
    for group in groups {
        if group.rows.is_empty() {
            continue;
        }
        if !first {
            for _ in 0..row_gap {
                lines.push(Line::default());
            }
        }
        first = false;
        for (row_index, row) in group.rows.iter().enumerate() {
            let indent = if row_index == 0 { 1 } else { 3 };
            lines.push(compose_line(row, width, theme, indent));
        }
    }
    lines
}

fn compose_line(
    tokens: &[ResolvedToken],
    width: Option<usize>,
    theme: &Palette,
    indent: usize,
) -> Line<'static> {
    let width = width.map(|width| width.saturating_sub(indent));
    let (visible, budgets) = allocate(tokens, width);
    let mut spans = Vec::new();
    if indent > 0 {
        spans.push(Span::raw(" ".repeat(indent)));
    }
    let mut remaining = width;
    let mut previous: Option<&ResolvedKind> = None;
    for (position, index) in visible.iter().copied().enumerate() {
        let token = &tokens[index];
        if position > 0 {
            let separator = separator(previous.expect("previous token"), &token.kind);
            push_span(
                &mut spans,
                separator.to_string(),
                Style::default().fg(theme.overlay0),
                &mut remaining,
            );
        }
        match &token.kind {
            ResolvedKind::StateIcon { attention, style } => {
                let text = crate::render::chrome::status_icon(*attention, *style).to_string();
                push_span(
                    &mut spans,
                    text,
                    apply_patch(token.base, token.patch),
                    &mut remaining,
                );
            }
            ResolvedKind::GitStatus { ahead, behind } => {
                if *ahead > 0 {
                    push_span(
                        &mut spans,
                        format!("↑{ahead}"),
                        apply_patch(Style::default().fg(theme.green), token.patch),
                        &mut remaining,
                    );
                }
                if *ahead > 0 && *behind > 0 {
                    push_span(
                        &mut spans,
                        " ".to_string(),
                        apply_patch(Style::default(), token.patch),
                        &mut remaining,
                    );
                }
                if *behind > 0 {
                    push_span(
                        &mut spans,
                        format!("↓{behind}"),
                        apply_patch(Style::default().fg(theme.red), token.patch),
                        &mut remaining,
                    );
                }
            }
            _ => {
                let text = token.kind.text_value().unwrap_or("");
                let truncated = if matches!(token.kind, ResolvedKind::Workspace(_)) {
                    crate::render::mobile::truncate_end(text, budgets[index])
                } else {
                    truncate_width(text, budgets[index])
                };
                push_span(
                    &mut spans,
                    truncated,
                    apply_patch(token.base, token.patch),
                    &mut remaining,
                );
            }
        }
        previous = Some(&token.kind);
    }
    Line::from(spans)
}

fn push_span(
    spans: &mut Vec<Span<'static>>,
    text: String,
    style: Style,
    remaining: &mut Option<usize>,
) {
    let text = match remaining {
        Some(left) => {
            let text = truncate_width(&text, *left);
            *left = left.saturating_sub(display_width(&text));
            text
        }
        None => text,
    };
    if text.is_empty() {
        return;
    }
    spans.push(Span::styled(text, style));
}

/// 返回可见 token 的下标与文本 token 的显示宽度预算。
fn allocate(tokens: &[ResolvedToken], width: Option<usize>) -> (Vec<usize>, Vec<usize>) {
    let widths: Vec<usize> = tokens.iter().map(token_width).collect();
    let Some(max) = width else {
        return ((0..tokens.len()).collect(), widths);
    };
    let mut active = vec![true; tokens.len()];
    if minimum_width(tokens, &widths, &active) > max {
        for (index, token) in tokens.iter().enumerate() {
            if !token.kind.fixed() {
                active[index] = false;
            }
        }
        for index in (0..tokens.len()).rev() {
            if tokens[index].kind.fixed() {
                continue;
            }
            active[index] = true;
            if minimum_width(tokens, &widths, &active) > max {
                active[index] = false;
            }
        }
    }
    let visible: Vec<usize> = active
        .iter()
        .enumerate()
        .filter_map(|(index, active)| active.then_some(index))
        .collect();
    let separator_width = separator_width(tokens, &visible);
    let fixed_width: usize = visible
        .iter()
        .filter(|index| tokens[**index].kind.fixed())
        .map(|index| widths[*index])
        .sum();
    let mut budgets = widths
        .iter()
        .enumerate()
        .map(|(index, value)| {
            usize::from(active[index] && !tokens[index].kind.fixed() && *value > 0)
        })
        .collect::<Vec<_>>();
    let minimum: usize = budgets.iter().sum();
    let mut remaining = max
        .saturating_sub(separator_width + fixed_width)
        .saturating_sub(minimum);
    while remaining > 0 {
        let mut grew = false;
        for (budget, value) in budgets.iter_mut().zip(&widths) {
            if *budget > 0 && *budget < *value {
                *budget += 1;
                remaining -= 1;
                grew = true;
                if remaining == 0 {
                    break;
                }
            }
        }
        if !grew {
            break;
        }
    }
    (visible, budgets)
}

fn minimum_width(tokens: &[ResolvedToken], widths: &[usize], active: &[bool]) -> usize {
    let indices: Vec<usize> = active
        .iter()
        .enumerate()
        .filter_map(|(index, active)| active.then_some(index))
        .collect();
    let content: usize = indices
        .iter()
        .map(|index| {
            // space 名可缩到一列，实际宽度由 allocate 按本帧剩余列数分配。
            if matches!(tokens[*index].kind, ResolvedKind::Workspace(_)) {
                widths[*index].min(1)
            } else {
                widths[*index] + usize::from(!tokens[*index].kind.fixed() && widths[*index] > 0)
            }
        })
        .sum();
    content + separator_width(tokens, &indices)
}

fn separator_width(tokens: &[ResolvedToken], indices: &[usize]) -> usize {
    indices
        .windows(2)
        .map(|pair| display_width(separator(&tokens[pair[0]].kind, &tokens[pair[1]].kind)))
        .sum()
}

fn separator(previous: &ResolvedKind, current: &ResolvedKind) -> &'static str {
    if matches!(previous, ResolvedKind::StateIcon { .. })
        || matches!(current, ResolvedKind::GitStatus { .. })
    {
        " "
    } else {
        " · "
    }
}

fn token_width(token: &ResolvedToken) -> usize {
    match &token.kind {
        ResolvedKind::StateIcon { attention, style } => {
            display_width(crate::render::chrome::status_icon(*attention, *style))
        }
        ResolvedKind::GitStatus { ahead, behind } => {
            display_width(&git_status_text(*ahead, *behind))
        }
        _ => display_width(token.kind.text_value().unwrap_or("")),
    }
}

fn git_status_text(ahead: u32, behind: u32) -> String {
    let mut text = String::new();
    if ahead > 0 {
        text.push_str(&format!("↑{ahead}"));
    }
    if ahead > 0 && behind > 0 {
        text.push(' ');
    }
    if behind > 0 {
        text.push_str(&format!("↓{behind}"));
    }
    text
}

fn git_counts(facts: &RepoFacts) -> Option<(u32, u32)> {
    let ahead = facts.ahead.unwrap_or(0);
    let behind = facts.behind.unwrap_or(0);
    (ahead > 0 || behind > 0).then_some((ahead, behind))
}

fn nonempty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// 按显示宽度截断；宽字符放不下时停在它之前。
fn truncate_width(text: &str, max: usize) -> String {
    let mut width = 0;
    let mut out = String::new();
    for character in text.chars() {
        let character_width = unicode_width::UnicodeWidthChar::width(character).unwrap_or(0);
        if width + character_width > max {
            break;
        }
        width += character_width;
        out.push(character);
    }
    out
}

/// 去掉 ESC 引出的 CSI/OSC 序列与其它控制字符，换行与制表符压成空格。
fn strip_control_sequences(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(escape) = rest.find('\x1b') {
        kept.push_str(&rest[..escape]);
        let after = &rest[escape + 1..];
        rest = after;
        if let Some(csi) = after.strip_prefix('[') {
            match csi_tail(csi) {
                Some(tail) => rest = tail,
                None => {
                    kept.push('[');
                    rest = csi;
                }
            }
        } else if let Some(osc) = after.strip_prefix(']') {
            match osc_tail(osc) {
                Some(tail) => rest = tail,
                None => {
                    kept.push(']');
                    rest = osc;
                }
            }
        } else {
            kept.push('\x1b');
        }
    }
    kept.push_str(rest);
    kept.chars()
        .filter_map(|character| match character {
            '\t' | '\n' | '\r' => Some(' '),
            character if character.is_control() => None,
            character => Some(character),
        })
        .collect()
}

/// 完整 CSI 序列之后的位置：参数字节后跟一个 `0x40–0x7E` 终止字节。
fn csi_tail(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() && (0x20..=0x3f).contains(&bytes[index]) {
        index += 1;
    }
    match bytes.get(index) {
        Some(&final_byte) if (0x40..=0x7e).contains(&final_byte) => Some(&text[index + 1..]),
        _ => None,
    }
}

/// 完整 OSC 序列之后的位置：载荷直到 BEL 或 `ESC \\`。
fn osc_tail(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == 0x07 {
            return Some(&text[index + 1..]);
        }
        if bytes[index] == 0x1b && bytes.get(index + 1) == Some(&b'\\') {
            return Some(&text[index + 2..]);
        }
        index += 1;
    }
    None
}
