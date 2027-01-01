//! 配置：默认值、herdr 配置文件、覆盖顺序与诊断。

pub mod prefs;
pub mod reload;
pub mod sidebar;
pub mod tab_bar;
pub mod theme;
pub mod write;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crossterm::event::KeyModifiers;
use ratatui::style::Color;

/// 通知投递通道。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastDelivery {
    /// 不投递。
    #[default]
    Off,
    /// 只在 TUI 内画卡片。
    Herdr,
    /// 写外层终端的通知序列。
    Terminal,
    /// 调用桌面通知。
    System,
}

/// pane 边框绘制档位（`ui.pane_borders`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaneBorders {
    /// 只有多个 pane 时画边框。
    #[default]
    Auto,
    /// 只有一个 pane 也画边框。
    Always,
    /// 不画边框。
    Off,
}

impl PaneBorders {
    /// 是否绘制任何 pane 边框。
    pub fn draws(self) -> bool {
        !matches!(self, PaneBorders::Off)
    }

    /// 给定 pane 个数时是否画边框。
    pub fn shows(self, multi_pane: bool) -> bool {
        self.draws() && (multi_pane || matches!(self, PaneBorders::Always))
    }
}

/// 侧栏收起时的呈现（`ui.sidebar_collapsed_mode`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarCollapsedMode {
    /// 只留一列标记。
    #[default]
    Compact,
    /// 完全让出列。
    Hidden,
}

/// tab bar 的位置（`ui.tab_bar_position`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabBarPosition {
    /// 内容区上方。
    #[default]
    Top,
    /// 内容区下方、状态行之上。
    Bottom,
}

/// `in herdr` 卡片贴的角。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HerdrPosition {
    /// 左上。
    TopLeft,
    /// 右上。
    TopRight,
    /// 左下。
    BottomLeft,
    /// 右下。
    #[default]
    BottomRight,
}

/// 复制反馈卡片贴的边。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClipboardPosition {
    /// 左上。
    TopLeft,
    /// 上中。
    TopCenter,
    /// 右上。
    TopRight,
    /// 左下。
    BottomLeft,
    /// 下中。
    #[default]
    BottomCenter,
    /// 右下。
    BottomRight,
}

/// `ui.host_cursor` 选择的宿主光标呈现方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HostCursorModeConfig {
    #[default]
    Auto,
    Native,
    Drawn,
}

impl HostCursorModeConfig {
    pub fn should_draw(self) -> bool {
        match self {
            Self::Auto => crate::host::running_inside_wsl(),
            Self::Native => false,
            Self::Drawn => true,
        }
    }
}

/// pane 里图像的呈现方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Graphics {
    /// 不呈现图像，占位符单元格按空白显示。
    Off,
    /// 用 kitty 图像协议呈现。
    #[default]
    Kitty,
}

/// agent 面板的排序方式（`ui.agent_panel_sort`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPanelSort {
    /// 按结构顺序呈现 agent。
    #[default]
    Spaces,
    /// 按注意力优先级再按变化时间排序。
    Priority,
}

/// 状态标记的图形档位（`ui.status_indicators`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusIndicatorStyle {
    /// 同形彩色点。
    #[default]
    Dots,
    /// 区分状态的符号。
    Symbols,
}

/// 用户确认后写入共享配置的值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigEdit<'a> {
    /// 已完成 Onboarding。
    Onboarding,
    /// 选中的内置主题。
    Theme(&'a str),
    /// 状态图标档位。
    StatusIndicators(StatusIndicatorStyle),
    /// 声音开关。
    Sound(bool),
    /// toast 投递通道。
    ToastDelivery(ToastDelivery),
    /// 界面文字的语言。
    Language(crate::i18n::Language),
}

/// 一条 `[[keys.command]]`：一个组合键与它执行的命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEntry {
    /// 键位写法，与 `[keys]` 的动作键位同形。
    pub key: String,
    /// 命令整行，或 `plugin_action` 的动作限定名。
    pub command: String,
    /// 命令类型。
    pub kind: CommandKind,
    /// 帮助与状态行里的描述。
    pub description: Option<String>,
    /// `popup` 的宽度写法。
    pub width: Option<String>,
    /// `popup` 的高度写法。
    pub height: Option<String>,
}

/// `[[keys.command]]` 的类型（`type`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommandKind {
    /// 在聚焦 pane 所属机器的后台 shell 执行。
    #[default]
    Shell,
    /// 在当前 tab 的临时 zoom pane 里执行。
    Pane,
    /// 在浮层终端里执行。
    Popup,
    /// 派发插件的动作。
    PluginAction,
}

impl CommandKind {
    /// 配置里的取值。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Pane => "pane",
            Self::Popup => "popup",
            Self::PluginAction => "plugin_action",
        }
    }

    /// 解析配置里的取值。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "shell" => Some(Self::Shell),
            "pane" => Some(Self::Pane),
            "popup" => Some(Self::Popup),
            "plugin_action" => Some(Self::PluginAction),
            _ => None,
        }
    }
}

/// 单个 agent 的声音开关。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentSound {
    /// 跟随 `ui.sound.enabled`。
    #[default]
    Default,
    /// 跟随 `ui.sound.enabled`。
    On,
    /// 该 agent 不发声。
    Off,
}

/// `ui.toast.delay_seconds` 的上限（秒）。
pub const MAX_TOAST_DELAY_SECONDS: u64 = 3600;

/// `[ui.toast]` 参数。
#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    /// 投递通道。
    pub delivery: ToastDelivery,
    /// 投递前等待的秒数；`finished` 也在这段时间里做完成证据复查。
    pub delay_seconds: u64,
    /// `in herdr` 卡片贴的角。
    pub herdr_position: HerdrPosition,
    /// 复制成功后是否显示反馈卡片。
    pub clipboard_enabled: bool,
    /// 复制反馈卡片贴的边。
    pub clipboard_position: ClipboardPosition,
}

impl Default for Toast {
    fn default() -> Self {
        Self {
            delivery: ToastDelivery::Off,
            delay_seconds: 1,
            herdr_position: HerdrPosition::BottomRight,
            clipboard_enabled: true,
            clipboard_position: ClipboardPosition::BottomCenter,
        }
    }
}

/// `[ui.sound.agents]` 的键与 agent 的对应。
pub const AGENT_SOUND_KEYS: [(&str, hertc_agent::Agent); 22] = [
    ("pi", hertc_agent::Agent::Pi),
    ("claude", hertc_agent::Agent::Claude),
    ("codex", hertc_agent::Agent::Codex),
    ("gemini", hertc_agent::Agent::Gemini),
    ("cursor", hertc_agent::Agent::Cursor),
    ("devin", hertc_agent::Agent::Devin),
    ("agy", hertc_agent::Agent::Antigravity),
    ("cline", hertc_agent::Agent::Cline),
    ("open_code", hertc_agent::Agent::OpenCode),
    ("github_copilot", hertc_agent::Agent::GithubCopilot),
    ("kimi", hertc_agent::Agent::Kimi),
    ("kiro", hertc_agent::Agent::Kiro),
    ("droid", hertc_agent::Agent::Droid),
    ("amp", hertc_agent::Agent::Amp),
    ("grok", hertc_agent::Agent::Grok),
    ("hermes", hertc_agent::Agent::Hermes),
    ("kilo", hertc_agent::Agent::Kilo),
    ("qodercli", hertc_agent::Agent::Qodercli),
    ("qwen", hertc_agent::Agent::Qwen),
    ("letta", hertc_agent::Agent::Letta),
    ("maki", hertc_agent::Agent::Maki),
    ("muse", hertc_agent::Agent::Muse),
];

/// `[ui.sound]` 参数。
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    /// 是否发声。
    pub enabled: bool,
    /// 所有通知用的 mp3；已按配置文件目录解析成绝对路径。
    pub path: Option<PathBuf>,
    /// `finished` 用的 mp3。
    pub done_path: Option<PathBuf>,
    /// `needs attention` 用的 mp3。
    pub request_path: Option<PathBuf>,
    /// `[ui.sound.agents]` 的设置。
    pub agents: BTreeMap<String, AgentSound>,
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            enabled: true,
            path: None,
            done_path: None,
            request_path: None,
            agents: BTreeMap::new(),
        }
    }
}

impl Sound {
    /// 该 agent 是否允许发声。
    pub fn allows(&self, agent: Option<hertc_agent::Agent>) -> bool {
        if !self.enabled {
            return false;
        }
        !matches!(self.setting(agent), AgentSound::Off)
    }

    /// 该 agent 的设置；没有配置时为缺省。
    pub fn setting(&self, agent: Option<hertc_agent::Agent>) -> AgentSound {
        let Some(agent) = agent else {
            return AgentSound::Default;
        };
        AGENT_SOUND_KEYS
            .iter()
            .find(|(_, candidate)| *candidate == agent)
            .and_then(|(key, _)| self.agents.get(*key).copied())
            .unwrap_or_default()
    }
}

