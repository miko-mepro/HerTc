//! 浮层状态机：种类、键位处理与交给编排层的结果。
//!
//! 同时只存在一个浮层；`Mode::Overlay` 与它同进同出。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use std::sync::Arc;

use crate::config::{Config, ConfigEdit};
use crate::overlay::global_menu::GlobalMenu;
use crate::release_notes::ReleaseContent;
use crate::integration::{Status, Target};
use crate::overlay::integration::{Integrations, KeyAction, Row};
use crate::overlay::list::List;
use crate::endpoint::{ActivateEndpoint, MachineTarget};
use crate::overlay::navigator::{self, Navigator};
use crate::overlay::settings::{self, Settings, SettingsSection};
use crate::overlay::text_input::TextInput;
use crate::workspace::close::CloseRequest;
use crate::workspace::ops::Target as StructureTarget;
use crate::worktree::model::{CreatePlan, Source, WorktreeEntry, default_path};
use crate::worktree::probe::{branch_exists_line, create_line, dirty_line, validate_branch};

/// 浮层种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKind {
    /// 新建 worktree：分支名输入与路径预览。
    WorktreeCreate,
    /// 打开已有 worktree：可过滤列表。
    WorktreeOpen,
    /// 删除 worktree：确认与脏提示。
    WorktreeRemove,
    /// 命名：新建或重命名 space、tab、pane。
    Rename,
    /// 键位帮助：分组列表、搜索与滚动。
    Help,
    /// 关闭确认：确认要关的 space、tab 或 pane。
    ConfirmClose,
    /// Settings：分节选择、配置编辑与 Integrations。
    Settings,
    /// 首次进入 session 时的引导。
    Onboarding,
    ProductAnnouncement,
    ReleaseNotes,
    /// Navigator：搜索并跳转到 space 或 pane。
    Navigator,
    /// 全局菜单：settings、keybinds、reload config、detach。
    GlobalMenu,
    /// 右键菜单：按右键命中的目标给出条目。
    ContextMenu,
}

/// 命名浮层的目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameTarget {
    /// 新建 space：确认时以输入为名新建。
    NewWorkspace {
        /// 发起新建的 space。
        source: String,
        /// 发起时选定的工作目录。
        cwd: Option<String>,
    },
    /// 已有 space。
    Workspace(String),
    /// 在 `space` 里新建 tab。
    NewTab(StructureTarget),
    /// 已有 tab。
    Tab {
        /// 所属 space。
        space: String,
        /// tab 标识。
        tab: String,
    },
    /// 已有 pane 的身份与父级。
    Pane(StructureTarget),
}

/// 一次命名请求：目标与确认后的名字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameRequest {
    /// 命名目标。
    pub target: RenameTarget,
    /// 确认后的名字。新建时，空值请求自动命名。
    pub label: String,
}

/// 一个按键的处理结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayOutcome {
    /// 浮层继续持有焦点。
    None,
    /// 关闭浮层，回到内容区。
    Close,
    /// 请编排层在目标机器上执行这条命令，结果回填给浮层。
    Exec(ExecRequest),
    /// 请编排层执行一个结构动作。
    Apply(ApplyRequest),
    /// 请编排层按命名目标改名。
    Rename(RenameRequest),
    /// 请编排层关闭已确认的目标和成员。
    Confirm(CloseRequest),
    /// 请编排层对 target 安装、更新或卸载。
    Integration(IntegrationAction),
    /// 已切换 Settings 节。
    SettingsSectionChanged,
    /// 请编排层保存 Settings 选中的值。
    SettingsEdit(ConfigEdit<'static>),
    /// 保存 Onboarding 偏好并进入 Integrations。
    CompleteOnboarding,
    OpenReleaseNotes,
    DismissRelease,
    /// 请编排层复核并切换到 Navigator 的目标。
    Navigate(navigator::Target),
    /// 打开所选 pane 的只读观察流。
    Peek(ActivateEndpoint),
    /// 查看所属 endpoint 的 machine 连接事实。
    MachineDiagnostics(MachineTarget),
    /// 请编排层派发这个既有动作。
    Action(crate::input::keys::Action),
    /// 请编排层执行右键菜单选中的条目。
    Context(crate::overlay::context_menu::Item),
}

/// integrations 浮层发出的操作意图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationAction {
    /// 安装或更新推荐的 targets。
    InstallRecommended,
    /// 卸载该 target；已通过确认。
    Uninstall(Target),
}

/// 要执行的命令与它的种类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecRequest {
    /// 命令种类，回填时按它决定下一步。
    pub kind: ExecKind,
    /// 交给目标机器 shell 的整行命令。
    pub line: String,
    /// 命令所在的机器；本机为 `None`。
    pub on: Option<String>,
}

/// 命令种类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecKind {
    /// 取得目标机器展开的目录，保留配置中的预览路径。
    Directory(String),
    /// 判断分支是否已存在。
    BranchCheck,
    /// 创建 worktree。
    Create,
    /// 判脏。
    Dirty,
}

/// 结构动作与它的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyRequest {
    /// 动作种类。
    pub kind: ApplyKind,
    /// checkout 路径。
    pub path: String,
    /// 列出该条目时在目标 machine 上取得的物理目录。
    pub checkout_path: Option<String>,
    /// space 的显示名（分支或路径末段）。
    pub label: String,
    /// 已打开该 checkout 的 space 标识；仅 `Focus` 时有值。
    pub space: Option<String>,
    /// 删除时是否强制。
    pub force: bool,
}

/// 结构动作种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyKind {
    /// 打开 checkout：已打开则聚焦，否则新建 space。
    Open,
    /// 删除 checkout。
    Remove,
    /// 聚焦已打开它的 space。
    Focus,
}

