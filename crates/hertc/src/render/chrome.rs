//! 侧栏、tab bar 与状态行的布局和绘制。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use std::time::Instant;

use crate::agent::board::{AgentBoard, Attention};
use crate::config::StatusIndicatorStyle;
use crate::endpoint::{ClientEndpointId, EndpointState};
use crate::git::board::GitBoard;
use crate::git::probe::RepoFacts;
use crate::i18n;
use crate::input::copy_mode::CopyState;
use crate::input::keys::{Action, KeyMap};
use crate::input::modes::Mode;
use crate::render::hits::{Hits, TabHit};
use crate::render::layout::from_ratatui;
use crate::render::theme::Palette;
use crate::ui::tab_bar_status::TabBarSegment;
use crate::workspace::model::{Space, Workspace};
use hertc_agent::{Agent, agent_label};

/// 侧栏收起时占用的列数（`ui.sidebar_collapsed_mode = compact`）。
pub const COLLAPSED_SIDEBAR_WIDTH: u16 = 4;
/// tab bar 高度。
pub const TAB_BAR_HEIGHT: u16 = 1;
/// tab 的最小宽度（列）。
pub const MIN_TAB_WIDTH: u16 = 8;
/// 新 tab 按钮 ` + ` 的宽度（列）。
pub const NEW_TAB_WIDTH: u16 = 3;
/// tab 溢出时两侧滚动按钮 ` < ` / ` > ` 的宽度（列）。
pub const TAB_SCROLL_BUTTON_WIDTH: u16 = 3;
/// tab 条可滚动的最小宽度。
pub const MIN_TAB_STRIP_WIDTH: u16 =
    MIN_TAB_WIDTH + NEW_TAB_WIDTH + TAB_SCROLL_BUTTON_WIDTH.saturating_mul(2);
/// 状态行高度。
pub const STATUS_HEIGHT: u16 = 1;
/// 单列布局 header 的行数。
pub const MOBILE_HEADER_HEIGHT: u16 = 2;

/// 等人在回答的状态标记。
pub const MARKER_BLOCKED: &str = "!";
/// 处理中的状态标记。
pub const MARKER_WORKING: &str = "*";
/// 完成未查看的状态标记。
pub const MARKER_DONE: &str = "+";
/// 已查看空闲的状态标记。
pub const MARKER_IDLE: &str = "·";

/// 主区域切分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chrome {
    /// 侧栏；收起为 `hidden` 或终端过窄时为 `None`。
    pub sidebar: Option<Rect>,
    /// 侧栏是否处于收起呈现。
    pub sidebar_collapsed: bool,
    /// 单列布局下顶部的 header；宽布局为 `Rect::default()`。
    pub mobile_header: Rect,
    /// 顶部的 tab bar。
    pub tabs: Rect,
    /// 分屏内容区。
    pub content: Rect,
    /// 模式条所在行；内容区高度为 0 时为 `None`。
    pub mode_bar: Option<Rect>,
    /// 底部状态行。
    pub status: Rect,
}

/// 计算主区域切分所需的运行时参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutOptions {
    /// 侧栏是否展开；为 `false` 时按 `collapsed_mode` 呈现。
    pub sidebar_expanded: bool,
    /// 展开时的侧栏宽度（列）。
    pub sidebar_width: u16,
    /// 侧栏展开所需的终端最小宽度（列）。
    pub sidebar_min_width: u16,
    /// 收起时的呈现。
    pub collapsed_mode: crate::config::SidebarCollapsedMode,
    /// 终端宽度不大于该值时使用单列布局（列）。
    pub mobile_width_threshold: u16,
    /// 当前 space 的 tab 数。
    pub tab_count: usize,
    /// 只有一个 tab 时是否隐藏 tab bar。
    pub hide_tab_bar_when_single_tab: bool,
    /// tab bar 的位置。
    pub tab_bar_position: crate::config::TabBarPosition,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            sidebar_expanded: true,
            sidebar_width: 26,
            sidebar_min_width: 18,
            collapsed_mode: crate::config::SidebarCollapsedMode::Compact,
            mobile_width_threshold: crate::config::DEFAULT_MOBILE_WIDTH_THRESHOLD,
            tab_count: 2,
            hide_tab_bar_when_single_tab: false,
            tab_bar_position: crate::config::TabBarPosition::Top,
        }
    }
}

impl LayoutOptions {
    /// 侧栏展开、其余取缺省值。
    pub fn expanded() -> Self {
        Self::default()
    }

    /// 侧栏收起、其余取缺省值。
    pub fn collapsed() -> Self {
        Self {
            sidebar_expanded: false,
            ..Self::default()
        }
    }
}