/// 界面参数。
#[derive(Debug, Clone, PartialEq)]
pub struct Ui {
    /// `ui.accent` 的非缺省覆盖。缺省 `cyan` 使用基础主题的 accent。
    pub accent: Option<Color>,
    /// 外层终端原生光标或反显单元格。
    pub host_cursor: HostCursorModeConfig,
    /// 外层终端回焦时重新绘制整帧。
    pub redraw_on_focus_gained: bool,
    /// pane 边框档位。
    pub pane_borders: PaneBorders,
    /// 是否画内容区外沿的边框。
    pub pane_outer_borders: bool,
    /// 相邻 pane 之间是否保留分隔列。
    pub pane_gaps: bool,
    /// 边框上是否显示 agent 名。
    pub show_agent_labels_on_pane_borders: bool,
    /// 侧栏展开宽度（列）。
    pub sidebar_width: u16,
    /// 侧栏宽度下限（列）。
    pub sidebar_min_width: u16,
    /// 侧栏宽度上限（列）。
    pub sidebar_max_width: u16,
    /// 侧栏收起时的呈现。
    pub sidebar_collapsed_mode: SidebarCollapsedMode,
    /// 终端宽度不大于该值时使用单列布局（列）。
    pub mobile_width_threshold: u16,
    /// 当前 space 只有一个 tab 时是否隐藏 tab bar。
    pub hide_tab_bar_when_single_tab: bool,
    /// tab bar 的位置。
    pub tab_bar_position: TabBarPosition,
    /// tab bar 右侧条目。
    pub tab_bar_right: Vec<tab_bar::TabBarRightEntry>,
    /// 右侧条目之间的分隔符。
    pub tab_bar_right_separator: String,
    /// 外层终端窗口标题模板；空串关闭。
    pub window_title: String,
    /// 是否启用鼠标上报。
    pub mouse_capture: bool,
    /// 右键透传的修饰键集合；空表示不启用透传。
    pub right_click_passthrough_modifier: Option<KeyModifiers>,
    /// 新建 tab 前是否先询问名称。
    pub prompt_new_tab_name: bool,
    /// 新建 workspace 前是否先询问名称。
    pub prompt_new_workspace_name: bool,
    /// 是否显示 git 事实。
    pub git: bool,
    /// 关闭 space、最后一个 tab 或最后一个 pane 前是否确认。
    pub confirm_close: bool,
    /// pane 右侧是否保留滚动条那一列。
    pub pane_scrollbars: bool,
    /// 滚轮一格滚动多少行。
    pub mouse_scroll_lines: usize,
    /// 鼠标拖拽与双击选出文本后是否立即复制。
    pub copy_on_select: bool,
    /// 通知投递参数。
    pub toast: Toast,
    /// 通知声音参数。
    pub sound: Sound,
    /// pane 里图像的呈现方式。
    pub graphics: Graphics,
    /// 单元格像素尺寸。未设置时使用宿主提供的尺寸。
    pub graphics_cell_px: Option<(u32, u32)>,
    /// 侧栏行组成与 token 样式。
    pub sidebar: sidebar::SidebarConfig,
    /// 启动时侧栏是否收起（`ui.sidebar_start_collapsed`）。
    pub sidebar_start_collapsed: bool,
    /// agent 面板的排序方式。
    pub agent_panel_sort: AgentPanelSort,
    /// 状态标记的图形档位。
    pub status_indicators: StatusIndicatorStyle,
    /// 界面文字的语言（`ui.language`）；没写该键时跟随环境。
    pub language: crate::i18n::Language,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            accent: None,
            host_cursor: HostCursorModeConfig::Auto,
            redraw_on_focus_gained: true,
            pane_borders: PaneBorders::Auto,
            pane_outer_borders: true,
            pane_gaps: true,
            show_agent_labels_on_pane_borders: false,
            sidebar_width: 26,
            sidebar_min_width: 18,
            sidebar_max_width: 36,
            sidebar_collapsed_mode: SidebarCollapsedMode::Compact,
            mobile_width_threshold: DEFAULT_MOBILE_WIDTH_THRESHOLD,
            hide_tab_bar_when_single_tab: false,
            tab_bar_position: TabBarPosition::Top,
            tab_bar_right: Vec::new(),
            tab_bar_right_separator: tab_bar::DEFAULT_SEPARATOR.to_string(),
            window_title: crate::render::title::DEFAULT_TEMPLATE.to_string(),
            mouse_capture: true,
            right_click_passthrough_modifier: None,
            prompt_new_tab_name: true,
            prompt_new_workspace_name: false,
            git: true,
            confirm_close: true,
            pane_scrollbars: true,
            mouse_scroll_lines: 3,
            copy_on_select: true,
            toast: Toast::default(),
            sound: Sound::default(),
            graphics: Graphics::default(),
            graphics_cell_px: None,
            sidebar: sidebar::SidebarConfig::default(),
            sidebar_start_collapsed: false,
            agent_panel_sort: AgentPanelSort::Spaces,
            status_indicators: StatusIndicatorStyle::Dots,
            language: crate::i18n::Language::detect(),
        }
    }
}

/// 没有写 `ui.mouse_scroll_lines` 时滚轮一格滚动的行数。
pub const DEFAULT_MOUSE_SCROLL_LINES: usize = 3;

/// 没有写 `ui.mobile_width_threshold` 时使用单列布局的最大终端宽度（列）。
pub const DEFAULT_MOBILE_WIDTH_THRESHOLD: u16 = 64;

/// 每个 pane 的 scrollback 保留上限（字节）缺省值。
pub const DEFAULT_SCROLLBACK_LIMIT_BYTES: usize = 10_000_000;

/// `[advanced]` 参数。
#[derive(Debug, Clone, PartialEq)]
pub struct Advanced {
    /// 每个 pane 的 VT 保留的 scrollback 字节上限。
    pub scrollback_limit_bytes: usize,
}

impl Default for Advanced {
    fn default() -> Self {
        Self {
            scrollback_limit_bytes: DEFAULT_SCROLLBACK_LIMIT_BYTES,
        }
    }
}

/// worktree 相关参数。
#[derive(Debug, Clone, PartialEq)]
pub struct Worktrees {
    /// 新建 checkout 的默认目录；由目标机器的 shell 展开 `~`。
    pub directory: String,
}

impl Default for Worktrees {
    fn default() -> Self {
        Self {
            directory: "~/worktrees".to_string(),
        }
    }
}

/// 一段配置。
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// 是否在 session 就绪后显示 Onboarding，缺省显示。
    pub onboarding: Option<bool>,
    /// 本地 core 未运行且连接失败时，是否先用 `hc server start` 启动。
    pub autostart: bool,
    /// 启动 TUI 后在后台检查 hertc 更新。
    pub update_check: bool,
    /// `[keys]` 的动作到键位串列表。
    pub keys: Vec<(String, Vec<String>)>,
    /// `[[keys.command]]` 的自定义命令表。
    pub commands: Vec<CommandEntry>,
    /// `[theme]` 与 `[theme.custom]`。
    pub theme: theme::ThemeConfig,
    /// `[ui]` 参数。
    pub ui: Ui,
    /// `[worktrees]` 参数。
    pub worktrees: Worktrees,
    /// `[advanced]` 参数。
    pub advanced: Advanced,
    /// 会话名；只来自命令行或环境。
    pub session: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self::defaults()
    }
}

impl Config {
    /// 内置默认值。
    pub fn defaults() -> Self {
        Self {
            onboarding: None,
            autostart: true,
            update_check: true,
            keys: Vec::new(),
            commands: Vec::new(),
            theme: theme::ThemeConfig::default(),
            ui: Ui::default(),
            worktrees: Worktrees::default(),
            advanced: Advanced::default(),
            session: None,
        }
    }
}

/// 命令行与环境的显式覆盖。
#[derive(Debug, Clone, Default)]
pub struct Overrides {
    /// 会话名。
    pub session: Option<String>,
    /// `[theme]` 与 `[theme.custom]` 的覆盖。
    pub theme: theme::ThemeConfig,
}

/// 覆盖顺序：默认 < 文件 < 命令行/环境；只覆盖显式设置的项。
pub fn apply(mut config: Config, overrides: Overrides) -> Config {
    if let Some(session) = overrides.session {
        config.session = Some(session);
    }
    config.theme = overrides.theme;
    config
}

/// 一条非致命诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// 键名或表名。
    pub key: String,
    /// 行号（1 起）。
    pub line: usize,
    /// 说明。
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "第 {} 行 {}：{}", self.line, self.key, self.message)
    }
}

/// 配置读取失败。
#[derive(Debug)]
pub enum Error {
    /// 文件存在但无法读取。
    Io {
        /// 配置路径。
        path: PathBuf,
        /// 底层错误。
        source: std::io::Error,
    },
    /// TOML 语法错误。
    Parse {
        /// 配置路径。
        path: PathBuf,
        /// 出错行（1 起）。
        line: usize,
        /// 解析器消息。
        message: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io { path, source } => {
                write!(f, "无法读取配置 {}：{source}", path.display())
            }
            Error::Parse {
                path,
                line,
                message,
            } => write!(f, "配置 {} 第 {line} 行：{message}", path.display()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            Error::Parse { .. } => None,
        }
    }
}

/// herdr 配置文件路径：`$XDG_CONFIG_HOME/herdr/config.toml`。
pub fn config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| {
                    if cfg!(windows) {
                        std::env::var_os("USERPROFILE")
                    } else {
                        None
                    }
                })
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(".config")
        });
    base.join("herdr").join("config.toml")
}