impl ApplyRequest {
    fn for_entry(kind: ApplyKind, entry: &WorktreeEntry, force: bool) -> Self {
        Self {
            kind,
            path: entry.path.clone(),
            checkout_path: entry.checkout_path.clone(),
            label: entry.label().to_owned(),
            space: if kind == ApplyKind::Focus { entry.open_space.clone() } else { None },
            force,
        }
    }
}

/// 正文最多显示的行数；渲染层可用 [`Overlay::body_visible`] 收紧。
const BODY_HEIGHT: u16 = 16;

/// help 浮层的搜索、滚动与上一次绘制写回的几何。
struct HelpState {
    /// 查询输入框。
    query: TextInput,
    /// 搜索框是否持有焦点。
    search_focused: bool,
    /// 正文滚动位置，0 为顶部。
    scroll: usize,
    /// 上一次绘制算出的最大滚动位置。
    max_scroll: usize,
    /// 上一次绘制算出的正文可见行数。
    viewport_rows: u16,
}

/// 关闭确认框要显示的目标与计数。
struct CloseConfirm {
    /// 确认后要关的目标。
    request: CloseRequest,
    /// space 的显示名。
    label: String,
}

/// 当前打开的一个浮层。
pub struct Overlay {
    kind: OverlayKind,
    title: String,
    input: Option<TextInput>,
    list: Option<List>,
    error: Option<String>,
    source: Option<Source>,
    directory: String,
    resolved_directory: Option<String>,
    entries: Vec<WorktreeEntry>,
    entry: Option<WorktreeEntry>,
    existing_branch: bool,
    base: Option<String>,
    remove_blocked: bool,
    remove_dirty_checked: bool,
    remove_requires_force: bool,
    pub worktree_busy: bool,
    /// 命名目标；仅 `Rename` 时有值。
    rename: Option<RenameTarget>,
    /// 空名或原名确认时用的默认名。
    default_name: String,
    /// help 状态；仅 `Help` 时有值。
    help: Option<HelpState>,
    /// 关闭确认的目标；仅 `ConfirmClose` 时有值。
    close_confirm: Option<CloseConfirm>,
    /// Settings 分节和选中项。
    settings: Option<Settings>,
    /// Integrations 节加载后的状态。
    integrations: Option<Integrations>,
    integration_target: Option<String>,
    integration_progress: Option<&'static str>,
    navigator: Option<Navigator>,
    /// 全局菜单的选中项；仅 `GlobalMenu` 时有值。
    menu_highlighted: usize,
    menu: GlobalMenu,
    pub menu_launcher: Option<crate::workspace::model::Rect>,
    pub release: Option<ReleaseOverlay>,
    /// 右键菜单的目标与选中项；仅 `ContextMenu` 时有值。
    context: Option<(crate::overlay::context_menu::Target, usize)>,
    /// 右键菜单的落点；仅 `ContextMenu` 时有值。
    context_anchor: Option<(u16, u16)>,
    context_target: Option<StructureTarget>,
    /// 打开菜单时聚焦的 pane，用于交换。
    context_source: Option<StructureTarget>,
}

/// 发布正文和当前视口中的滚动位置。
pub struct ReleaseOverlay {
    pub content: Arc<ReleaseContent>,
    pub scroll: usize,
    pub max_scroll: usize,
}

impl Overlay {
    /// 建一个只有种类的浮层；具体内容由 `overlay::worktree` 的三个构造器填。
    pub fn new(kind: OverlayKind) -> Self {
        let title = match kind {
            OverlayKind::WorktreeCreate => crate::i18n::text("new worktree", "新建 worktree"),
            OverlayKind::WorktreeOpen => crate::i18n::text("open worktree", "打开 worktree"),
            OverlayKind::WorktreeRemove => crate::i18n::text("delete worktree checkout?", "删除 worktree checkout？"),
            OverlayKind::Rename => crate::i18n::text("rename", "重命名"),
            OverlayKind::Help => crate::i18n::text("keybinds", "快捷键"),
            OverlayKind::ConfirmClose => crate::i18n::text("Close workspace?", "关闭 workspace？"),
            OverlayKind::Settings => crate::i18n::text("Settings", "设置"),
            OverlayKind::Onboarding => "hertc",
            OverlayKind::Navigator => "",
            OverlayKind::ProductAnnouncement | OverlayKind::ReleaseNotes | OverlayKind::GlobalMenu => "",
            OverlayKind::ContextMenu => "",
        };
        Self {
            kind,
            title: title.to_string(),
            input: None,
            list: None,
            error: None,
            source: None,
            directory: String::new(),
            resolved_directory: None,
            entries: Vec::new(),
            entry: None,
            existing_branch: false,
            base: None,
            remove_blocked: false,
            remove_dirty_checked: false,
            remove_requires_force: false,
            worktree_busy: false,
            rename: None,
            default_name: String::new(),
            help: None,
            close_confirm: None,
            settings: None,
            integrations: None,
            integration_target: None,
            integration_progress: None,
            navigator: None,
            menu_highlighted: 0,
            menu: GlobalMenu::default(),
            menu_launcher: None,
            release: None,
            context: None,
            context_anchor: None,
            context_target: None,
            context_source: None,
        }
    }

    /// 全局菜单浮层：选中项在第一项。
    pub fn global_menu() -> Self {
        Self::new(OverlayKind::GlobalMenu)
    }

    pub fn release(content: Arc<ReleaseContent>) -> Self {
        let mut overlay = Self::new(match *content {
            ReleaseContent::ProductAnnouncement { .. } => OverlayKind::ProductAnnouncement,
            ReleaseContent::ReleaseNotes { .. } => OverlayKind::ReleaseNotes,
        });
        overlay.release = Some(ReleaseOverlay { content, scroll: 0, max_scroll: 0 });
        overlay
    }