/// 按窗口尺寸与侧栏参数计算各区域。
///
/// 侧栏占满整列高度；主区在侧栏右侧，tab bar 只在主区内，不压侧栏。
/// 模式条覆盖内容区最后一行，它是否出现由调用方决定画不画，不改变任何矩形。
/// 侧栏展开需要终端宽度不小于 `sidebar_min_width`，否则按收起处理；展开宽度
/// 不超过终端宽度减一列，保证内容区至少留一列。
pub fn layout(area: Rect, options: LayoutOptions) -> Chrome {
    if area.width <= options.mobile_width_threshold {
        let header_height = area.height.min(MOBILE_HEADER_HEIGHT);
        let header = Rect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: header_height,
        };
        let content = Rect {
            x: area.x,
            y: area.y + header_height,
            width: area.width,
            height: area.height.saturating_sub(header_height),
        };
        let mode_bar = (content.height > 0).then(|| Rect {
            x: content.x,
            y: content.y + content.height - 1,
            width: content.width,
            height: 1,
        });
        return Chrome {
            sidebar: None,
            sidebar_collapsed: !options.sidebar_expanded,
            mobile_header: header,
            tabs: Rect::default(),
            content,
            mode_bar,
            status: Rect::default(),
        };
    }
    let tabs_height = if area.height <= 1
        || (options.hide_tab_bar_when_single_tab && options.tab_count == 1)
    {
        0
    } else {
        TAB_BAR_HEIGHT.min(area.height)
    };
    let wide_enough = area.width >= options.sidebar_min_width;
    let expanded = options.sidebar_expanded && wide_enough;
    let collapsed = !options.sidebar_expanded;
    let sidebar_width = if expanded {
        options
            .sidebar_width
            .min(area.width.saturating_sub(1))
            .min(area.width)
    } else if !wide_enough {
        0
    } else {
        match options.collapsed_mode {
            crate::config::SidebarCollapsedMode::Compact => {
                COLLAPSED_SIDEBAR_WIDTH.min(area.width.saturating_sub(1))
            }
            crate::config::SidebarCollapsedMode::Hidden => 0,
        }
    };
    let sidebar = (sidebar_width > 0).then(|| Rect {
        x: area.x,
        y: area.y,
        width: sidebar_width,
        height: area.height,
    });
    let main_x = area.x + sidebar_width;
    let main_width = area.width.saturating_sub(sidebar_width);
    let content_height = area.height.saturating_sub(tabs_height);
    let tabs_y = match options.tab_bar_position {
        crate::config::TabBarPosition::Top => area.y,
        crate::config::TabBarPosition::Bottom => area.y + content_height,
    };
    let tabs = Rect {
        x: main_x,
        y: tabs_y,
        width: main_width,
        height: tabs_height,
    };
    let content_y = match options.tab_bar_position {
        crate::config::TabBarPosition::Top => area.y + tabs_height,
        crate::config::TabBarPosition::Bottom => area.y,
    };
    let content = Rect {
        x: main_x,
        y: content_y,
        width: main_width,
        height: content_height,
    };
    let mode_bar = (content_height > 0).then(|| Rect {
        x: content.x,
        y: content_y + content_height - 1,
        width: content.width,
        height: 1,
    });
    Chrome {
        sidebar,
        sidebar_collapsed: collapsed,
        mobile_header: Rect::default(),
        tabs,
        content,
        mode_bar,
        status: Rect::default(),
    }
}

/// 模式条文本：前缀等待态给 `PREFIX` 段，调整模式给 `RESIZE` 段，其余状态没有条。
pub fn mode_bar_text(mode: Mode, waiting_prefix: bool, map: &KeyMap) -> Option<String> {
    if waiting_prefix {
        return Some(prefix_bar_text(map));
    }
    match mode {
        Mode::Resize => Some(resize_bar_text()),
        Mode::Navigate => Some(navigate_bar_text(map)),
        // copy 模式条的文本取决于 copy 状态（选区、搜索提示），由
        // `mode_bar_text` 之外的 copy 入口提供。
        Mode::Copy => None,
        Mode::Normal | Mode::Locked | Mode::Overlay => None,
    }
}

// 模式条的字段、颜色和搜索区几何取自 herdr 0.9.5 client/shell/render.rs（Apache-2.0）。
fn rhs(map: &KeyMap, action: Action) -> String {
    map.prefix_rhs_label(action)
        .unwrap_or_else(|| i18n::text("unset", "未设置").into())
}

fn prefix_hints(map: &KeyMap, key: Style) -> Line<'static> {
    let prefix = map.prefix().map(|combo| combo.label()).unwrap_or_else(|| "ctrl+b".into());
    Line::from(vec![
        " ".into(), Span::styled("esc", key), i18n::text(" cancel  ", " 取消  ").into(),
        Span::styled(prefix, key), i18n::text(" send prefix  ", " 发送前缀  ").into(),
        Span::styled(rhs(map, Action::WorkspacePicker), key), i18n::text(" workspace nav  ", " workspace 导航  ").into(),
        Span::styled(rhs(map, Action::Help), key), i18n::text(" keybinds", " 快捷键").into(),
    ])
}

fn navigate_hints(map: &KeyMap, key: Style) -> Line<'static> {
    Line::from(vec![
        i18n::text(" esc back  ", " esc 返回  ").into(), Span::styled("↑/↓", key),
        i18n::text(" workspace  ", " workspace  ").into(),
        Span::styled("tab", key), i18n::text(" pane  ", " pane  ").into(),
        Span::styled(rhs(map, Action::Help), key), i18n::text(" keybinds", " 快捷键").into(),
    ])
}

fn resize_hints(key: Style) -> Line<'static> {
    Line::from(vec![
        "  ".into(), Span::styled("h/l", key), i18n::text(" width  ", " 宽度  ").into(),
        Span::styled("j/k", key), i18n::text(" height  ", " 高度  ").into(),
        Span::styled("esc", key), i18n::text(" done", " 完成").into(),
    ])
}