/// 读取配置。文件不存在时返回默认值且不创建文件。
pub fn load(path: &Path) -> Result<(Config, Vec<Diagnostic>), Error> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Config::defaults(), Vec::new()));
        }
        Err(source) => {
            return Err(Error::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let value: toml::Value = toml::from_str(&text).map_err(|error| {
        let line = error
            .span()
            .map(|span| text[..span.start.min(text.len())].lines().count() + 1)
            .unwrap_or(1);
        Error::Parse {
            path: path.to_path_buf(),
            line,
            message: error.message().to_string(),
        }
    })?;
    let Some(table) = value.as_table() else {
        return Err(Error::Parse {
            path: path.to_path_buf(),
            line: 1,
            message: "顶层必须是表".to_string(),
        });
    };
    let config_dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut config = Config::defaults();
    let mut diagnostics = Vec::new();
    for (key, value) in table {
        match key.as_str() {
            "onboarding" => match value.as_bool() {
                Some(show) => config.onboarding = Some(show),
                None => diagnostics.push(Diagnostic {
                    key: key.to_string(),
                    line: line_of(&text, key),
                    message: "需要布尔值".to_string(),
                }),
            },
            "update_check" => match value.as_bool() {
                Some(enabled) => config.update_check = enabled,
                None => {
                    config.update_check = false;
                    diagnostics.push(Diagnostic {
                        key: key.to_string(),
                        line: line_of(&text, key),
                        message: "需要布尔值，已跳过自动检查".to_string(),
                    });
                }
            },
            "autostart" => match value.as_bool() {
                Some(autostart) => config.autostart = autostart,
                None => diagnostics.push(Diagnostic {
                    key: key.to_string(),
                    line: line_of(&text, key),
                    message: "需要布尔值".to_string(),
                }),
            },
            "keys" => read_keys(
                &text,
                key,
                value,
                &mut config.keys,
                &mut config.commands,
                &mut diagnostics,
            ),
            "theme" => config.theme = theme::read(&text, value, &mut diagnostics),
            "ui" => read_ui(&text, value, &mut config.ui, config_dir, &mut diagnostics),
            "advanced" => read_advanced(&text, value, &mut config.advanced, &mut diagnostics),
            "worktrees" => read_worktrees(
                &text,
                value,
                &mut config.worktrees,
                &mut diagnostics,
            ),
            other => diagnostics.push(Diagnostic {
                key: other.to_string(),
                line: line_of(&text, other),
                message: "未知配置表".to_string(),
            }),
        }
    }
    clamp_sidebar_width(&text, &mut config.ui, &mut diagnostics);
    Ok((config, diagnostics))
}

/// 侧栏三个宽度键的夹取：上下限颠倒时回退缺省值并报两个键，
/// 展开宽度越界时夹到边界并报实际取值。
fn clamp_sidebar_width(text: &str, ui: &mut Ui, diagnostics: &mut Vec<Diagnostic>) {
    let defaults = Ui::default();
    if ui.sidebar_min_width > ui.sidebar_max_width {
        diagnostics.push(Diagnostic {
            key: "ui.sidebar_min_width".to_string(),
            line: line_of(text, "sidebar_min_width"),
            message: format!(
                "{} 大于 ui.sidebar_max_width 的 {}，两者回退到缺省值 {} 与 {}",
                ui.sidebar_min_width, ui.sidebar_max_width, defaults.sidebar_min_width,
                defaults.sidebar_max_width
            ),
        });
        ui.sidebar_min_width = defaults.sidebar_min_width;
        ui.sidebar_max_width = defaults.sidebar_max_width;
    }
    let clamped = ui
        .sidebar_width
        .clamp(ui.sidebar_min_width, ui.sidebar_max_width);
    if clamped != ui.sidebar_width {
        diagnostics.push(Diagnostic {
            key: "ui.sidebar_width".to_string(),
            line: line_of(text, "sidebar_width"),
            message: format!(
                "{} 超出 ui.sidebar_min_width 与 ui.sidebar_max_width 的范围，按 {} 生效",
                ui.sidebar_width, clamped
            ),
        });
        ui.sidebar_width = clamped;
    }
}

/// `[keys]`：每个动作是一个键位串，或键位串列表；`command` 是自定义命令表。
fn read_keys(
    text: &str,
    table: &str,
    value: &toml::Value,
    out: &mut Vec<(String, Vec<String>)>,
    out_commands: &mut Vec<CommandEntry>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: table.to_string(),
            line: line_of(text, table),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        if key == "command" {
            continue;
        }
        if key == "remote_image_paste" && !value.is_str() {
            diagnostics.push(Diagnostic {
                key: "keys.remote_image_paste".to_string(),
                line: line_of(text, key),
                message: "必须是单个键位字符串".to_string(),
            });
            out.push((key.clone(), vec![String::new()]));
            continue;
        }
        let collected = match value {
            toml::Value::String(item) => Some(vec![item.clone()]),
            toml::Value::Array(items) => {
                let mut values = Vec::new();
                let mut ok = true;
                for item in items {
                    match item.as_str() {
                        Some(item) => values.push(item.to_string()),
                        None => ok = false,
                    }
                }
                ok.then_some(values)
            }
            _ => None,
        };
        match collected {
            Some(values) => out.push((key.clone(), values)),
            None => diagnostics.push(Diagnostic {
                key: key.clone(),
                line: line_of(text, key),
                message: "必须是字符串或字符串数组".to_string(),
            }),
        }
    }
    read_commands(text, entries, out_commands, diagnostics);
}

/// `[keys] command`：`[[keys.command]]` 的表数组。
fn read_commands(
    text: &str,
    entries: &toml::map::Map<String, toml::Value>,
    out: &mut Vec<CommandEntry>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = entries.get("command") else {
        return;
    };
    let Some(items) = value.as_array() else {
        diagnostics.push(Diagnostic {
            key: "keys.command".to_string(),
            line: line_of(text, "command"),
            message: "必须是 [[keys.command]] 表数组".to_string(),
        });
        return;
    };
    for (index, item) in items.iter().enumerate() {
        let field = format!("keys.command[{index}]");
        let Some(table) = item.as_table() else {
            diagnostics.push(Diagnostic {
                key: field,
                line: line_of(text, "command"),
                message: "必须是表".to_string(),
            });
            continue;
        };
        let key = match table.get("key") {
            Some(toml::Value::String(value)) => value.trim().to_string(),
            Some(_) => {
                diagnostics.push(Diagnostic {
                    key: format!("{field}.key"),
                    line: line_of(text, "command"),
                    message: "必须是字符串".to_string(),
                });
                continue;
            }
            None => {
                diagnostics.push(Diagnostic {
                    key: format!("{field}.key"),
                    line: line_of(text, "command"),
                    message: "缺少 key".to_string(),
                });
                continue;
            }
        };
        let command = match table.get("command") {
            Some(toml::Value::String(value)) if !value.trim().is_empty() => value.clone(),
            Some(toml::Value::String(_)) => {
                diagnostics.push(Diagnostic {
                    key: format!("{field}.command"),
                    line: line_of(text, "command"),
                    message: "命令为空，该条目已禁用".to_string(),
                });
                continue;
            }
            Some(_) => {
                diagnostics.push(Diagnostic {
                    key: format!("{field}.command"),
                    line: line_of(text, "command"),
                    message: "必须是字符串".to_string(),
                });
                continue;
            }
            None => {
                diagnostics.push(Diagnostic {
                    key: format!("{field}.command"),
                    line: line_of(text, "command"),
                    message: "缺少 command".to_string(),
                });
                continue;
            }
        };
        let kind = match table.get("type") {
            None => CommandKind::Shell,
            Some(toml::Value::String(value)) => match CommandKind::parse(value.trim()) {
                Some(kind) => kind,
                None => {
                    diagnostics.push(Diagnostic {
                        key: format!("{field}.type"),
                        line: line_of(text, "command"),
                        message: "必须是 shell、pane、popup 或 plugin_action".to_string(),
                    });
                    continue;
                }
            },
            Some(_) => {
                diagnostics.push(Diagnostic {
                    key: format!("{field}.type"),
                    line: line_of(text, "command"),
                    message: "必须是字符串".to_string(),
                });
                continue;
            }
        };
        let description = match table.get("description") {
            None => None,
            Some(toml::Value::String(value)) => Some(value.clone()),
            Some(_) => {
                diagnostics.push(Diagnostic {
                    key: format!("{field}.description"),
                    line: line_of(text, "command"),
                    message: "必须是字符串".to_string(),
                });
                None
            }
        };
        let width = read_popup_size(text, table, &field, "width", diagnostics);
        let height = read_popup_size(text, table, &field, "height", diagnostics);
        out.push(CommandEntry {
            key,
            command,
            kind,
            description,
            width,
            height,
        });
    }
}