    pub fn menu(&self) -> GlobalMenu { self.menu }

    pub fn set_menu(&mut self, menu: GlobalMenu) {
        let action = self.menu.items().nth(self.menu_highlighted).map(|item| item.action);
        self.menu_highlighted = menu.items().position(|item| Some(item.action) == action)
            .unwrap_or(0);
        self.menu = menu;
    }

    pub fn select_menu_row(&mut self, index: usize) {
        self.menu_highlighted = self.menu.moved(index, 0);
    }

    /// 全局菜单的选中下标。
    pub fn menu_highlighted(&self) -> usize {
        self.menu_highlighted
    }

    /// 右键菜单浮层：给定目标与落点，选中项在第一项。
    pub fn context_menu(
        target: crate::overlay::context_menu::Target,
        structure: StructureTarget,
        source: Option<StructureTarget>,
        anchor: (u16, u16),
    ) -> Self {
        let mut overlay = Self::new(OverlayKind::ContextMenu);
        overlay.context = Some((target, 0));
        overlay.context_anchor = Some(anchor);
        overlay.context_target = Some(structure);
        overlay.context_source = source;
        overlay
    }

    /// 取出菜单打开时捕获的目标与交换源。
    pub fn context_targets(self) -> Option<(StructureTarget, Option<StructureTarget>)> {
        Some((self.context_target?, self.context_source))
    }

    /// 右键菜单的落点（列、行）；仅右键菜单有值。
    pub fn context_anchor(&self) -> Option<(u16, u16)> {
        self.context_anchor
    }

    /// 右键菜单的目标与选中下标。
    pub fn context(&self) -> Option<(crate::overlay::context_menu::Target, usize)> {
        self.context
    }

    /// 选中鼠标命中的条目。
    pub fn select_context_row(&mut self, index: usize) {
        if let Some((_, highlighted)) = &mut self.context {
            *highlighted = index;
        }
    }

    /// Settings 打开时显示 Theme，配置行取当前生效值。
    pub fn settings(config: &Config) -> Self {
        let mut overlay = Self::new(OverlayKind::Settings);
        overlay.settings = Some(Settings::new(config));
        overlay
    }

    /// 构造已加载 Integrations 的 Settings。
    pub fn integrations(rows: [Row; Target::ALL.len()]) -> Self {
        let mut overlay = Self::settings(&Config::default());
        overlay.select_settings_section(SettingsSection::Integrations);
        overlay.set_integration_rows(rows);
        overlay
    }

    pub fn settings_state(&self) -> Option<&Settings> {
        self.settings.as_ref()
    }

    pub fn refresh_settings_theme(
        &mut self,
        config: &Config,
        appearance: Option<crate::host::HostAppearance>,
    ) {
        if let Some(settings) = &mut self.settings {
            settings.refresh_theme(config, appearance);
        }
    }

    /// 以当前 pane 为初始选择打开 Navigator。
    pub fn navigator(focus: Option<ActivateEndpoint>) -> Self {
        let mut overlay = Self::new(OverlayKind::Navigator);
        overlay.navigator = Some(Navigator::new(focus));
        overlay
    }

    pub fn navigator_state(&self) -> Option<&Navigator> {
        self.navigator.as_ref()
    }

    pub fn navigator_state_mut(&mut self) -> Option<&mut Navigator> {
        self.navigator.as_mut()
    }

    pub fn select_settings_section(&mut self, section: SettingsSection) -> OverlayOutcome {
        if self
            .settings
            .as_mut()
            .is_some_and(|state| state.select_section(section))
        {
            self.error = None;
            OverlayOutcome::SettingsSectionChanged
        } else {
            OverlayOutcome::None
        }
    }

    pub fn select_settings_row(&mut self, index: usize) -> OverlayOutcome {
        let Some(state) = self.settings.as_mut() else {
            return OverlayOutcome::None;
        };
        if state.section() == SettingsSection::Integrations {
            if let Some(integrations) = &mut self.integrations {
                integrations.select(index);
            }
        } else if let settings::KeyAction::Save(edit) = state.click(index) {
            return OverlayOutcome::SettingsEdit(edit);
        }
        OverlayOutcome::None
    }

    pub fn mark_settings_saved(&mut self) {
        if let Some(state) = &mut self.settings {
            state.mark_saved();
        }
    }

    pub fn set_integration_rows(&mut self, rows: [Row; Target::ALL.len()]) {
        if let Some(state) = &mut self.integrations {
            state.update_rows(rows);
        } else {
            self.integrations = Some(Integrations::new(rows));
        }
    }

    pub fn clear_integration_rows(&mut self) {
        self.integrations = None;
        self.integration_target = None;
        self.integration_progress = None;
    }

    pub fn set_integration_target(&mut self, target: String) {
        self.integration_target = Some(target);
    }

    pub fn integration_target(&self) -> Option<&str> {
        self.integration_target.as_deref()
    }

    pub fn set_integration_progress(&mut self, progress: Option<&'static str>) {
        self.integration_progress = progress;
    }