fn copy_hints(copy: &CopyState, key: Style) -> Line<'static> {
    let select = if copy.selection.is_some() {
        i18n::text(" selecting  ", " 选择中  ")
    } else {
        i18n::text(" select  ", " 选择  ")
    };
    let count = match copy.current {
        Some(index) => format!(" {}/{}", index + 1, copy.matches.len()),
        None if !copy.query.is_empty() => " 0/0".into(),
        None => String::new(),
    };
    let (exit, label) = if copy.query.is_empty() && copy.selection.is_none() {
        ("q/esc", i18n::text(" exit", " 退出"))
    } else {
        ("esc", i18n::text(" clear  q exit", " 清除  q 退出"))
    };
    Line::from(vec![
        " ".into(), Span::styled("h/j/k/l w/b/e { }", key), i18n::text(" move  ", " 移动  ").into(),
        Span::styled("/ ?", key), i18n::text(" search  ", " 搜索  ").into(), Span::styled("n/N", key),
        format!(" {}{count}  ", i18n::text("repeat", "重复")).into(), Span::styled("v/space", key), select.into(),
        Span::styled("y/enter", key), i18n::text(" copy  ", " 复制  ").into(), Span::styled(exit, key), label.into(),
    ])
}

fn search_footer() -> &'static str {
    i18n::text("  enter search  esc cancel", "  enter 搜索  esc 取消")
}

fn search_marker(direction: crate::selection::search::Direction) -> &'static str {
    match direction {
        crate::selection::search::Direction::Forward => "/",
        crate::selection::search::Direction::Backward => "?",
    }
}

/// 导航模式的键位提示。
pub fn navigate_bar_text(map: &KeyMap) -> String {
    format!("{} {}", i18n::text("NAVIGATE", "导航"), navigate_hints(map, Style::default()))
}

/// 调整模式的键位提示。
pub fn resize_bar_text() -> String {
    format!("{}{}", i18n::text("RESIZE", "调整"), resize_hints(Style::default()))
}

/// copy 模式的键位提示或未裁剪的搜索文本。
pub fn copy_bar_text(copy: &CopyState) -> String {
    if let Some(prompt) = &copy.prompt {
        return format!(
            "{} {}{}{}",
            i18n::text("COPY", "复制"),
            search_marker(prompt.direction),
            prompt.input.value(),
            search_footer()
        );
    }
    format!("{} {}", i18n::text("COPY", "复制"), copy_hints(copy, Style::default()))
}

/// 当前前缀及其第二键。
pub fn prefix_bar_text(map: &KeyMap) -> String {
    format!("{} {}", i18n::text("PREFIX", "前缀"), prefix_hints(map, Style::default()))
}

/// 绘制当前模式及生效键位。返回值决定本帧命中和遮挡。
pub fn render_mode_bar(
    frame: &mut Frame, rect: Rect, theme: &Palette, router: &crate::input::route::Router,
    copy: Option<&CopyState>, update_available: bool, endpoint_error: Option<&str>,
) -> bool {
    if rect.is_empty() { return false; }
    let base = Style::default().fg(theme.overlay0).bg(theme.panel_bg);
    let key = base.fg(theme.accent).add_modifier(Modifier::BOLD);
    let resize = router.stack().top() == Mode::Resize;
    let mode_style = key.fg(theme.fill_foreground()).bg(if resize { theme.mauve } else { theme.accent });
    let map = router.map();
    let (title, hints) = if let Some(error) = endpoint_error {
        (i18n::text(" ERROR ", " 错误 "), Line::from(format!(" {error}")))
    } else if let Some(copy) = copy {
        (i18n::text(" COPY ", " 复制 "), if copy.prompt.is_some() { Line::default() } else { copy_hints(copy, key) })
    } else if router.waiting_prefix() {
        (i18n::text(" PREFIX ", " 前缀 "), prefix_hints(map, key))
    } else {
        match router.stack().top() {
            Mode::Resize => (i18n::text(" RESIZE ", " 调整 "), resize_hints(key)),
            Mode::Navigate => (i18n::text(" NAVIGATE ", " 导航 "), navigate_hints(map, key)),
            _ => return false,
        }
    };
    frame.render_widget(ratatui::widgets::Clear, rect);
    let buf = frame.buffer_mut();
    buf.set_style(rect, base);
    let (x, _) = buf.set_stringn(rect.x, rect.y, title, usize::from(rect.width), mode_style);
    buf.set_line(x, rect.y, &hints, rect.right().saturating_sub(x));
    if endpoint_error.is_none() && let Some(prompt) = copy.and_then(|state| state.prompt.as_ref()) {
        if rect.width >= 8 { buf.set_string(rect.x + 7, rect.y, search_marker(prompt.direction), key); }
        let footer_text = search_footer();
        let footer = if rect.width >= 50 { footer_text.len() as u16 } else { 0 };
        let start = rect.x + rect.width.min(8);
        let field = Rect::new(start, rect.y, (rect.right() - start).saturating_sub(footer), 1);
        if let Some(cursor) = super::overlay::draw_editor(buf, field, &prompt.input, base.fg(theme.text)) {
            buf[cursor].set_style(base.fg(theme.panel_bg).bg(theme.text));
        }
        if footer > 0 { buf.set_string(rect.right() - footer, rect.y, footer_text, base); }
    }
    if update_available && router.stack().top() == Mode::Navigate {
        let label = i18n::text(" update ready", " 更新就绪");
        let width = rect.width.min(label.len() as u16);
        buf.set_stringn(rect.right() - width, rect.y, label, usize::from(width), key);
    }
    true
}