/// `[[keys.command]]` 的 `width`/`height`：只在 `popup` 上有意义。
fn read_popup_size(
    text: &str,
    table: &toml::map::Map<String, toml::Value>,
    field: &str,
    name: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<String> {
    match table.get(name) {
        None => None,
        Some(toml::Value::String(value)) => Some(value.clone()),
        Some(toml::Value::Integer(value)) => Some(value.to_string()),
        Some(_) => {
            diagnostics.push(Diagnostic {
                key: format!("{field}.{name}"),
                line: line_of(text, "command"),
                message: "必须是单元格数或百分比字符串".to_string(),
            });
            None
        }
    }
}

fn read_ui(
    text: &str,
    value: &toml::Value,
    ui: &mut Ui,
    config_dir: &Path,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "ui".to_string(),
            line: line_of(text, "ui"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        match key.as_str() {
            "accent" => match value.as_str() {
                Some("cyan") => ui.accent = None,
                Some(raw) => match crate::render::theme::parse_color(raw) {
                    Some(color) => ui.accent = Some(color),
                    None => diagnostics.push(Diagnostic {
                        key: "ui.accent".to_string(),
                        line: theme::key_line(text, "ui.accent"),
                        message: "无法识别的颜色".to_string(),
                    }),
                },
                None => diagnostics.push(Diagnostic {
                    key: "ui.accent".to_string(),
                    line: theme::key_line(text, "ui.accent"),
                    message: "必须是字符串".to_string(),
                }),
            },
            "pane_borders" => match parse_pane_borders(value) {
                Some(borders) => ui.pane_borders = borders,
                None => diagnostics.push(Diagnostic {
                    key: "ui.pane_borders".to_string(),
                    line: line_of(text, key),
                    message: "必须是 auto、always、off 或旧布尔值".to_string(),
                }),
            },
            "pane_outer_borders" => match value.as_bool() {
                Some(flag) => ui.pane_outer_borders = flag,
                None => diagnostics.push(Diagnostic {
                    key: "ui.pane_outer_borders".to_string(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "pane_gaps" => match value.as_bool() {
                Some(flag) => ui.pane_gaps = flag,
                None => diagnostics.push(Diagnostic {
                    key: "ui.pane_gaps".to_string(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "show_agent_labels_on_pane_borders" => match value.as_bool() {
                Some(flag) => ui.show_agent_labels_on_pane_borders = flag,
                None => diagnostics.push(Diagnostic {
                    key: "ui.show_agent_labels_on_pane_borders".to_string(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "sidebar_width" => match read_width(text, key, value, diagnostics) {
                Some(width) => ui.sidebar_width = width,
                None => {}
            },
            "sidebar_min_width" => match read_width(text, key, value, diagnostics) {
                Some(width) => ui.sidebar_min_width = width,
                None => {}
            },
            "sidebar_max_width" => match read_width(text, key, value, diagnostics) {
                Some(width) => ui.sidebar_max_width = width,
                None => {}
            },
            "sidebar_collapsed_mode" => match value.as_str().map(str::trim) {
                Some("compact") => ui.sidebar_collapsed_mode = SidebarCollapsedMode::Compact,
                Some("hidden") => ui.sidebar_collapsed_mode = SidebarCollapsedMode::Hidden,
                _ => diagnostics.push(Diagnostic {
                    key: "ui.sidebar_collapsed_mode".to_string(),
                    line: line_of(text, key),
                    message: "必须是 compact 或 hidden".to_string(),
                }),
            },
            "mobile_width_threshold" => match read_width(text, key, value, diagnostics) {
                Some(width) => ui.mobile_width_threshold = width,
                None => {}
            },
            "hide_tab_bar_when_single_tab" => match value.as_bool() {
                Some(flag) => ui.hide_tab_bar_when_single_tab = flag,
                None => diagnostics.push(Diagnostic {
                    key: "ui.hide_tab_bar_when_single_tab".to_string(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "tab_bar_position" => match value.as_str().map(str::trim) {
                Some("top") => ui.tab_bar_position = TabBarPosition::Top,
                Some("bottom") => ui.tab_bar_position = TabBarPosition::Bottom,
                _ => diagnostics.push(Diagnostic {
                    key: "ui.tab_bar_position".to_string(),
                    line: line_of(text, key),
                    message: "必须是 top 或 bottom".to_string(),
                }),
            },
            "tab_bar_right" => {
                ui.tab_bar_right.clear();
                tab_bar::read(text, value, &mut ui.tab_bar_right, diagnostics);
            }
            "tab_bar_right_separator" => match value.as_str() {
                Some(raw) => ui.tab_bar_right_separator = raw.to_string(),
                None => diagnostics.push(Diagnostic {
                    key: "ui.tab_bar_right_separator".to_string(),
                    line: line_of(text, key),
                    message: "必须是字符串".to_string(),
                }),
            },
            "window_title" => match value.as_str() {
                Some(raw) => ui.window_title = raw.to_string(),
                None => diagnostics.push(Diagnostic {
                    key: "ui.window_title".to_string(),
                    line: line_of(text, key),
                    message: "必须是字符串".to_string(),
                }),
            },
            "host_cursor" => match value.as_str() {
                Some("auto") => ui.host_cursor = HostCursorModeConfig::Auto,
                Some("native") => ui.host_cursor = HostCursorModeConfig::Native,
                Some("drawn") => ui.host_cursor = HostCursorModeConfig::Drawn,
                _ => diagnostics.push(Diagnostic {
                    key: "ui.host_cursor".to_string(),
                    line: theme::key_line(text, "ui.host_cursor"),
                    message: "必须是 auto、native 或 drawn".to_string(),
                }),
            },
            "redraw_on_focus_gained" => match value.as_bool() {
                Some(flag) => ui.redraw_on_focus_gained = flag,
                None => diagnostics.push(Diagnostic {
                    key: "ui.redraw_on_focus_gained".to_string(),
                    line: theme::key_line(text, "ui.redraw_on_focus_gained"),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "mouse_capture" => match value.as_bool() {
                Some(flag) => ui.mouse_capture = flag,
                None => diagnostics.push(Diagnostic {
                    key: "ui.mouse_capture".to_string(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "right_click_passthrough_modifier" => match value.as_str() {
                Some(raw) => match parse_right_click_modifier(raw) {
                    Some(mods) => ui.right_click_passthrough_modifier = mods,
                    None => diagnostics.push(Diagnostic {
                        key: "ui.right_click_passthrough_modifier".to_string(),
                        line: line_of(text, key),
                        message: "必须是空串、off/none/disabled、单个修饰键或它们的 + 组合，且不含 shift".to_string(),
                    }),
                },
                None => diagnostics.push(Diagnostic {
                    key: "ui.right_click_passthrough_modifier".to_string(),
                    line: line_of(text, key),
                    message: "必须是字符串".to_string(),
                }),
            },
            "prompt_new_tab_name" => match value.as_bool() {
                Some(flag) => ui.prompt_new_tab_name = flag,
                None => diagnostics.push(Diagnostic {
                    key: key.clone(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "prompt_new_workspace_name" => match value.as_bool() {
                Some(flag) => ui.prompt_new_workspace_name = flag,
                None => diagnostics.push(Diagnostic {
                    key: key.clone(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "git" => match value.as_bool() {
                Some(flag) => ui.git = flag,
                None => diagnostics.push(Diagnostic {
                    key: key.clone(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "confirm_close" => match value.as_bool() {
                Some(flag) => ui.confirm_close = flag,
                None => diagnostics.push(Diagnostic {
                    key: key.clone(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "pane_scrollbars" => match value.as_bool() {
                Some(flag) => ui.pane_scrollbars = flag,
                None => diagnostics.push(Diagnostic {
                    key: key.clone(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "mouse_scroll_lines" => match value.as_integer() {
                Some(number) if number > 0 => ui.mouse_scroll_lines = number as usize,
                _ => diagnostics.push(Diagnostic {
                    key: key.clone(),
                    line: line_of(text, key),
                    message: "必须是大于 0 的整数".to_string(),
                }),
            },
            "copy_on_select" => match value.as_bool() {
                Some(flag) => ui.copy_on_select = flag,
                None => diagnostics.push(Diagnostic {
                    key: key.clone(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "sidebar" => read_sidebar(text, value, &mut ui.sidebar, diagnostics),
            "sidebar_start_collapsed" => match value.as_bool() {
                Some(flag) => ui.sidebar_start_collapsed = flag,
                None => diagnostics.push(Diagnostic {
                    key: "ui.sidebar_start_collapsed".to_string(),
                    line: line_of(text, key),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "agent_panel_sort" => match value.as_str().map(str::trim) {
                Some("spaces") | Some("workspaces") => ui.agent_panel_sort = AgentPanelSort::Spaces,
                Some("priority") => ui.agent_panel_sort = AgentPanelSort::Priority,
                _ => diagnostics.push(Diagnostic {
                    key: "ui.agent_panel_sort".to_string(),
                    line: line_of(text, key),
                    message: "必须是 spaces 或 priority".to_string(),
                }),
            },
            "status_indicators" => match value.as_str().map(str::trim) {
                Some("dots") => ui.status_indicators = StatusIndicatorStyle::Dots,
                Some("symbols") => ui.status_indicators = StatusIndicatorStyle::Symbols,
                _ => diagnostics.push(Diagnostic {
                    key: "ui.status_indicators".to_string(),
                    line: line_of(text, key),
                    message: "必须是 dots 或 symbols".to_string(),
                }),
            },
            "language" => match value.as_str().and_then(crate::i18n::Language::parse) {
                Some(language) => ui.language = language,
                None => diagnostics.push(Diagnostic {
                    key: "ui.language".to_string(),
                    line: line_of(text, key),
                    message: "必须是 en 或 zh-Hans".to_string(),
                }),
            },
            "toast" => read_toast(text, value, &mut ui.toast, diagnostics),
            "sound" => read_sound(text, value, &mut ui.sound, config_dir, diagnostics),
            "graphics" => match value.as_str() {
                Some(raw) => match parse_graphics(raw) {
                    Some(graphics) => ui.graphics = graphics,
                    None => diagnostics.push(Diagnostic {
                        key: "ui.graphics".to_string(),
                        line: line_of(text, key),
                        message: "必须是 off 或 kitty".to_string(),
                    }),
                },
                None => diagnostics.push(Diagnostic {
                    key: "ui.graphics".to_string(),
                    line: line_of(text, key),
                    message: "必须是字符串".to_string(),
                }),
            },
            "graphics_cell_px" => match value.as_str() {
                Some(raw) => match parse_cell_px(raw) {
                    Ok(px) => ui.graphics_cell_px = Some(px),
                    Err(message) => diagnostics.push(Diagnostic {
                        key: "ui.graphics_cell_px".to_string(),
                        line: line_of(text, key),
                        message: message.to_string(),
                    }),
                },
                None => diagnostics.push(Diagnostic {
                    key: "ui.graphics_cell_px".to_string(),
                    line: line_of(text, key),
                    message: "必须是字符串".to_string(),
                }),
            },
            other => diagnostics.push(Diagnostic {
                key: other.to_string(),
                line: line_of(text, other),
                message: "未知的 ui 键".to_string(),
            }),
        }
    }
}

/// 附加到状态行的配置诊断：非法模板、无效右侧条目与超限条目。
///
/// 前置条件：`ui` 是已经读过 `[ui]` 的生效配置；返回的每条都自带键名与原因。
pub fn ui_diagnostics(ui: &Ui) -> Vec<String> {
    let mut out = Vec::new();
    for line in tab_bar::diagnostics(&ui.tab_bar_right) {
        out.push(format!("ui.tab_bar_right：{line}"));
    }
    if let Some(line) = crate::render::title::diagnostics(&ui.window_title) {
        out.push(line);
    }
    out
}

/// 读一个侧栏宽度键：列宽整数，`0..=u16::MAX`。
fn read_width(
    text: &str,
    key: &str,
    value: &toml::Value,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<u16> {
    match value.as_integer() {
        Some(number) if (0..=u16::MAX as i64).contains(&number) => Some(number as u16),
        _ => {
            diagnostics.push(Diagnostic {
                key: format!("ui.{key}"),
                line: line_of(text, key),
                message: "必须是 0..65535 的整数".to_string(),
            });
            None
        }
    }
}

/// `ui.pane_borders`：三档字符串或旧布尔值。
fn parse_pane_borders(value: &toml::Value) -> Option<PaneBorders> {
    match value {
        toml::Value::Boolean(true) => Some(PaneBorders::Auto),
        toml::Value::Boolean(false) => Some(PaneBorders::Off),
        toml::Value::String(raw) => match raw.trim() {
            "auto" => Some(PaneBorders::Auto),
            "always" => Some(PaneBorders::Always),
            "off" => Some(PaneBorders::Off),
            _ => None,
        },
        _ => None,
    }
}

/// `ui.right_click_passthrough_modifier`：空或关闭写法给 `None`，其余按 `+` 组合。
fn parse_right_click_modifier(raw: &str) -> Option<Option<KeyModifiers>> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("off")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("disabled")
    {
        return Some(None);
    }
    let mut modifiers = KeyModifiers::NONE;
    for token in trimmed.split('+') {
        let token = token.trim().to_ascii_lowercase();
        let modifier = match token.as_str() {
            "ctrl" | "control" => KeyModifiers::CONTROL,
            "alt" | "option" => KeyModifiers::ALT,
            "cmd" | "command" | "super" => KeyModifiers::SUPER,
            "meta" => KeyModifiers::META,
            "hyper" => KeyModifiers::HYPER,
            "shift" => return None,
            _ => return None,
        };
        modifiers |= modifier;
    }
    (!modifiers.is_empty()).then_some(Some(modifiers))
}

/// 一段侧栏的 token 词表。
#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarSection {
    /// space 区。
    Spaces,
    /// agent 区。
    Agents,
}

/// `[ui.sidebar]`：space 区与 agent 区的行组成、样式与按值规则。
fn read_sidebar(
    text: &str,
    value: &toml::Value,
    config: &mut sidebar::SidebarConfig,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "ui.sidebar".to_string(),
            line: line_of(text, "sidebar"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        match key.as_str() {
            "spaces" => read_spaces_sidebar(text, value, config, diagnostics),
            "agents" => read_agents_sidebar(text, value, config, diagnostics),
            other => diagnostics.push(Diagnostic {
                key: format!("ui.sidebar.{other}"),
                line: line_of(text, other),
                message: "未知的 ui.sidebar 键".to_string(),
            }),
        }
    }
}

/// `[ui.sidebar.spaces]`：space 区的行与行间隔。
fn read_spaces_sidebar(
    text: &str,
    value: &toml::Value,
    config: &mut sidebar::SidebarConfig,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "ui.sidebar.spaces".to_string(),
            line: line_of(text, "spaces"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        match key.as_str() {
            "rows" => {
                if let Some(rows) = parse_sidebar_rows(
                    text,
                    value,
                    SidebarSection::Spaces,
                    "ui.sidebar.spaces.rows",
                    diagnostics,
                ) {
                    config.spaces.rows = rows;
                }
            }
            "row_gap" => {
                if let Some(gap) = parse_sidebar_row_gap(
                    text,
                    value,
                    "ui.sidebar.spaces.row_gap",
                    diagnostics,
                ) {
                    config.spaces.row_gap = gap;
                }
            }
            other => diagnostics.push(Diagnostic {
                key: format!("ui.sidebar.spaces.{other}"),
                line: line_of(text, other),
                message: "未知的 ui.sidebar.spaces 键".to_string(),
            }),
        }
    }
}

/// `[ui.sidebar.agents]`：agent 区的行、按 agent 覆盖与行间隔。
fn read_agents_sidebar(
    text: &str,
    value: &toml::Value,
    config: &mut sidebar::SidebarConfig,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "ui.sidebar.agents".to_string(),
            line: line_of(text, "agents"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        match key.as_str() {
            "rows" => {
                if let Some(rows) = parse_sidebar_rows(
                    text,
                    value,
                    SidebarSection::Agents,
                    "ui.sidebar.agents.rows",
                    diagnostics,
                ) {
                    config.agents.rows = rows;
                    config.agents.rows_customized = true;
                }
            }
            "rows_by_agent" => read_rows_by_agent(text, value, config, diagnostics),
            "row_gap" => {
                if let Some(gap) = parse_sidebar_row_gap(
                    text,
                    value,
                    "ui.sidebar.agents.row_gap",
                    diagnostics,
                ) {
                    config.agents.row_gap = gap;
                }
            }
            other => diagnostics.push(Diagnostic {
                key: format!("ui.sidebar.agents.{other}"),
                line: line_of(text, other),
                message: "未知的 ui.sidebar.agents 键".to_string(),
            }),
        }
    }
}

/// `[ui.sidebar.agents.rows_by_agent]`：键必须是 `agent_label` 给出的规范名。
fn read_rows_by_agent(
    text: &str,
    value: &toml::Value,
    config: &mut sidebar::SidebarConfig,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "ui.sidebar.agents.rows_by_agent".to_string(),
            line: line_of(text, "rows_by_agent"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (agent_key, value) in entries {
        let key = format!("ui.sidebar.agents.rows_by_agent.{agent_key}");
        let Some(agent) = hertc_agent::parse_agent_label(agent_key) else {
            diagnostics.push(Diagnostic {
                key: key.clone(),
                line: line_of(text, agent_key),
                message: format!("未知的 agent 名「{agent_key}」"),
            });
            continue;
        };
        let label = hertc_agent::agent_label(agent);
        if label != agent_key {
            diagnostics.push(Diagnostic {
                key: key.clone(),
                line: line_of(text, agent_key),
                message: format!("agent 名必须是规范名「{label}」"),
            });
            continue;
        }
        if let Some(rows) =
            parse_sidebar_rows(text, value, SidebarSection::Agents, &key, diagnostics)
        {
            config
                .agents
                .rows_by_agent
                .insert(agent_key.clone(), rows);
        }
    }
}

/// 读取行数组；超限或任一 token 非法时返回 `None`，由调用方保留缺省行。
fn parse_sidebar_rows(
    text: &str,
    value: &toml::Value,
    section: SidebarSection,
    key: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Vec<sidebar::SidebarRow>> {
    let Some(rows) = value.as_array() else {
        diagnostics.push(Diagnostic {
            key: key.to_string(),
            line: line_of(text, diagnostic_line_key(key)),
            message: "必须是行数组".to_string(),
        });
        return None;
    };
    if rows.len() > sidebar::MAX_SIDEBAR_ROWS {
        diagnostics.push(Diagnostic {
            key: key.to_string(),
            line: line_of(text, diagnostic_line_key(key)),
            message: format!("最多 {} 行", sidebar::MAX_SIDEBAR_ROWS),
        });
        return None;
    }
    let mut parsed = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(tokens) = row.as_array() else {
            diagnostics.push(Diagnostic {
                key: key.to_string(),
                line: line_of(text, diagnostic_line_key(key)),
                message: "每一行必须是 token 数组".to_string(),
            });
            return None;
        };
        if tokens.len() > sidebar::MAX_SIDEBAR_TOKENS_PER_ROW {
            diagnostics.push(Diagnostic {
                key: key.to_string(),
                line: line_of(text, diagnostic_line_key(key)),
                message: format!(
                    "每行最多 {} 个 token",
                    sidebar::MAX_SIDEBAR_TOKENS_PER_ROW
                ),
            });
            return None;
        }
        let mut parsed_row = Vec::with_capacity(tokens.len());
        for token in tokens {
            parsed_row.push(parse_sidebar_token(text, token, section, key, diagnostics)?);
        }
        parsed.push(parsed_row);
    }
    Some(parsed)
}

/// 读取一个 token：字符串形式或表格形式。
fn parse_sidebar_token(
    text: &str,
    value: &toml::Value,
    section: SidebarSection,
    key: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<sidebar::SidebarToken> {
    match value {
        toml::Value::String(raw) => {
            let kind = parse_sidebar_token_kind(raw, section, key, text, diagnostics)?;
            Some(sidebar::SidebarToken {
                kind,
                style: sidebar::SidebarTokenStyle::default(),
                rules: Vec::new(),
            })
        }
        toml::Value::Table(_) => {
            parse_sidebar_token_table(text, value, section, key, diagnostics)
        }
        _ => {
            diagnostics.push(Diagnostic {
                key: key.to_string(),
                line: line_of(text, diagnostic_line_key(key)),
                message: "token 必须是字符串或表".to_string(),
            });
            None
        }
    }
}

/// 读取表格形式的 token：`token`、`fg`、`bold`、`dim` 与 `rules`。
fn parse_sidebar_token_table(
    text: &str,
    value: &toml::Value,
    section: SidebarSection,
    key: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<sidebar::SidebarToken> {
    let entries = value.as_table()?;
    let Some(raw) = entries.get("token").and_then(toml::Value::as_str) else {
        diagnostics.push(Diagnostic {
            key: key.to_string(),
            line: line_of(text, diagnostic_line_key(key)),
            message: "表格形式的 token 必须写字符串字段 token".to_string(),
        });
        return None;
    };
    let kind = parse_sidebar_token_kind(raw, section, key, text, diagnostics)?;
    let is_text = !matches!(
        kind,
        sidebar::SidebarTokenKind::StateIcon | sidebar::SidebarTokenKind::GitStatus
    );
    let mut style = sidebar::SidebarTokenStyle::default();
    let mut rules = Vec::new();
    for (field, value) in entries {
        match field.as_str() {
            "token" => {}
            "fg" => match parse_hex_color(value.as_str()) {
                Some(color) => style.fg = Some(color),
                None => {
                    diagnostics.push(Diagnostic {
                        key: key.to_string(),
                        line: line_of(text, diagnostic_line_key(key)),
                        message: "fg 必须是 #RGB 或 #RRGGBB".to_string(),
                    });
                    return None;
                }
            },
            "bold" => match value.as_bool() {
                Some(flag) => style.bold = Some(flag),
                None => {
                    diagnostics.push(Diagnostic {
                        key: key.to_string(),
                        line: line_of(text, diagnostic_line_key(key)),
                        message: "bold 必须是布尔值".to_string(),
                    });
                    return None;
                }
            },
            "dim" => match value.as_bool() {
                Some(flag) => style.dim = Some(flag),
                None => {
                    diagnostics.push(Diagnostic {
                        key: key.to_string(),
                        line: line_of(text, diagnostic_line_key(key)),
                        message: "dim 必须是布尔值".to_string(),
                    });
                    return None;
                }
            },
            "rules" => {
                if is_text {
                    rules = parse_sidebar_rules(text, value, key, diagnostics)?;
                } else {
                    diagnostics.push(Diagnostic {
                        key: key.to_string(),
                        line: line_of(text, diagnostic_line_key(key)),
                        message: format!("token「{raw}」没有文本值：规则只能用于有文本值的 token"),
                    });
                }
            }
            other => {
                diagnostics.push(Diagnostic {
                    key: key.to_string(),
                    line: line_of(text, diagnostic_line_key(key)),
                    message: format!("未知的 token 字段 {other}"),
                });
                return None;
            }
        }
    }
    Some(sidebar::SidebarToken { kind, style, rules })
}

/// 读取 token 名：内置名或 `$<名字>`。
fn parse_sidebar_token_kind(
    raw: &str,
    section: SidebarSection,
    key: &str,
    text: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<sidebar::SidebarTokenKind> {
    if let Some(kind) = builtin_sidebar_token(raw, section) {
        return Some(kind);
    }
    let Some(name) = raw.strip_prefix('$') else {
        diagnostics.push(Diagnostic {
            key: key.to_string(),
            line: line_of(text, diagnostic_line_key(key)),
            message: format!("未知 token「{raw}」：自定义 token 必须以 $ 开头"),
        });
        return None;
    };
    if name.is_empty() {
        diagnostics.push(Diagnostic {
            key: key.to_string(),
            line: line_of(text, diagnostic_line_key(key)),
            message: format!("自定义 token「{raw}」的名字不能为空"),
        });
        return None;
    }
    if name.chars().count() > sidebar::MAX_CUSTOM_TOKEN_NAME {
        diagnostics.push(Diagnostic {
            key: key.to_string(),
            line: line_of(text, diagnostic_line_key(key)),
            message: format!(
                "自定义 token「{raw}」的名字最多 {} 个字符",
                sidebar::MAX_CUSTOM_TOKEN_NAME
            ),
        });
        return None;
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        diagnostics.push(Diagnostic {
            key: key.to_string(),
            line: line_of(text, diagnostic_line_key(key)),
            message: format!("自定义 token「{raw}」的名字只能包含 ASCII 字母、数字、_、-"),
        });
        return None;
    }
    Some(sidebar::SidebarTokenKind::Custom(name.to_string()))
}

/// 一段侧栏的内置 token 名。
fn builtin_sidebar_token(raw: &str, section: SidebarSection) -> Option<sidebar::SidebarTokenKind> {
    use sidebar::SidebarTokenKind;
    match (section, raw) {
        (_, "state_icon") => Some(SidebarTokenKind::StateIcon),
        (_, "state_text") => Some(SidebarTokenKind::StateText),
        (_, "workspace") => Some(SidebarTokenKind::Workspace),
        (SidebarSection::Spaces, "branch") => Some(SidebarTokenKind::Branch),
        (SidebarSection::Spaces, "git_status") => Some(SidebarTokenKind::GitStatus),
        (SidebarSection::Agents, "machine") => Some(SidebarTokenKind::Machine),
        (SidebarSection::Agents, "tab") => Some(SidebarTokenKind::Tab),
        (SidebarSection::Agents, "pane") => Some(SidebarTokenKind::Pane),
        (SidebarSection::Agents, "agent") => Some(SidebarTokenKind::Agent),
        (SidebarSection::Agents, "terminal_title") => Some(SidebarTokenKind::TerminalTitle),
        (SidebarSection::Agents, "terminal_title_stripped") => {
            Some(SidebarTokenKind::TerminalTitleStripped)
        }
        _ => None,
    }
}

/// 读取一个 token 的按值规则；最多 `MAX_SIDEBAR_RULES` 条。
fn parse_sidebar_rules(
    text: &str,
    value: &toml::Value,
    key: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Vec<sidebar::SidebarRule>> {
    let Some(array) = value.as_array() else {
        diagnostics.push(Diagnostic {
            key: key.to_string(),
            line: line_of(text, diagnostic_line_key(key)),
            message: "rules 必须是数组".to_string(),
        });
        return None;
    };
    if array.len() > sidebar::MAX_SIDEBAR_RULES {
        diagnostics.push(Diagnostic {
            key: key.to_string(),
            line: line_of(text, diagnostic_line_key(key)),
            message: format!("一个 token 最多 {} 条规则", sidebar::MAX_SIDEBAR_RULES),
        });
        return None;
    }
    let mut rules = Vec::with_capacity(array.len());
    for rule in array {
        let Some(entries) = rule.as_table() else {
            diagnostics.push(Diagnostic {
                key: key.to_string(),
                line: line_of(text, diagnostic_line_key(key)),
                message: "每条规则必须是表".to_string(),
            });
            return None;
        };
        let mut condition_key = None;
        let mut condition_value = None;
        let mut condition_count = 0;
        let mut ignore_case = false;
        let mut style = sidebar::SidebarTokenStyle::default();
        let mut hide = false;
        for (field, value) in entries {
            match field.as_str() {
                "equals" | "contains" | "starts_with" | "gt" | "lt" => {
                    condition_count += 1;
                    condition_key = Some(field.as_str());
                    condition_value = Some(value);
                }
                "ignore_case" => match value.as_bool() {
                    Some(flag) => ignore_case = flag,
                    None => {
                        diagnostics.push(Diagnostic {
                            key: key.to_string(),
                            line: line_of(text, diagnostic_line_key(key)),
                            message: "ignore_case 必须是布尔值".to_string(),
                        });
                        return None;
                    }
                },
                "fg" => match parse_hex_color(value.as_str()) {
                    Some(color) => style.fg = Some(color),
                    None => {
                        diagnostics.push(Diagnostic {
                            key: key.to_string(),
                            line: line_of(text, diagnostic_line_key(key)),
                            message: "fg 必须是 #RGB 或 #RRGGBB".to_string(),
                        });
                        return None;
                    }
                },
                "bold" => match value.as_bool() {
                    Some(flag) => style.bold = Some(flag),
                    None => {
                        diagnostics.push(Diagnostic {
                            key: key.to_string(),
                            line: line_of(text, diagnostic_line_key(key)),
                            message: "bold 必须是布尔值".to_string(),
                        });
                        return None;
                    }
                },
                "dim" => match value.as_bool() {
                    Some(flag) => style.dim = Some(flag),
                    None => {
                        diagnostics.push(Diagnostic {
                            key: key.to_string(),
                            line: line_of(text, diagnostic_line_key(key)),
                            message: "dim 必须是布尔值".to_string(),
                        });
                        return None;
                    }
                },
                "hide" => match value.as_bool() {
                    Some(flag) => hide = flag,
                    None => {
                        diagnostics.push(Diagnostic {
                            key: key.to_string(),
                            line: line_of(text, diagnostic_line_key(key)),
                            message: "hide 必须是布尔值".to_string(),
                        });
                        return None;
                    }
                },
                other => {
                    diagnostics.push(Diagnostic {
                        key: key.to_string(),
                        line: line_of(text, diagnostic_line_key(key)),
                        message: format!("未知的规则字段 {other}"),
                    });
                    return None;
                }
            }
        }
        match condition_count {
            0 => {
                diagnostics.push(Diagnostic {
                    key: key.to_string(),
                    line: line_of(text, diagnostic_line_key(key)),
                    message: "每条规则必须写一个条件键".to_string(),
                });
                return None;
            }
            1 => {}
            _ => {
                diagnostics.push(Diagnostic {
                    key: key.to_string(),
                    line: line_of(text, diagnostic_line_key(key)),
                    message: "每条规则只能写一个条件键".to_string(),
                });
                return None;
            }
        };
        let field = condition_key?;
        let value = condition_value?;
        let condition = match parse_sidebar_condition(field, value) {
            Ok(condition) => condition,
            Err(message) => {
                diagnostics.push(Diagnostic {
                    key: key.to_string(),
                    line: line_of(text, diagnostic_line_key(key)),
                    message,
                });
                return None;
            }
        };
        rules.push(sidebar::SidebarRule {
            condition,
            ignore_case,
            style,
            hide,
        });
    }
    Some(rules)
}

/// 读取一条规则的条件；`gt`/`lt` 的阈值必须是有限数。
fn parse_sidebar_condition(
    field: &str,
    value: &toml::Value,
) -> Result<sidebar::SidebarCondition, String> {
    use sidebar::SidebarCondition;
    match field {
        "equals" => value
            .as_str()
            .map(|raw| SidebarCondition::Equals(raw.to_string()))
            .ok_or_else(|| "equals 的条件值必须是字符串".to_string()),
        "contains" => value
            .as_str()
            .map(|raw| SidebarCondition::Contains(raw.to_string()))
            .ok_or_else(|| "contains 的条件值必须是字符串".to_string()),
        "starts_with" => value
            .as_str()
            .map(|raw| SidebarCondition::StartsWith(raw.to_string()))
            .ok_or_else(|| "starts_with 的条件值必须是字符串".to_string()),
        "gt" => finite_threshold(value)
            .map(SidebarCondition::GreaterThan)
            .ok_or_else(|| "gt 的阈值必须是有限数".to_string()),
        "lt" => finite_threshold(value)
            .map(SidebarCondition::LessThan)
            .ok_or_else(|| "lt 的阈值必须是有限数".to_string()),
        other => Err(format!("未知的条件键 {other}")),
    }
}

/// 把整数或浮点阈值读成有限 f64。
fn finite_threshold(value: &toml::Value) -> Option<f64> {
    let threshold = match value {
        toml::Value::Integer(number) => *number as f64,
        toml::Value::Float(number) => *number,
        _ => return None,
    };
    threshold.is_finite().then_some(threshold)
}

/// 读取 `row_gap`：无符号整数，缺省 0。
fn parse_sidebar_row_gap(
    text: &str,
    value: &toml::Value,
    key: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<u16> {
    match value.as_integer() {
        Some(number) if (0..=u16::MAX as i64).contains(&number) => Some(number as u16),
        _ => {
            diagnostics.push(Diagnostic {
                key: key.to_string(),
                line: line_of(text, diagnostic_line_key(key)),
                message: "必须是 0..65535 的整数".to_string(),
            });
            None
        }
    }
}

/// 解析 `#RGB`/`#RRGGBB`；只接受 ASCII 十六进制数字。
fn parse_hex_color(raw: Option<&str>) -> Option<ratatui::style::Color> {
    use ratatui::style::Color;
    let hex = raw?.strip_prefix('#')?;
    if !hex.is_ascii() {
        return None;
    }
    let digits: Vec<u8> = hex
        .chars()
        .map(|c| c.to_digit(16).map(|digit| digit as u8))
        .collect::<Option<_>>()?;
    match digits.as_slice() {
        [r, g, b] => Some(Color::Rgb(r * 17, g * 17, b * 17)),
        [r1, r2, g1, g2, b1, b2] => Some(Color::Rgb(
            r1 * 16 + r2,
            g1 * 16 + g2,
            b1 * 16 + b2,
        )),
        _ => None,
    }
}

/// 诊断定位用的短键名：取全路径的最后一段。
fn diagnostic_line_key(key: &str) -> &str {
    key.rsplit('.').next().unwrap_or(key)
}

/// `[ui.toast]`：投递通道、延迟、卡片位置与复制反馈。
fn read_toast(
    text: &str,
    value: &toml::Value,
    toast: &mut Toast,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "ui.toast".to_string(),
            line: line_of(text, "toast"),
            message: "必须是表".to_string(),
        });
        return;
    };
    let mut legacy_enabled = None;
    let mut delivery_set = false;
    for (key, value) in entries {
        match key.as_str() {
            "delivery" => match value.as_str() {
                Some(raw) => match parse_delivery(raw) {
                    Some(delivery) => {
                        toast.delivery = delivery;
                        delivery_set = true;
                    }
                    None => diagnostics.push(Diagnostic {
                        key: "ui.toast.delivery".to_string(),
                        line: line_of(text, "delivery"),
                        message: "必须是 off、herdr、terminal 或 system".to_string(),
                    }),
                },
                None => diagnostics.push(Diagnostic {
                    key: "ui.toast.delivery".to_string(),
                    line: line_of(text, "delivery"),
                    message: "必须是字符串".to_string(),
                }),
            },
            // 旧写法：布尔直接映射到 delivery，仅在写了 delivery 时让位。
            "enabled" => match value.as_bool() {
                Some(flag) => legacy_enabled = Some(flag),
                None => diagnostics.push(Diagnostic {
                    key: "ui.toast.enabled".to_string(),
                    line: line_of(text, "enabled"),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "delay_seconds" => match value.as_integer() {
                Some(number) if (0..=MAX_TOAST_DELAY_SECONDS as i64).contains(&number) => {
                    toast.delay_seconds = number as u64;
                }
                _ => diagnostics.push(Diagnostic {
                    key: "ui.toast.delay_seconds".to_string(),
                    line: line_of(text, "delay_seconds"),
                    message: format!("必须是 0..{MAX_TOAST_DELAY_SECONDS} 的整数"),
                }),
            },
            "herdr" => read_toast_herdr(text, value, toast, diagnostics),
            "clipboard" => read_toast_clipboard(text, value, toast, diagnostics),
            other => diagnostics.push(Diagnostic {
                key: other.to_string(),
                line: line_of(text, other),
                message: "未知的 ui.toast 键".to_string(),
            }),
        }
    }
    if !delivery_set {
        if let Some(flag) = legacy_enabled {
            toast.delivery = if flag {
                ToastDelivery::Herdr
            } else {
                ToastDelivery::Off
            };
        }
    }
}

/// `[ui.toast.herdr]`：`in herdr` 卡片的角。
fn read_toast_herdr(
    text: &str,
    value: &toml::Value,
    toast: &mut Toast,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "ui.toast.herdr".to_string(),
            line: line_of(text, "herdr"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        match key.as_str() {
            "position" => match value.as_str() {
                Some(raw) => match parse_herdr_position(raw) {
                    Some(position) => toast.herdr_position = position,
                    None => diagnostics.push(Diagnostic {
                        key: "ui.toast.herdr.position".to_string(),
                        line: line_of(text, "position"),
                        message: "必须是 top-left、top-right、bottom-left 或 bottom-right"
                            .to_string(),
                    }),
                },
                None => diagnostics.push(Diagnostic {
                    key: "ui.toast.herdr.position".to_string(),
                    line: line_of(text, "position"),
                    message: "必须是字符串".to_string(),
                }),
            },
            other => diagnostics.push(Diagnostic {
                key: other.to_string(),
                line: line_of(text, other),
                message: "未知的 ui.toast.herdr 键".to_string(),
            }),
        }
    }
}

/// `[ui.toast.clipboard]`：复制反馈卡片的开关与边。
fn read_toast_clipboard(
    text: &str,
    value: &toml::Value,
    toast: &mut Toast,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "ui.toast.clipboard".to_string(),
            line: line_of(text, "clipboard"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        match key.as_str() {
            "enabled" => match value.as_bool() {
                Some(flag) => toast.clipboard_enabled = flag,
                None => diagnostics.push(Diagnostic {
                    key: "ui.toast.clipboard.enabled".to_string(),
                    line: line_of(text, "enabled"),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "position" => match value.as_str() {
                Some(raw) => match parse_clipboard_position(raw) {
                    Some(position) => toast.clipboard_position = position,
                    None => diagnostics.push(Diagnostic {
                        key: "ui.toast.clipboard.position".to_string(),
                        line: line_of(text, "position"),
                        message: "必须是 top-left、top-center、top-right、bottom-left、bottom-center 或 bottom-right"
                            .to_string(),
                    }),
                },
                None => diagnostics.push(Diagnostic {
                    key: "ui.toast.clipboard.position".to_string(),
                    line: line_of(text, "position"),
                    message: "必须是字符串".to_string(),
                }),
            },
            other => diagnostics.push(Diagnostic {
                key: other.to_string(),
                line: line_of(text, other),
                message: "未知的 ui.toast.clipboard 键".to_string(),
            }),
        }
    }
}

fn parse_delivery(raw: &str) -> Option<ToastDelivery> {
    match raw {
        "off" => Some(ToastDelivery::Off),
        "herdr" => Some(ToastDelivery::Herdr),
        "terminal" => Some(ToastDelivery::Terminal),
        "system" => Some(ToastDelivery::System),
        _ => None,
    }
}

fn parse_herdr_position(raw: &str) -> Option<HerdrPosition> {
    match raw {
        "top-left" => Some(HerdrPosition::TopLeft),
        "top-right" => Some(HerdrPosition::TopRight),
        "bottom-left" => Some(HerdrPosition::BottomLeft),
        "bottom-right" => Some(HerdrPosition::BottomRight),
        _ => None,
    }
}

fn parse_clipboard_position(raw: &str) -> Option<ClipboardPosition> {
    match raw {
        "top-left" => Some(ClipboardPosition::TopLeft),
        "top-center" => Some(ClipboardPosition::TopCenter),
        "top-right" => Some(ClipboardPosition::TopRight),
        "bottom-left" => Some(ClipboardPosition::BottomLeft),
        "bottom-center" => Some(ClipboardPosition::BottomCenter),
        "bottom-right" => Some(ClipboardPosition::BottomRight),
        _ => None,
    }
}

fn parse_graphics(raw: &str) -> Option<Graphics> {
    match raw {
        "off" => Some(Graphics::Off),
        "kitty" => Some(Graphics::Kitty),
        _ => None,
    }
}

/// 按第一个 `x` 切分 `<宽>x<高>`；两段都解析成正整数才算合法。
fn parse_cell_px(raw: &str) -> Result<(u32, u32), &'static str> {
    let Some((width, height)) = raw.split_once('x') else {
        return Err("必须是形如 <宽>x<高> 的字符串");
    };
    let Ok(width) = width.parse::<u32>() else {
        return Err("必须是形如 <宽>x<高> 的字符串");
    };
    let Ok(height) = height.parse::<u32>() else {
        return Err("必须是形如 <宽>x<高> 的字符串");
    };
    if width == 0 || height == 0 {
        return Err("宽和高必须大于 0");
    }
    Ok((width, height))
}

/// `[ui.sound]`：声音开关、三个自定义 mp3 与按 agent 的设置。
fn read_sound(
    text: &str,
    value: &toml::Value,
    sound: &mut Sound,
    config_dir: &Path,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "ui.sound".to_string(),
            line: line_of(text, "sound"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        match key.as_str() {
            "enabled" => match value.as_bool() {
                Some(flag) => sound.enabled = flag,
                None => diagnostics.push(Diagnostic {
                    key: "ui.sound.enabled".to_string(),
                    line: line_of(text, "enabled"),
                    message: "必须是布尔值".to_string(),
                }),
            },
            "path" => read_sound_path(
                text,
                "path",
                value,
                config_dir,
                &mut sound.path,
                diagnostics,
            ),
            "done_path" => read_sound_path(
                text,
                "done_path",
                value,
                config_dir,
                &mut sound.done_path,
                diagnostics,
            ),
            "request_path" => read_sound_path(
                text,
                "request_path",
                value,
                config_dir,
                &mut sound.request_path,
                diagnostics,
            ),
            "agents" => read_sound_agents(text, value, sound, diagnostics),
            other => diagnostics.push(Diagnostic {
                key: other.to_string(),
                line: line_of(text, other),
                message: "未知的 ui.sound 键".to_string(),
            }),
        }
    }
}

/// 读取一个 mp3 路径键：相对路径按配置目录解析成绝对路径，校验失败时保留内嵌声。
fn read_sound_path(
    text: &str,
    key: &str,
    value: &toml::Value,
    config_dir: &Path,
    slot: &mut Option<PathBuf>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(raw) = value.as_str() else {
        diagnostics.push(Diagnostic {
            key: format!("ui.sound.{key}"),
            line: line_of(text, key),
            message: "必须是字符串".to_string(),
        });
        return;
    };
    let resolved = match resolve_config_path(config_dir, raw) {
        Ok(path) => path,
        Err(message) => {
            diagnostics.push(Diagnostic {
                key: format!("ui.sound.{key}"),
                line: line_of(text, key),
                message,
            });
            return;
        }
    };
    let is_mp3 = resolved
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mp3"));
    if !is_mp3 {
        diagnostics.push(Diagnostic {
            key: format!("ui.sound.{key}"),
            line: line_of(text, key),
            message: format!("必须是 .mp3 文件：{}", resolved.display()),
        });
        return;
    }
    if !resolved.exists() {
        diagnostics.push(Diagnostic {
            key: format!("ui.sound.{key}"),
            line: line_of(text, key),
            message: format!("文件不存在：{}", resolved.display()),
        });
        return;
    }
    if !resolved.is_file() {
        diagnostics.push(Diagnostic {
            key: format!("ui.sound.{key}"),
            line: line_of(text, key),
            message: format!("必须是普通文件：{}", resolved.display()),
        });
        return;
    }
    *slot = Some(resolved);
}

/// 把配置里的路径按配置目录解析成绝对路径；绝对路径原样保留。
fn resolve_config_path(config_dir: &Path, raw: &str) -> Result<PathBuf, String> {
    let path = Path::new(raw);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        config_dir.join(path)
    };
    std::path::absolute(&joined)
        .map_err(|error| format!("无法解析成绝对路径 {}：{error}", joined.display()))
}

/// `[ui.sound.agents]`：22 个 agent 的 `default`/`on`/`off`。
fn read_sound_agents(
    text: &str,
    value: &toml::Value,
    sound: &mut Sound,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "ui.sound.agents".to_string(),
            line: line_of(text, "agents"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        if !AGENT_SOUND_KEYS
            .iter()
            .any(|(name, _)| *name == key.as_str())
        {
            diagnostics.push(Diagnostic {
                key: key.clone(),
                line: line_of(text, key),
                message: "未知的 ui.sound.agents 键".to_string(),
            });
            continue;
        }
        match value.as_str().and_then(parse_agent_sound) {
            Some(setting) => {
                sound.agents.insert(key.clone(), setting);
            }
            None => diagnostics.push(Diagnostic {
                key: format!("ui.sound.agents.{key}"),
                line: line_of(text, key),
                message: "必须是 default、on 或 off".to_string(),
            }),
        }
    }
}

fn parse_agent_sound(raw: &str) -> Option<AgentSound> {
    match raw {
        "default" => Some(AgentSound::Default),
        "on" => Some(AgentSound::On),
        "off" => Some(AgentSound::Off),
        _ => None,
    }
}

fn read_advanced(
    text: &str,
    value: &toml::Value,
    advanced: &mut Advanced,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "advanced".to_string(),
            line: line_of(text, "advanced"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        match key.as_str() {
            // `scrollback_lines` 是上游为同一个键保留的别名。
            "scrollback_limit_bytes" | "scrollback_lines" => match value.as_integer() {
                Some(number) if number >= 0 => advanced.scrollback_limit_bytes = number as usize,
                _ => diagnostics.push(Diagnostic {
                    key: key.clone(),
                    line: line_of(text, key),
                    message: "必须是 0 或正整数".to_string(),
                }),
            },
            other => diagnostics.push(Diagnostic {
                key: other.to_string(),
                line: line_of(text, other),
                message: "未知的 advanced 键".to_string(),
            }),
        }
    }
}

fn read_worktrees(
    text: &str,
    value: &toml::Value,
    worktrees: &mut Worktrees,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "worktrees".to_string(),
            line: line_of(text, "worktrees"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        match key.as_str() {
            "directory" => match value.as_str() {
                Some(directory) if usable_directory(directory) => {
                    worktrees.directory = directory.to_string();
                }
                Some(_) => diagnostics.push(Diagnostic {
                    key: key.clone(),
                    line: line_of(text, key),
                    message: "必须是绝对路径或以 ~ 开头的目录".to_string(),
                }),
                None => diagnostics.push(Diagnostic {
                    key: key.clone(),
                    line: line_of(text, key),
                    message: "必须是字符串".to_string(),
                }),
            },
            other => diagnostics.push(Diagnostic {
                key: other.to_string(),
                line: line_of(text, other),
                message: "未知的 worktrees 键".to_string(),
            }),
        }
    }
}

/// 目录必须能由目标机器的 shell 直接使用：非空、无控制字符、绝对路径或以 `~` 开头。
fn usable_directory(directory: &str) -> bool {
    !directory.is_empty()
        && !directory.chars().any(char::is_control)
        && (crate::git::probe::absolute_path(directory) || directory.starts_with('~'))
}

/// 键所在行（1 起）：第一处包含该键的行；找不到时为 1。
pub(crate) fn line_of(text: &str, key: &str) -> usize {
    text.lines()
        .position(|line| line.contains(key))
        .map(|index| index + 1)
        .unwrap_or(1)
}