    pub fn integration_progress(&self) -> Option<&'static str> {
        self.integration_progress
    }

    /// Integrations 节当前状态。
    pub fn integration_state(&self) -> Option<&Integrations> {
        self.integrations.as_ref()
    }

    /// 选中行对应的 target；仅 integrations 浮层有值。
    pub fn selected_integration(&self) -> Option<Target> {
        self.integrations
            .as_ref()
            .map(Integrations::selected_target)
    }

    /// 卸载确认目标；仅 integrations 浮层处于确认状态时有值。
    pub fn integration_confirming(&self) -> Option<Target> {
        self.integrations
            .as_ref()
            .and_then(Integrations::confirming)
    }

    /// 写回某 target 的最新状态；选中行不变。
    pub fn set_integration_status(&mut self, target: Target, status: Status) {
        if let Some(state) = self.integrations.as_mut() {
            state.set_status(target, status);
        }
    }

    /// 写回某 target 的最新可用性；选中行不变。
    pub fn set_integration_available(&mut self, target: Target, available: bool) {
        if let Some(state) = self.integrations.as_mut() {
            state.set_available(target, available);
        }
    }

    pub fn set_integration_result(&mut self, target: Target, result: String) {
        if let Some(state) = self.integrations.as_mut() {
            state.set_result(target, result);
        }
    }

    /// 关闭确认框：标题固定，正文是 space 名与 pane 总数。
    pub fn confirm_close(request: CloseRequest, label: &str) -> Self {
        let mut overlay = Self::new(OverlayKind::ConfirmClose);
        if request.worktree_group_len() > 1 {
            overlay.title = crate::i18n::text("Close worktree group?", "关闭 worktree 分组？").to_string();
        }
        overlay.close_confirm = Some(CloseConfirm {
            request,
            label: label.to_string(),
        });
        overlay
    }

    /// 确认后要关的目标；仅关闭确认框有值。
    pub fn close_request(&self) -> Option<&CloseRequest> {
        self.close_confirm.as_ref().map(|confirm| &confirm.request)
    }

    /// help 浮层：空查询、未聚焦搜索、滚动在顶部。
    pub fn help() -> Self {
        let mut overlay = Self::new(OverlayKind::Help);
        overlay.help = Some(HelpState {
            query: TextInput::new(""),
            search_focused: false,
            scroll: 0,
            max_scroll: 0,
            viewport_rows: 0,
        });
        overlay
    }

    /// help 查询输入框；仅 help 浮层有值。
    pub fn help_query(&self) -> Option<&TextInput> {
        self.help.as_ref().map(|help| &help.query)
    }

    /// help 搜索框是否持有焦点。
    pub fn help_search_focused(&self) -> bool {
        self.help.as_ref().is_some_and(|help| help.search_focused)
    }

    /// help 正文当前滚动位置；不是 help 浮层时为 0。
    pub fn help_scroll(&self) -> usize {
        self.help.as_ref().map(|help| help.scroll).unwrap_or(0)
    }

    /// 滚动 help 正文，按绘制写回的上限收紧。
    pub fn scroll_help(&mut self, delta: isize) {
        if let Some(help) = self.help.as_mut() {
            let next = if delta >= 0 {
                help.scroll.saturating_add(delta as usize)
            } else {
                help.scroll.saturating_sub(delta.unsigned_abs())
            };
            help.scroll = next.min(help.max_scroll);
        }
    }

    pub fn scroll_body(&mut self, delta: isize) {
        if let Some(release) = &mut self.release {
            release.scroll = release.scroll.saturating_add_signed(delta).min(release.max_scroll);
        } else {
            self.scroll_help(delta);
        }
    }

    pub fn set_body_scroll(&mut self, offset: usize) {
        if let Some(release) = &mut self.release {
            release.scroll = offset.min(release.max_scroll);
        } else {
            self.set_help_scroll(offset);
        }
    }

    /// 把 help 正文滚到给定位置，并按绘制写回的上限收紧。
    pub fn set_help_scroll(&mut self, offset: usize) {
        if let Some(help) = self.help.as_mut() {
            help.scroll = offset.min(help.max_scroll);
        }
    }

    /// 绘制算出的正文上限与可见行数写回，后续按键按它收紧滚动。
    pub fn set_help_geometry(&mut self, max_scroll: usize, viewport_rows: u16) {
        if let Some(help) = self.help.as_mut() {
            help.max_scroll = max_scroll;
            help.viewport_rows = viewport_rows;
            help.scroll = help.scroll.min(max_scroll);
        }
    }

    /// 命名浮层：`initial` 为初值，`prefilled` 为真时从全选状态开始。
    pub fn rename(
        target: RenameTarget,
        initial: &str,
        prefilled: bool,
        default_name: &str,
    ) -> Self {
        let title = match &target {
            RenameTarget::NewWorkspace { .. } => crate::i18n::text("new workspace", "新建 workspace"),
            RenameTarget::Workspace(_) => crate::i18n::text("rename workspace", "重命名 workspace"),
            RenameTarget::NewTab(_) => crate::i18n::text("new tab", "新建 tab"),
            RenameTarget::Tab { .. } => crate::i18n::text("rename tab", "重命名 tab"),
            RenameTarget::Pane(_) => crate::i18n::text("rename pane", "重命名 pane"),
        };
        let mut overlay = Self::new(OverlayKind::Rename);
        overlay.title = title.to_string();
        overlay.input = Some(if prefilled {
            TextInput::new_prefilled(initial)
        } else {
            TextInput::new(initial)
        });
        overlay.default_name = default_name.to_string();
        overlay.rename = Some(target);
        overlay
    }

    /// 命名目标；仅命名浮层有值。
    pub fn rename_target(&self) -> Option<&RenameTarget> {
        self.rename.as_ref()
    }

    /// 浮层种类。
    pub fn kind(&self) -> OverlayKind {
        self.kind
    }

    /// 标题。
    pub fn title(&self) -> String {
        self.title.clone()
    }

    /// 正文行（列表项、提示、错误原因）。
    pub fn body(&self) -> Vec<String> {
        self.body_visible(BODY_HEIGHT)
    }

    /// 按渲染高度给出正文行；列表随选中项滚动。
    pub fn body_visible(&self, height: u16) -> Vec<String> {
        match self.kind {
            OverlayKind::GlobalMenu => {
                return self.menu.rows(self.menu_highlighted)
                    .into_iter()
                    .map(|(label, selected)| format!("{}{label}", if selected { "› " } else { "  " }))
                    .collect();
            }
            OverlayKind::ContextMenu => {
                return match self.context {
                    Some((target, highlighted)) => {
                        crate::overlay::context_menu::rows(target, highlighted)
                            .into_iter()
                            .map(|(label, selected)| {
                                format!("{}{label}", if selected { "› " } else { "  " })
                            })
                            .collect()
                    }
                    None => Vec::new(),
                };
            }
            OverlayKind::Rename => return vec![crate::i18n::text("Enter confirm · Esc cancel", "Enter 确认 · Esc 取消").to_string()],
            OverlayKind::Help | OverlayKind::Navigator | OverlayKind::Onboarding
            | OverlayKind::ReleaseNotes | OverlayKind::ProductAnnouncement => return Vec::new(),
            OverlayKind::ConfirmClose => {
                let Some(confirm) = &self.close_confirm else {
                    return Vec::new();
                };
                let spaces = confirm.request.worktree_group_len();
                let count = confirm.request.pane_count();
                let panes = match crate::i18n::language() {
                    crate::i18n::Language::En => {
                        if count == 1 { "1 pane".to_string() } else { format!("{count} panes") }
                    }
                    crate::i18n::Language::ZhHans => format!("{count} 个 pane"),
                };
                let scope = if spaces > 1 {
                    match crate::i18n::language() {
                        crate::i18n::Language::En => format!("{spaces} workspaces, {panes}"),
                        crate::i18n::Language::ZhHans => format!("{spaces} 个 workspace，{panes}"),
                    }
                } else {
                    panes
                };
                return vec![format!("{} — {scope}", confirm.label)];
            }
            OverlayKind::WorktreeCreate => {
                let (Some(source), Some(path)) = (&self.source, self.checkout_preview()) else {
                    return vec![
                        crate::i18n::text("path unavailable", "路径不可用").to_string(),
                        crate::i18n::text("Esc cancel", "Esc 取消").to_string(),
                    ];
                };
                vec![
                    format!("{}: {}", crate::i18n::text("repo", "仓库"), source.repo_root),
                    format!("{}: {path}", crate::i18n::text("path", "路径")),
                    crate::i18n::text("Enter create · Esc cancel", "Enter 创建 · Esc 取消").to_string(),
                ]
            }
            OverlayKind::WorktreeOpen => {
                let Some(list) = &self.list else {
                    return Vec::new();
                };
                let visible = list.visible_with_selection(height);
                if visible.is_empty() {
                    return vec![crate::i18n::text("(no match)", "（无匹配）").to_string()];
                }
                visible
                    .into_iter()
                    .map(|(selected, item)| format!("{}{item}", if selected { "› " } else { "  " }))
                    .collect()
            }
            OverlayKind::WorktreeRemove => {
                let Some(entry) = &self.entry else {
                    return Vec::new();
                };
                let branch = entry.branch.as_deref().unwrap_or("(detached)");
                let mut lines = vec![
                    format!("{}: {}", crate::i18n::text("path", "路径"), entry.path),
                    format!("{}: {branch}", crate::i18n::text("branch", "分支")),
                ];
                // 被拒绝的原因由 `error` 承载，正文只留操作提示。
                if self.remove_requires_force {
                    lines.push(crate::i18n::text(
                        "press Enter again to force delete",
                        "再按 Enter 强制删除",
                    ).to_string());
                } else if !self.remove_blocked {
                    lines.push(crate::i18n::text(
                        "Enter check and delete · Esc cancel",
                        "Enter 判脏并删除 · Esc 取消",
                    ).to_string());
                }
                lines
            }
            OverlayKind::Settings => self
                .integrations
                .as_ref()
                .map(|state| state.body_lines(height as usize))
                .unwrap_or_default(),
        }
    }

    /// 有输入框时返回它。
    pub fn input(&self) -> Option<&TextInput> {
        self.input.as_ref()
    }

    /// 当前浮层是否接收文本粘贴。
    pub fn paste_target_active(&self) -> bool {
        self.input.is_some()
            || self.help_search_focused()
            || self.navigator.as_ref().is_some_and(navigator::Navigator::paste_target_active)
    }

    /// 将文本插入有焦点的编辑区，并同步依赖查询的列表。
    pub fn paste(&mut self, text: &str) {
        if let Some(navigator) = self.navigator.as_mut() {
            navigator.paste(text);
        } else if let Some(help) = self.help.as_mut().filter(|help| help.search_focused) {
            if help.query.insert(text) {
                help.scroll = 0;
            }
        } else if let Some(input) = self.input.as_mut() {
            if input.insert(text) { self.error = None; }
            if let Some(list) = self.list.as_mut() {
                list.set_query(input.value());
            }
        }
    }

    /// 输入框的字段名，画在输入框前面。
    pub fn input_label(&self) -> &'static str {
        match self.kind {
            OverlayKind::WorktreeCreate => crate::i18n::text("branch", "分支"),
            OverlayKind::Rename => crate::i18n::text("name", "名称"),
            OverlayKind::WorktreeOpen | OverlayKind::WorktreeRemove => "",
            OverlayKind::Help
            | OverlayKind::ConfirmClose
            | OverlayKind::Settings
            | OverlayKind::Onboarding
            | OverlayKind::ReleaseNotes
            | OverlayKind::ProductAnnouncement
            | OverlayKind::Navigator
            | OverlayKind::GlobalMenu
            | OverlayKind::ContextMenu => "",
        }
    }

    /// 当前错误原因。
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// 记录调用方回填的错误原因；`None` 清除。
    pub fn set_error(&mut self, error: Option<String>) {
        self.error = error;
    }

    /// 重试删除时从当前 checkout 的脏检查开始。
    pub fn retry_remove(&mut self) {
        self.remove_dirty_checked = false;
        self.remove_requires_force = false;
    }

    pub fn worktree_source(&self) -> Option<&Source> { self.source.as_ref() }

    pub fn checkout_preview(&self) -> Option<String> {
        Some(default_path(&self.directory, &self.source.as_ref()?.repo_name, self.input.as_ref()?.value()))
    }

    pub fn worktree_list(&self) -> Option<(&List, &[WorktreeEntry])> {
        Some((self.list.as_ref()?, &self.entries))
    }

    pub fn remove_entry(&self) -> Option<&WorktreeEntry> { self.entry.as_ref() }

    pub fn remove_requires_force(&self) -> bool { self.remove_requires_force }

    pub fn focus_worktree_search(&mut self) {
        if self.list.is_some() && self.input.is_none() {
            self.input = Some(TextInput::new(""));
        }
    }

    /// 点击使用绘制时的 checkout 路径，再复核它仍在当前筛选结果中。
    pub fn open_worktree_path(&mut self, path: &str) -> OverlayOutcome {
        if let Some(original) = self.entries.iter().position(|entry| entry.path == path)
            && let Some(list) = &mut self.list
            && list.select_original(original)
        {
            return self.confirm_open();
        }
        OverlayOutcome::None
    }

    /// 设置新建时的分支来源：是否检出已有分支，以及新建分支的起点。
    pub fn set_create_options(&mut self, existing_branch: bool, base: Option<String>) {
        self.existing_branch = existing_branch;
        self.base = base;
    }

    /// 回填判脏结果。脏时进入强制确认，干净时直接产出删除请求。
    pub fn resolve_dirty(&mut self, dirty: bool) -> OverlayOutcome {
        if self.kind != OverlayKind::WorktreeRemove || self.remove_blocked {
            return OverlayOutcome::None;
        }
        self.remove_dirty_checked = true;
        if dirty {
            self.remove_requires_force = true;
            self.error = Some("检出有未提交改动或未跟踪文件，再按 Enter 强制删除".to_string());
            return OverlayOutcome::None;
        }
        self.remove_requires_force = false;
        self.error = None;
        match self.entry.as_ref() {
            Some(entry) => OverlayOutcome::Apply(ApplyRequest::for_entry(ApplyKind::Remove, entry, false)),
            None => OverlayOutcome::None,
        }
    }

    /// 处理一个按键。
    pub fn handle_key(&mut self, key: KeyEvent) -> OverlayOutcome {
        if let Some(release) = &mut self.release {
            release.scroll = match key.code {
                KeyCode::Enter | KeyCode::Esc => return OverlayOutcome::DismissRelease,
                KeyCode::Up | KeyCode::Char('k') => release.scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => release.scroll.saturating_add(1),
                KeyCode::PageUp => release.scroll.saturating_sub(8),
                KeyCode::PageDown => release.scroll.saturating_add(8),
                KeyCode::Home => 0,
                KeyCode::End => release.max_scroll,
                _ => return OverlayOutcome::None,
            }.min(release.max_scroll);
            return OverlayOutcome::None;
        }
        if self.kind == OverlayKind::Help {
            return self.help_key(key);
        }
        if self.kind == OverlayKind::ConfirmClose {
            return self.close_key(key);
        }
        if self.kind == OverlayKind::Settings {
            return self.settings_key(key);
        }
        if self.kind == OverlayKind::Onboarding {
            return match key.code {
                KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => OverlayOutcome::CompleteOnboarding,
                _ => OverlayOutcome::None,
            };
        }
        if let Some(state) = &mut self.navigator {
            return match state.key(key) {
                navigator::KeyAction::Consumed => OverlayOutcome::None,
                navigator::KeyAction::Close => OverlayOutcome::Close,
                navigator::KeyAction::Confirm(target) => OverlayOutcome::Navigate(target),
                navigator::KeyAction::Peek(request) => OverlayOutcome::Peek(request),
                navigator::KeyAction::Diagnose(target) => OverlayOutcome::MachineDiagnostics(target),
            };
        }
        if self.kind == OverlayKind::GlobalMenu {
            return self.global_menu_key(key);
        }
        if self.kind == OverlayKind::ContextMenu {
            return self.context_menu_key(key);
        }
        if self.kind == OverlayKind::Rename
            && (key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL
                || key.code == KeyCode::Backspace && key.modifiers.contains(KeyModifiers::SUPER))
        {
            if let Some(input) = &mut self.input {
                input.clear();
            }
            return OverlayOutcome::None;
        }
        match key.code {
            KeyCode::Esc => OverlayOutcome::Close,
            KeyCode::Enter => self.confirm(),
            KeyCode::Char('/') if self.list.is_some() && self.input.is_none() => {
                self.focus_worktree_search();
                OverlayOutcome::None
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Char('p' | 'n') if self.list.is_some()
                && (matches!(key.code, KeyCode::Up | KeyCode::Down) || key.modifiers == KeyModifiers::CONTROL) => {
                let list = self.list.as_mut().expect("worktree 列表已打开");
                if matches!(key.code, KeyCode::Up | KeyCode::Char('p')) {
                    list.up();
                } else {
                    list.down();
                }
                OverlayOutcome::None
            }
            _ => {
                self.edit_key(key);
                OverlayOutcome::None
            }
        }
    }

    /// 全局菜单的按键：上下移动并夹取首尾，enter 派发选中条目，esc 关闭。
    fn global_menu_key(&mut self, key: KeyEvent) -> OverlayOutcome {
        match key.code {
            KeyCode::Esc => OverlayOutcome::Close,
            KeyCode::Up => {
                self.menu_highlighted = self.menu.moved(self.menu_highlighted, -1);
                OverlayOutcome::None
            }
            KeyCode::Down => {
                self.menu_highlighted = self.menu.moved(self.menu_highlighted, 1);
                OverlayOutcome::None
            }
            KeyCode::Enter => self.menu.activate(self.menu_highlighted),
            _ => OverlayOutcome::None,
        }
    }

    /// 右键菜单的按键：上下移动并夹取首尾，enter 派发选中条目，esc 关闭。
    fn context_menu_key(&mut self, key: KeyEvent) -> OverlayOutcome {
        let Some((target, highlighted)) = self.context else {
            return OverlayOutcome::Close;
        };
        let count = crate::overlay::context_menu::items(target).len();
        match key.code {
            KeyCode::Esc => OverlayOutcome::Close,
            KeyCode::Up => {
                self.context = Some((
                    target,
                    crate::overlay::context_menu::moved(highlighted, -1, count),
                ));
                OverlayOutcome::None
            }
            KeyCode::Down => {
                self.context = Some((
                    target,
                    crate::overlay::context_menu::moved(highlighted, 1, count),
                ));
                OverlayOutcome::None
            }
            KeyCode::Enter => match crate::overlay::context_menu::action(target, highlighted) {
                Some(item) => OverlayOutcome::Context(item),
                None => OverlayOutcome::Close,
            },
            _ => OverlayOutcome::None,
        }
    }

    /// 关闭确认框的按键：enter 确认，esc 取消，其余键被吞。
    fn close_key(&mut self, key: KeyEvent) -> OverlayOutcome {
        match key.code {
            KeyCode::Esc => OverlayOutcome::Close,
            KeyCode::Enter => match self.close_request() {
                Some(request) => OverlayOutcome::Confirm(request.clone()),
                None => OverlayOutcome::Close,
            },
            _ => OverlayOutcome::None,
        }
    }

    fn settings_key(&mut self, key: KeyEvent) -> OverlayOutcome {
        if self.integration_confirming().is_some() {
            return self.integrations_key(key);
        }
        let Some(state) = &mut self.settings else {
            return OverlayOutcome::Close;
        };
        match state.key(key) {
            settings::KeyAction::Consumed => OverlayOutcome::None,
            settings::KeyAction::Close => OverlayOutcome::Close,
            settings::KeyAction::SectionChanged => {
                self.error = None;
                OverlayOutcome::SettingsSectionChanged
            }
            settings::KeyAction::Save(edit) => OverlayOutcome::SettingsEdit(edit),
            settings::KeyAction::Integration => self.integrations_key(key),
        }
    }

    /// Integrations 节的按键：移动、安装、卸载确认与关闭。
    fn integrations_key(&mut self, key: KeyEvent) -> OverlayOutcome {
        let Some(state) = self.integrations.as_mut() else {
            return if key.code == KeyCode::Esc {
                OverlayOutcome::Close
            } else {
                OverlayOutcome::None
            };
        };
        match state.key(key) {
            KeyAction::Consumed => OverlayOutcome::None,
            KeyAction::Close => OverlayOutcome::Close,
            KeyAction::InstallRecommended => {
                OverlayOutcome::Integration(IntegrationAction::InstallRecommended)
            }
            KeyAction::Uninstall(target) => {
                OverlayOutcome::Integration(IntegrationAction::Uninstall(target))
            }
        }
    }

    /// help 浮层的按键：搜索框优先，其次滚动与关闭。
    fn help_key(&mut self, key: KeyEvent) -> OverlayOutcome {
        let Some(help) = self.help.as_mut() else {
            return OverlayOutcome::Close;
        };
        if help.search_focused {
            if let Some(changed) = help.query.key(key) {
                if changed {
                    help.scroll = 0;
                }
                return OverlayOutcome::None;
            }
            match key.code {
                KeyCode::Esc => {
                    help.search_focused = false;
                    help.query.clear();
                    help.scroll = 0;
                }
                KeyCode::Enter => return OverlayOutcome::Close,
                KeyCode::Char('p') if key.modifiers == KeyModifiers::CONTROL => {
                    help.scroll = help.scroll.saturating_sub(1);
                }
                KeyCode::Char('n') if key.modifiers == KeyModifiers::CONTROL => {
                    help.scroll = (help.scroll + 1).min(help.max_scroll);
                }
                KeyCode::Up => help.scroll = help.scroll.saturating_sub(1),
                KeyCode::Down => help.scroll = (help.scroll + 1).min(help.max_scroll),
                KeyCode::PageUp => help.scroll = help.scroll.saturating_sub(8),
                KeyCode::PageDown => {
                    help.scroll = help.scroll.saturating_add(8).min(help.max_scroll);
                }
                _ => {}
            }
            return OverlayOutcome::None;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('?') => {
                return OverlayOutcome::Close;
            }
            KeyCode::Char('/') => help.search_focused = true,
            KeyCode::Char('j') | KeyCode::Down => {
                help.scroll = (help.scroll + 1).min(help.max_scroll);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                help.scroll = help.scroll.saturating_sub(1);
            }
            KeyCode::PageDown => {
                help.scroll = help.scroll.saturating_add(8).min(help.max_scroll);
            }
            KeyCode::PageUp => help.scroll = help.scroll.saturating_sub(8),
            KeyCode::Home => help.scroll = 0,
            KeyCode::End => help.scroll = help.max_scroll,
            _ => {}
        }
        OverlayOutcome::None
    }

    /// 按键交给输入框；返回输入框有没有接手。
    fn edit_key(&mut self, key: KeyEvent) -> bool {
        let query = {
            let Some(input) = &mut self.input else {
                return false;
            };
            let Some(changed) = input.key(key) else { return false; };
            if changed { self.error = None; }
            input.value().to_string()
        };
        if self.kind == OverlayKind::WorktreeOpen
            && let Some(list) = &mut self.list
        {
            list.set_query(&query);
        }
        true
    }

    fn confirm(&mut self) -> OverlayOutcome {
        match self.kind {
            OverlayKind::WorktreeCreate => self.confirm_create(),
            OverlayKind::WorktreeOpen => self.confirm_open(),
            OverlayKind::WorktreeRemove => self.confirm_remove(),
            OverlayKind::Rename => self.confirm_rename(),
            OverlayKind::Help => OverlayOutcome::None,
            OverlayKind::ConfirmClose => OverlayOutcome::None,
            OverlayKind::Settings
            | OverlayKind::Onboarding
            | OverlayKind::ReleaseNotes
            | OverlayKind::ProductAnnouncement
            | OverlayKind::Navigator
            | OverlayKind::GlobalMenu
            | OverlayKind::ContextMenu => OverlayOutcome::None,
        }
    }

    /// 确认命名：新建目标的空名与预填名表示自动命名。
    fn confirm_rename(&mut self) -> OverlayOutcome {
        let Some(target) = self.rename.clone() else {
            return OverlayOutcome::Close;
        };
        let label = match &mut self.input {
            Some(input) => {
                input.trim();
                input.value().to_string()
            }
            None => String::new(),
        };
        let label = match &target {
            RenameTarget::NewWorkspace { .. } | RenameTarget::NewTab(_)
                if label == self.default_name =>
            {
                String::new()
            }
            _ => label,
        };
        OverlayOutcome::Rename(RenameRequest { target, label })
    }

    fn confirm_create(&mut self) -> OverlayOutcome {
        if self.source.is_none() {
            return OverlayOutcome::None;
        }
        let Some(input) = &mut self.input else { return OverlayOutcome::None; };
        input.trim();
        let branch = input.value();
        if let Err(error) = validate_branch(branch) {
            self.error = Some(error.to_string());
            return OverlayOutcome::None;
        }
        self.error = None;
        OverlayOutcome::Exec(ExecRequest {
            kind: ExecKind::BranchCheck,
            line: branch_exists_line(branch),
            on: self.on(),
        })
    }

    /// 回填分支是否已存在，按结果生成检出或新建命令。
    pub fn resolve_branch_exists(&mut self, exists: bool) -> OverlayOutcome {
        self.existing_branch = exists;
        let Some(plan) = self.create_plan() else {
            return OverlayOutcome::None;
        };
        match create_line(&plan) {
            Ok(line) => {
                self.error = None;
                OverlayOutcome::Exec(ExecRequest {
                    kind: ExecKind::Create,
                    line,
                    on: self.on(),
                })
            }
            Err(error) => {
                self.error = Some(error.to_string());
                OverlayOutcome::None
            }
        }
    }

    /// 创建与随后打开 checkout 共用浮层捕获的目录和分支。
    pub fn create_plan(&self) -> Option<CreatePlan> {
        let source = self.source.as_ref()?;
        let branch = self.input.as_ref()?.value();
        Some(CreatePlan {
            repo_root: source.repo_root.clone(),
            branch: branch.to_string(),
            base: self.base.clone(),
            path: default_path(self.resolved_directory.as_deref().unwrap_or(&self.directory), &source.repo_name, branch),
            label: branch.to_string(),
            existing_branch: self.existing_branch,
        })
    }

    pub fn set_resolved_directory(&mut self, directory: String) {
        self.resolved_directory = Some(directory);
    }

    fn confirm_open(&mut self) -> OverlayOutcome {
        let Some(list) = &self.list else {
            return OverlayOutcome::None;
        };
        let Some(original) = list.selected_original() else {
            return OverlayOutcome::None;
        };
        let entry = &self.entries[original];
        if entry.is_bare || entry.is_prunable {
            self.error = Some(format!("{} 无可用 checkout（{}）", entry.path, entry.status_label()));
            return OverlayOutcome::None;
        }
        if entry.checkout_path.is_none() {
            self.error = Some(format!("无法复核所选 checkout 的路径：{}", entry.path));
            return OverlayOutcome::None;
        }
        self.error = None;
        let kind = if entry.open_space.is_some() { ApplyKind::Focus } else { ApplyKind::Open };
        OverlayOutcome::Apply(ApplyRequest::for_entry(kind, entry, false))
    }

    fn confirm_remove(&mut self) -> OverlayOutcome {
        if self.remove_blocked {
            return OverlayOutcome::None;
        }
        let Some(entry) = self.entry.as_ref() else { return OverlayOutcome::None; };
        let Some(path) = &entry.checkout_path else {
            self.error = Some("无法复核所选 checkout 的路径".into());
            return OverlayOutcome::None;
        };
        if !self.remove_dirty_checked {
            return OverlayOutcome::Exec(ExecRequest {
                kind: ExecKind::Dirty,
                line: dirty_line(path),
                on: self.on(),
            });
        }
        OverlayOutcome::Apply(ApplyRequest::for_entry(ApplyKind::Remove, entry, self.remove_requires_force))
    }

    fn on(&self) -> Option<String> {
        self.source
            .as_ref()
            .and_then(|source| source.machine.clone())
    }

    pub(crate) fn set_source(&mut self, source: Source) {
        self.source = Some(source);
    }

    pub(crate) fn set_input(&mut self, input: TextInput) {
        self.input = Some(input);
    }

    pub(crate) fn set_directory(&mut self, directory: &str) {
        self.directory = directory.to_string();
    }

    pub(crate) fn set_list(&mut self, list: List, entries: Vec<WorktreeEntry>) {
        self.list = Some(list);
        self.entries = entries;
    }

    pub(crate) fn set_remove(&mut self, entry: WorktreeEntry) {
        self.entry = Some(entry);
    }

    pub(crate) fn set_remove_blocked(&mut self, blocked: bool) {
        self.remove_blocked = blocked;
        if blocked {
            self.error = Some("主工作树不能删除".to_string());
        }
    }
}