/// 绘制模式条：先清底再写一行文本，宽度不足时截断。
pub fn draw_mode_bar(frame: &mut Frame, rect: Rect, theme: &Palette, text: &str) {
    let style = Style::default().fg(theme.accent);
    frame.render_widget(ratatui::widgets::Clear, rect);
    frame.buffer_mut().set_stringn(
        rect.x,
        rect.y,
        format!(" {text}"),
        rect.width as usize,
        style,
    );
}

/// 在内容区右上角画一行状态横幅（诊断与瞬时消息），返回占用矩形。
///
/// 前置条件：`area` 是内容区。横幅贴右，超宽截断。
pub fn draw_status_banner(
    frame: &mut Frame,
    area: Rect,
    text: &str,
    theme: &Palette,
) -> Option<Rect> {
    if text.is_empty() || area.width == 0 || area.height == 0 {
        return None;
    }
    let width = text_width(text)
        .saturating_add(2)
        .min(usize::from(area.width)) as u16;
    let rect = Rect {
        x: area.x + area.width.saturating_sub(width),
        y: area.y,
        width,
        height: 1,
    };
    let style = Style::default()
        .fg(theme.fill_foreground())
        .bg(theme.yellow)
        .add_modifier(Modifier::BOLD);
    frame.render_widget(ratatui::widgets::Clear, rect);
    frame.buffer_mut().set_style(rect, style);
    frame.buffer_mut().set_stringn(
        rect.x,
        rect.y,
        format!(" {text} "),
        usize::from(rect.width),
        style,
    );
    Some(rect)
}

/// machine 状态的标记与颜色，供三个导航表面共用。
pub fn endpoint_status_presentation(status: &str, theme: &Palette) -> (&'static str, Color) {
    match status {
        "online" | "connected" => ("●", theme.green),
        "connecting" | "reconnecting" => ("◐", theme.yellow),
        "offline" | "unreachable" | "attention" => ("!", theme.red),
        _ => ("·", theme.overlay0),
    }
}

/// 状态标记；未知 agent 不显示标记。
pub fn attention_marker(attention: Attention) -> Option<&'static str> {
    match attention {
        Attention::Blocked => Some(MARKER_BLOCKED),
        Attention::Working => Some(MARKER_WORKING),
        Attention::Done => Some(MARKER_DONE),
        Attention::Idle => Some(MARKER_IDLE),
        Attention::Unknown => None,
    }
}

/// 按 `ui.status_indicators` 取状态图标：`dots` 为同形彩色点，`symbols` 区分状态。
/// 未知 agent 在两档里都是 `·`。
pub fn status_icon(attention: Attention, style: StatusIndicatorStyle) -> &'static str {
    match (style, attention) {
        (StatusIndicatorStyle::Dots, Attention::Blocked | Attention::Working | Attention::Done) => {
            "●"
        }
        (StatusIndicatorStyle::Dots, Attention::Idle) => "○",
        (StatusIndicatorStyle::Dots, Attention::Unknown) => "·",
        (StatusIndicatorStyle::Symbols, Attention::Blocked) => "×",
        (StatusIndicatorStyle::Symbols, Attention::Working) => "◐",
        (StatusIndicatorStyle::Symbols, Attention::Done) => "✓",
        (StatusIndicatorStyle::Symbols, Attention::Idle) => "○",
        (StatusIndicatorStyle::Symbols, Attention::Unknown) => "·",
    }
}

/// 状态颜色：等人取 `red`、工作中取 `yellow`、完成未查看取 `teal`、
/// 已查看空闲取 `green`；未知 agent 不取色。
pub fn attention_color(theme: &Palette, attention: Attention) -> Option<ratatui::style::Color> {
    match attention {
        Attention::Blocked => Some(theme.red),
        Attention::Working => Some(theme.yellow),
        Attention::Done => Some(theme.teal),
        Attention::Idle => Some(theme.green),
        Attention::Unknown => None,
    }
}

/// 状态的显示名；状态行、侧栏 token 与单列 header 共用一份文案。
pub fn attention_label(attention: Attention) -> &'static str {
    i18n::attention_label(attention)
}

/// 一个 pane 条目的文本：状态标记加 agent 名；未知 agent 只显示 pane 标识。
pub fn pane_entry_text(pane: &str, agent: Option<Agent>, attention: Attention) -> String {
    let marker = attention_marker(attention).unwrap_or(" ");
    let name = agent.map(agent_label).unwrap_or(pane);
    format!("{marker} {name}")
}

/// 一个 tab 的标记文本：聚合状态标记，焦点 tab 沿用方括号样式。
pub fn tab_label_text(label: &str, attention: Attention, focused: bool) -> String {
    let marker = attention_marker(attention).unwrap_or("");
    if focused {
        format!("[{label}{marker}]")
    } else {
        format!("{label}{marker}")
    }
}

fn tab_panes(tab: &crate::workspace::model::Tab) -> Vec<&str> {
    let mut panes = Vec::new();
    tab.tree.panes(&mut panes);
    panes.into_iter().map(|(pane, _)| pane).collect()
}

/// 显示 git 文本所需的输入。
#[derive(Clone, Copy)]
pub struct GitView<'a> {
    /// 事实板。
    pub board: &'a GitBoard,
    /// `[ui] git` 开关。
    pub enabled: bool,
    /// 取事实用的当前时间。
    pub now: Instant,
}

/// tab bar 里一个 tab 的显示状态。
struct TabBarEntry {
    /// 标签文本；zoom 时已带 ` Z`。
    label: String,
    /// 是否为焦点 tab。
    focused: bool,
    /// 标签是否来自手动命名。
    custom_label: bool,
}

/// 每个 tab 占的列数：标签宽度加四列内边距，至少 [`MIN_TAB_WIDTH`]。
fn tab_width(label: &str) -> usize {
    text_width(label)
        .saturating_add(4)
        .max(usize::from(MIN_TAB_WIDTH))
}

/// 每个 tab 的显示状态；zoom 的 tab 在标签后加 ` Z`。
fn tab_bar_entries(space: &Space, active_tab: usize) -> Vec<TabBarEntry> {
    space
        .tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| TabBarEntry {
            label: if tab.zoomed {
                format!("{} Z", tab.label)
            } else {
                tab.label.clone()
            },
            focused: index == active_tab,
            custom_label: tab.custom_label,
        })
        .collect()
}

/// 文本占的列数。
fn text_width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

/// 状态里的 git 事实：分支名后接非零的领先/落后。
fn status_facts_text(facts: &RepoFacts) -> Option<String> {
    let mut text = facts.branch_or_sha()?.to_owned();
    if let Some(ahead) = facts.ahead.filter(|ahead| *ahead > 0) {
        text.push_str(&format!(" ↑{ahead}"));
    }
    if let Some(behind) = facts.behind.filter(|behind| *behind > 0) {
        text.push_str(&format!(" ↓{behind}"));
    }
    Some(text)
}

/// tab 条的滚动状态，跨帧保留。
#[derive(Debug, Clone, Default)]
pub struct TabBarState {
    /// 条上第一个可见 tab 的下标。
    pub scroll: usize,
    /// 焦点 tab 变化时把它摆到条中央。
    reveal_focused: bool,
    /// 上一帧的焦点 tab，用来发现焦点切换。
    focused: Option<String>,
}

impl TabBarState {
    /// 记录焦点 tab；切换时请求一次居中。
    fn track_focus(&mut self, tab: Option<&str>) {
        let tab = tab.map(str::to_string);
        if self.focused != tab {
            self.focused = tab;
            self.reveal_focused = true;
        }
    }
}

/// 一帧 tab bar 的完整布局：tab 条、滚动按钮、新建按钮、右侧段与每个 tab 的命中矩形。
///
/// 绘制与命中共用这一份结果，不再各自重算 tab 条或右侧段。
#[derive(Debug, Clone, Default)]
pub struct TabBarLayout {
    /// 左侧 tab 条的矩形。
    pub strip: Rect,
    /// 每个 tab 的矩形、标识和标签，顺序与 tab 条一致。
    pub tabs: Vec<(Rect, String, Span<'static>)>,
    /// 完整顺序的首尾 tab 是否可见。
    pub first_tab_visible: bool,
    pub last_tab_visible: bool,
    /// 右侧段每个条目的矩形与文本；为空表示整段收起。
    pub status: Vec<(Rect, TabBarSegment)>,
    /// 右侧段条目之间的分隔符矩形与文本；不参与命中。
    pub separators: Vec<(Rect, String)>,
    /// 末尾的新建 tab 按钮 ` + `。
    pub new_tab: Option<Rect>,
    /// 左侧滚动按钮 ` < `；只在溢出且开启鼠标捕获时出现。
    pub scroll_left: Option<Rect>,
    /// 右侧滚动按钮 ` > `；只在溢出且开启鼠标捕获时出现。
    pub scroll_right: Option<Rect>,
    /// 两端被裁掉时的 `…` 指示矩形与文本。
    pub ellipsis: Vec<(Rect, &'static str)>,
    /// 左侧滚动按钮是否还能往前滚；决定按钮的明暗。
    pub scroll_left_active: bool,
    /// 右侧滚动按钮是否还能往后滚；决定按钮的明暗。
    pub scroll_right_active: bool,
}

/// 右侧段占的列数：各条目显示宽度加分隔符。
fn status_width(segments: &[TabBarSegment], separator: &str) -> usize {
    let content: usize = segments
        .iter()
        .map(|segment| text_width(&segment.text))
        .sum();
    let separator_width = text_width(separator);
    let separators = segments.len().saturating_sub(1);
    content.saturating_add(separator_width.saturating_mul(separators))
}

/// 每个 tab 的期望宽度（列）。
fn desired_widths(entries: &[TabBarEntry]) -> Vec<u16> {
    entries
        .iter()
        .map(|entry| tab_width(&entry.label).min(usize::from(u16::MAX)) as u16)
        .collect()
}

/// 条上最长的完整可见后缀的起点：让最后一个 tab 尽量整块可见。
fn max_tab_scroll(widths: &[u16], available: u16) -> usize {
    let Some((&last, preceding)) = widths.split_last() else {
        return 0;
    };
    let mut start = preceding.len();
    let mut used = u32::from(last);
    for width in preceding.iter().rev() {
        let required = used + 1 + u32::from(*width);
        if required > u32::from(available) {
            break;
        }
        used = required;
        start -= 1;
    }
    start
}

/// 把焦点 tab 摆到条中央的起点。
fn centered_tab_scroll(focused: usize, widths: &[u16], available: u16) -> usize {
    let mut best = focused;
    let mut best_distance = u16::MAX;
    for start in 0..=focused {
        let before = widths
            .iter()
            .copied()
            .enumerate()
            .skip(start)
            .take(focused.saturating_sub(start))
            .fold(0u16, |width, (_, tab)| width.saturating_add(tab.saturating_add(1)));
        if before >= available {
            continue;
        }
        let focused_width = widths[focused].min(available.saturating_sub(before));
        let center = before.saturating_mul(2).saturating_add(focused_width);
        let distance = center.abs_diff(available);
        if distance <= best_distance {
            best_distance = distance;
            best = start;
        }
    }
    best
}

/// tab 条的布局：按显示列宽给右侧段留位置，剩余宽度放 tab 条。
///
/// 前置条件：`rect` 是本帧 tab bar 的矩形。`width - (右侧段 + 1 列) >= MIN_TAB_STRIP_WIDTH`
/// 时右侧段出现，否则整行交回 tab 条。放不下时从右沿裁切，开启鼠标捕获时
/// 两端各让出三列放 ` < ` / ` > `，末尾留三列放 ` + `。
#[allow(clippy::too_many_arguments)]
pub fn tab_bar_layout(
    space: &Space,
    active_tab: usize,
    rect: Rect,
    mouse_chrome: bool,
    state: &mut TabBarState,
    theme: &Palette,
    segments: &[TabBarSegment],
    separator: &str,
) -> TabBarLayout {
    if rect.height == 0 || rect.width == 0 {
        return TabBarLayout::default();
    }
    let total = usize::from(rect.width);
    let status_w = status_width(segments, separator);
    let show_status = status_w > 0
        && total.saturating_sub(status_w.saturating_add(1)) >= usize::from(MIN_TAB_STRIP_WIDTH);
    let content_width = if show_status {
        total.saturating_sub(status_w + 1)
    } else {
        total
    };
    let entries = tab_bar_entries(space, active_tab);
    state.track_focus(space.tabs.get(active_tab).map(|tab| tab.id.as_str()));
    let widths = desired_widths(&entries);
    let new_tab_width = if mouse_chrome { NEW_TAB_WIDTH } else { 0 };
    let desired_total = widths
        .iter()
        .copied()
        .fold(0u16, u16::saturating_add)
        .saturating_add(entries.len().saturating_sub(1).min(u16::MAX as usize) as u16)
        .saturating_add(new_tab_width);
    let overflow = usize::from(desired_total) > content_width
        && (!mouse_chrome || content_width >= usize::from(MIN_TAB_STRIP_WIDTH));
    let available = if overflow && mouse_chrome {
        content_width
            .saturating_sub(usize::from(NEW_TAB_WIDTH))
            .saturating_sub(usize::from(TAB_SCROLL_BUTTON_WIDTH).saturating_mul(2))
    } else {
        content_width.saturating_sub(usize::from(new_tab_width))
    };
    let available_u16 = available.min(u16::MAX as usize) as u16;
    let max_scroll = max_tab_scroll(&widths, available_u16);
    if !overflow {
        state.scroll = 0;
    } else if state.reveal_focused {
        state.scroll = centered_tab_scroll(
            active_tab.min(entries.len().saturating_sub(1)),
            &widths,
            available_u16,
        )
        .min(max_scroll);
    } else {
        state.scroll = state.scroll.min(max_scroll);
    }
    state.reveal_focused = false;

    let content_x = rect.x;
    let content_right = rect.x.saturating_add(content_width as u16);
    let mut tabs = Vec::new();
    let mut scroll_left = None;
    let mut scroll_right = None;
    let mut ellipsis = Vec::new();
    let mut x = content_x;
    let tab_right = if overflow && mouse_chrome {
        // 左侧按钮先占位，tab 条从它右边开始。
        scroll_left = Some(Rect {
            x: content_x,
            y: rect.y,
            width: TAB_SCROLL_BUTTON_WIDTH.min(content_width as u16),
            height: rect.height,
        });
        x = x.saturating_add(TAB_SCROLL_BUTTON_WIDTH);
        content_right
            .saturating_sub(NEW_TAB_WIDTH)
            .saturating_sub(TAB_SCROLL_BUTTON_WIDTH)
    } else {
        content_right.saturating_sub(new_tab_width)
    };

    let mut first_visible = None;
    let mut last_visible = None;
    for (index, entry) in entries.iter().enumerate().skip(state.scroll) {
        let desired = widths[index];
        let remaining = tab_right.saturating_sub(x);
        let width = desired.min(remaining);
        if width == 0 {
            break;
        }
        let padding = usize::from(width).saturating_sub(text_width(&entry.label));
        let left = padding / 2;
        let right = padding - left;
        let style = if entry.focused {
            Style::default()
                .fg(theme.accent_foreground())
                .bg(theme.accent)
                .add_modifier(if entry.custom_label {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                })
        } else if entry.custom_label {
            Style::default().fg(theme.overlay1).bg(theme.surface0)
        } else {
            Style::default().fg(theme.overlay0).bg(theme.surface0)
        };
        tabs.push((
            Rect {
                x,
                y: rect.y,
                width,
                height: rect.height,
            },
            space.tabs[index].id.clone(),
            Span::styled(format!("{:left$}{}{:right$}", "", entry.label, ""), style),
        ));
        first_visible.get_or_insert(index);
        last_visible = Some(index);
        x = x.saturating_add(width).saturating_add(1);
        if width < desired {
            break;
        }
    }

    let mut new_tab = None;
    if overflow && mouse_chrome {
        scroll_right = Some(Rect {
            x: tab_right,
            y: rect.y,
            width: TAB_SCROLL_BUTTON_WIDTH,
            height: rect.height,
        });
        new_tab = Some(Rect {
            x: tab_right.saturating_add(TAB_SCROLL_BUTTON_WIDTH),
            y: rect.y,
            width: content_right
                .saturating_sub(tab_right.saturating_add(TAB_SCROLL_BUTTON_WIDTH))
                .min(NEW_TAB_WIDTH),
            height: rect.height,
        });
    } else if mouse_chrome {
        new_tab = Some(Rect {
            x: x.min(content_right),
            y: rect.y,
            width: content_right.saturating_sub(x).min(NEW_TAB_WIDTH),
            height: rect.height,
        });
    }

    if first_visible.is_some_and(|index| index > 0) {
        let ellipsis_x = scroll_left
            .map(|rect| rect.x.saturating_add(rect.width))
            .unwrap_or(content_x);
        if ellipsis_x < content_right {
            ellipsis.push((
                Rect {
                    x: ellipsis_x,
                    y: rect.y,
                    width: 1,
                    height: rect.height,
                },
                "…",
            ));
        }
    }
    if last_visible.is_some_and(|index| index + 1 < entries.len()) {
        let ellipsis_x = match scroll_right {
            Some(rect) => rect.x.saturating_sub(1),
            None => content_right.saturating_sub(1),
        };
        if ellipsis_x >= content_x && ellipsis_x < content_right {
            ellipsis.push((
                Rect {
                    x: ellipsis_x,
                    y: rect.y,
                    width: 1,
                    height: rect.height,
                },
                "…",
            ));
        }
    }

    let mut status = Vec::new();
    let mut separators = Vec::new();
    if show_status {
        let separator_width = text_width(separator);
        let mut sx = rect
            .x
            .saturating_add(rect.width)
            .saturating_sub(status_w as u16);
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 && separator_width > 0 {
                separators.push((
                    Rect {
                        x: sx,
                        y: rect.y,
                        width: separator_width as u16,
                        height: rect.height,
                    },
                    separator.to_string(),
                ));
                sx = sx.saturating_add(separator_width as u16);
            }
            let width = text_width(&segment.text) as u16;
            status.push((
                Rect {
                    x: sx,
                    y: rect.y,
                    width,
                    height: rect.height,
                },
                segment.clone(),
            ));
            sx = sx.saturating_add(width);
        }
    }

    TabBarLayout {
        strip: Rect {
            width: content_width as u16,
            ..rect
        },
        tabs,
        first_tab_visible: first_visible == Some(0),
        last_tab_visible: last_visible.is_some_and(|index| index + 1 == entries.len()),
        status,
        separators,
        new_tab,
        scroll_left,
        scroll_right,
        ellipsis,
        scroll_left_active: overflow && state.scroll > 0,
        scroll_right_active: overflow && state.scroll < max_scroll,
    }
}

/// 绘制侧栏、tab bar 与状态行，返回本帧画出的表面矩形。
#[allow(clippy::too_many_arguments)]
pub fn draw(
    frame: &mut Frame,
    chrome: Chrome,
    tab_bar: &TabBarLayout,
    workspace: &Workspace,
    active_space: usize,
    active_tab: usize,
    theme: &Palette,
    board: &AgentBoard,
    git: GitView<'_>,
    records: &std::collections::BTreeMap<String, hc_proto::terminal::Terminal>,
    sidebar_config: &crate::config::sidebar::SidebarConfig,
    sidebar_section_split: f32,
    sidebar_scroll: &mut crate::render::sidebar::Scroll,
    navigate_selected: Option<&str>,
    status_indicators: crate::config::StatusIndicatorStyle,
    agent_panel_sort: crate::config::AgentPanelSort,
    endpoints: Option<(&[EndpointState], &ClientEndpointId)>,
    menu_attention: bool,
) -> Hits {
    let sidebar = chrome.sidebar.filter(|rect| !rect.is_empty());
    let mut hits = if let Some(sidebar) = sidebar {
        let facts = crate::render::sidebar::SidebarFacts {
            workspace,
            active_space,
            board,
            git: git.board,
            git_enabled: git.enabled,
            now: git.now,
            records,
            theme,
            config: sidebar_config,
            navigate_selected,
            menu_attention,
            status_indicators,
            agent_panel_sort,
        };
        if chrome.sidebar_collapsed {
            crate::render::sidebar::render_collapsed(
                frame,
                sidebar,
                &facts,
                active_tab,
                sidebar_scroll,
                endpoints,
            )
        } else {
            crate::render::sidebar::render(
                frame,
                sidebar,
                &facts,
                active_tab,
                sidebar_section_split,
                sidebar_scroll,
                endpoints,
            )
        }
    } else {
        Hits::default()
    };

    if !chrome.tabs.is_empty() {
        hits.tab_bar = Some(from_ratatui(chrome.tabs));
        hits.tab_strip = Some(from_ratatui(tab_bar.strip));
        hits.first_tab_visible = tab_bar.first_tab_visible;
        hits.last_tab_visible = tab_bar.last_tab_visible;
        let buffer = frame.buffer_mut();
        buffer.set_style(chrome.tabs, Style::default().bg(theme.panel_bg));
        for (rect, tab, label) in &tab_bar.tabs {
            buffer.set_stringn(
                rect.x,
                rect.y,
                label.content.as_ref(),
                usize::from(rect.width),
                label.style,
            );
            hits.tabs.push(TabHit {
                rect: from_ratatui(*rect),
                tab: tab.clone(),
            });
        }
        for (rect, text) in &tab_bar.separators {
            frame.buffer_mut().set_stringn(
                rect.x,
                rect.y,
                text.clone(),
                rect.width as usize,
                Style::default().fg(theme.overlay0).bg(theme.panel_bg),
            );
        }
        for (rect, text) in &tab_bar.ellipsis {
            frame.buffer_mut().set_stringn(
                rect.x,
                rect.y,
                *text,
                usize::from(rect.width),
                Style::default().fg(theme.overlay0).bg(theme.panel_bg),
            );
        }
        if let Some(rect) = tab_bar.scroll_left {
            hits.tab_scroll_left = Some(from_ratatui(rect));
            frame.buffer_mut().set_stringn(
                rect.x,
                rect.y,
                " < ",
                usize::from(rect.width),
                Style::default()
                    .fg(if tab_bar.scroll_left_active {
                        theme.overlay1
                    } else {
                        theme.overlay0
                    })
                    .bg(theme.surface0),
            );
        }
        if let Some(rect) = tab_bar.scroll_right {
            hits.tab_scroll_right = Some(from_ratatui(rect));
            frame.buffer_mut().set_stringn(
                rect.x,
                rect.y,
                " > ",
                usize::from(rect.width),
                Style::default()
                    .fg(if tab_bar.scroll_right_active {
                        theme.overlay1
                    } else {
                        theme.overlay0
                    })
                    .bg(theme.surface0),
            );
        }
        if let Some(new_tab) = tab_bar.new_tab.filter(|rect| rect.width > 0) {
            hits.new_tab = Some(from_ratatui(new_tab));
            frame.buffer_mut().set_stringn(
                new_tab.x,
                new_tab.y,
                " + ",
                usize::from(new_tab.width),
                Style::default().fg(theme.overlay1).bg(theme.panel_bg),
            );
        }
        for (rect, segment) in &tab_bar.status {
            let style = if segment.accent {
                Style::default()
                    .fg(theme.accent_foreground())
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.overlay1).bg(theme.panel_bg)
            };
            frame.buffer_mut().set_stringn(
                rect.x,
                rect.y,
                segment.text.clone(),
                rect.width as usize,
                style,
            );
        }
    }

    let focused_tab = workspace
        .spaces
        .get(active_space)
        .and_then(|space| space.tabs.get(active_tab));
    let focused_pane = focused_tab.map(|tab| tab.focus.clone());
    let focused_entry = focused_pane
        .as_ref()
        .and_then(|pane| board.get(pane).map(|entry| (pane.clone(), entry.clone())));
    let mut spans: Vec<Span<'static>> = Vec::new();
    match focused_entry {
        Some((_, entry)) if entry.agent.is_some() => {
            let attention = entry.attention();
            spans.push(Span::styled(
                format!(
                    "{} · {}",
                    entry.agent.map(agent_label).unwrap_or(""),
                    attention_label(attention)
                ),
                Style::default().fg(attention_color(theme, attention).unwrap_or(theme.subtext0)),
            ));
        }
        _ => {
            let spaces = workspace.spaces.len();
            let panes = workspace
                .spaces
                .iter()
                .flat_map(|space| space.tabs.iter())
                .map(|tab| tab_panes(tab).len())
                .sum::<usize>();
            spans.push(Span::styled(
                match i18n::language() {
                    i18n::Language::En => format!("{spaces} spaces · {panes} panes"),
                    i18n::Language::ZhHans => format!("{spaces} 个 space · {panes} 个 pane"),
                },
                Style::default().fg(theme.subtext0),
            ));
        }
    }
    if git.enabled {
        if let Some(pane) = focused_pane.as_deref() {
            if let Some(facts) = git.board.facts(pane) {
                if let Some(text) = status_facts_text(facts) {
                    spans.push(Span::styled(
                        format!(" · {text}"),
                        Style::default().fg(theme.subtext0),
                    ));
                }
            }
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), chrome.status);
    if !chrome.status.is_empty() {
        hits.status = Some(from_ratatui(chrome.status));
    }
    hits
}
