//! 键位表：动作、默认绑定、配置解析与冲突诊断。
//!
//! 动作名、默认键与键位字符串形式取上游 `KeybindAction` 与 `Keybinds` 的标识符。
//! 一个动作可以绑多个组合键，每个绑定是前缀触发或直连触发；按编号切换的动作
//! 用 `1..9` 范围一次展开。

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// TUI 动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    /// 焦点左移。
    FocusPaneLeft,
    /// 焦点下移。
    FocusPaneDown,
    /// 焦点上移。
    FocusPaneUp,
    /// 焦点右移。
    FocusPaneRight,
    /// 上一个 workspace。
    PreviousWorkspace,
    /// 下一个 workspace。
    NextWorkspace,
    /// 按编号切到 workspace。
    SwitchWorkspace(usize),
    /// 按编号聚焦 agent。
    FocusAgent(usize),
    /// 新建 workspace。
    NewWorkspace,
    /// 重命名 workspace。
    RenameWorkspace,
    /// 关闭 workspace。
    CloseWorkspace,
    /// 新建 tab。
    NewTab,
    /// 重命名 tab。
    RenameTab,
    /// 上一个 tab。
    PreviousTab,
    /// 下一个 tab。
    NextTab,
    /// 把 tab 往前移动。
    MoveTabPrevious,
    /// 把 tab 往后移动。
    MoveTabNext,
    /// 按编号切到 tab。
    SwitchTab(usize),
    /// 关闭 tab。
    CloseTab,
    /// 重命名 pane。
    RenamePane,
    /// 向 `a` 侧分屏。
    SwapPaneLeft,
    /// 向下交换 pane。
    SwapPaneDown,
    /// 向上交换 pane。
    SwapPaneUp,
    /// 向右交换 pane。
    SwapPaneRight,
    /// 循环切换到下一个 pane。
    CyclePaneNext,
    /// 循环切换到上一个 pane。
    CyclePanePrevious,
    /// 左右分屏。
    SplitVertical,
    /// 上下分屏。
    SplitHorizontal,
    /// 关闭 pane。
    ClosePane,
    /// 切换 zoom。
    Zoom,
    /// 进入调整模式。
    EnterResizeMode,
    /// 向左调整分割线比例。
    ResizePaneLeft,
    /// 向下调整分割线比例。
    ResizePaneDown,
    /// 向上调整分割线比例。
    ResizePaneUp,
    /// 向右调整分割线比例。
    ResizePaneRight,
    /// 跳回上一个焦点 pane。
    LastPane,
    /// 聚焦上一个 agent。
    PreviousAgent,
    /// 聚焦下一个 agent。
    NextAgent,
    /// 展开或收起侧栏。
    ToggleSidebar,
    /// 新建 worktree。
    NewWorktree,
    /// 打开已有 worktree。
    OpenWorktree,
    /// 删除 worktree。
    RemoveWorktree,
    /// 重新读取配置。
    ReloadConfig,
    /// 退出 TUI（core 的会话保留）。
    Detach,
    /// 显示键位帮助。
    Help,
    /// 进入聚焦 pane 的 copy mode。
    CopyMode,
    /// 打开聚焦 pane 的 scrollback 编辑。
    EditScrollback,
    /// 进入 space 导航模式。
    WorkspacePicker,
    /// 打开 Navigator。
    OpenNavigator,
    /// 跳到可见通知对应的 pane。
    OpenNotificationTarget,
    /// 打开 Settings。
    Settings,
}

impl Action {
    pub(super) fn is_indexed(self) -> bool {
        matches!(self, Self::SwitchTab(_) | Self::SwitchWorkspace(_) | Self::FocusAgent(_))
    }

    /// 配置里的动作名。
    pub fn name(self) -> &'static str {
        match self {
            Action::FocusPaneLeft => "focus_pane_left",
            Action::FocusPaneDown => "focus_pane_down",
            Action::FocusPaneUp => "focus_pane_up",
            Action::FocusPaneRight => "focus_pane_right",
            Action::PreviousWorkspace => "previous_workspace",
            Action::NextWorkspace => "next_workspace",
            Action::SwitchWorkspace(_) => "switch_workspace",
            Action::FocusAgent(_) => "focus_agent",
            Action::NewWorkspace => "new_workspace",
            Action::RenameWorkspace => "rename_workspace",
            Action::CloseWorkspace => "close_workspace",
            Action::NewTab => "new_tab",
            Action::RenameTab => "rename_tab",
            Action::PreviousTab => "previous_tab",
            Action::NextTab => "next_tab",
            Action::MoveTabPrevious => "move_tab_previous",
            Action::MoveTabNext => "move_tab_next",
            Action::SwitchTab(_) => "switch_tab",
            Action::CloseTab => "close_tab",
            Action::RenamePane => "rename_pane",
            Action::SwapPaneLeft => "swap_pane_left",
            Action::SwapPaneDown => "swap_pane_down",
            Action::SwapPaneUp => "swap_pane_up",
            Action::SwapPaneRight => "swap_pane_right",
            Action::CyclePaneNext => "cycle_pane_next",
            Action::CyclePanePrevious => "cycle_pane_previous",
            Action::SplitVertical => "split_vertical",
            Action::SplitHorizontal => "split_horizontal",
            Action::ClosePane => "close_pane",
            Action::Zoom => "zoom",
            Action::EnterResizeMode => "resize_mode",
            Action::ResizePaneLeft => "resize_pane_left",
            Action::ResizePaneDown => "resize_pane_down",
            Action::ResizePaneUp => "resize_pane_up",
            Action::ResizePaneRight => "resize_pane_right",
            Action::LastPane => "last_pane",
            Action::PreviousAgent => "previous_agent",
            Action::NextAgent => "next_agent",
            Action::ToggleSidebar => "toggle_sidebar",
            Action::NewWorktree => "new_worktree",
            Action::OpenWorktree => "open_worktree",
            Action::RemoveWorktree => "remove_worktree",
            Action::ReloadConfig => "reload_config",
            Action::Detach => "detach",
            Action::Help => "help",
            Action::CopyMode => "copy_mode",
            Action::EditScrollback => "edit_scrollback",
            Action::WorkspacePicker => "workspace_picker",
            Action::OpenNavigator => "goto",
            Action::OpenNotificationTarget => "open_notification_target",
            Action::Settings => "settings",
        }
    }
}

/// 一组修饰键与一个主键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combo {
    /// 主键。
    pub code: KeyCode,
    /// 修饰键。
    pub mods: KeyModifiers,
}

impl Combo {
    /// 从按键代码与修饰键构造；Shift 与 Tab 合并为 BackTab，Shift+字母统一为大写。
    pub fn from_key(code: KeyCode, mods: KeyModifiers) -> Combo {
        let (code, mods) = normalize(code, mods);
        Combo { code, mods }
    }

    /// 从 `ctrl+alt+c` 这样的字符串解析；键名与修饰键别名按上游 `parse_key_combo`。
    pub fn parse(value: &str) -> Result<Combo, String> {
        let value = value.trim();
        if value.is_empty() {
            return Err("空键位".to_string());
        }
        if value == "+" {
            return Ok(Combo::from_key(
                KeyCode::Char('+'),
                KeyModifiers::NONE,
            ));
        }
        if let Some(modifiers) = value.strip_suffix("++") {
            let mods = parse_modifiers(modifiers)?;
            return Ok(Combo::from_key(KeyCode::Char('+'), mods));
        }
        let mut mods = KeyModifiers::NONE;
        let mut code = None;
        for part in value.split('+') {
            let part = part.trim();
            if part.is_empty() {
                return Err(format!("空键位片段：{value}"));
            }
            if let Some(modifier) = parse_modifier(part) {
                mods |= modifier;
                continue;
            }
            let key = parse_key_name(part).ok_or_else(|| format!("无法识别的键：{part}"))?;
            if code.replace(key).is_some() {
                return Err(format!("键位有多个主键：{value}"));
            }
        }
        let code = code.ok_or_else(|| format!("缺少主键：{value}"))?;
        Ok(Combo::from_key(code, mods))
    }

    /// 用于诊断与提示的写法。
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.mods.contains(KeyModifiers::CONTROL) {
            parts.push("ctrl".to_string());
        }
        if self.mods.contains(KeyModifiers::ALT) {
            parts.push("alt".to_string());
        }
        if self.mods.contains(KeyModifiers::SHIFT) {
            parts.push("shift".to_string());
        }
        if self.mods.contains(KeyModifiers::SUPER) {
            parts.push("super".to_string());
        }
        if self.mods.contains(KeyModifiers::HYPER) {
            parts.push("hyper".to_string());
        }
        let key = match self.code {
            KeyCode::Char(ch) if self.mods.contains(KeyModifiers::SHIFT) && ch.is_ascii_uppercase() => ch.to_ascii_lowercase().to_string(),
            code => key_label(code),
        };
        parts.push(key);
        parts.join("+")
    }

    /// 这个按键是否匹配。
    pub fn matches(&self, key: KeyEvent) -> bool {
        self.matches_key(key.code, key.modifiers)
    }

    /// 按键代码与修饰键是否匹配。
    ///
    /// 先归一化后精确比较；不相等时接受带 `SHIFT` 的实际按键匹配不带 `SHIFT`
    /// 的同字符组合，但仅限上游 `is_shifted_punctuation` 的标点集合。
    /// 终端可能报出的大写标点本身或它的未按 `SHIFT` 键位，两种形式都接受。
    pub fn matches_key(&self, code: KeyCode, mods: KeyModifiers) -> bool {
        let actual = Combo::from_key(code, mods);
        if self.code == actual.code && self.mods == actual.mods {
            return true;
        }
        if !actual.mods.contains(KeyModifiers::SHIFT) || actual.mods - KeyModifiers::SHIFT != self.mods {
            return false;
        }
        match (actual.code, self.code) {
            (KeyCode::Char(actual_char), KeyCode::Char(expected_char)) => {
                is_shifted_punctuation(expected_char)
                    && (actual_char == expected_char
                        || unshifted_key(expected_char) == Some(actual_char))
            }
            _ => false,
        }
    }
}

/// 标点在未按 `SHIFT` 时的键位。
fn unshifted_key(ch: char) -> Option<char> {
    Some(match ch {
        '!' => '1',
        '@' => '2',
        '#' => '3',
        '$' => '4',
        '%' => '5',
        '^' => '6',
        '&' => '7',
        '*' => '8',
        '(' => '9',
        ')' => '0',
        '_' => '-',
        '+' => '=',
        '{' => '[',
        '}' => ']',
        '|' => '\\',
        ':' => ';',
        '"' => '\'',
        '<' => ',',
        '>' => '.',
        '?' => '/',
        '~' => '`',
        _ => return None,
    })
}

/// 上游 `is_shifted_punctuation` 的 20 个标点。
fn is_shifted_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '!' | '@'
            | '#'
            | '$'
            | '%'
            | '^'
            | '&'
            | '*'
            | '('
            | ')'
            | '_'
            | '+'
            | '{'
            | '}'
            | '|'
            | ':'
            | '"'
            | '<'
            | '>'
            | '?'
            | '~'
    )
}

/// 修饰键别名。
fn parse_modifier(token: &str) -> Option<KeyModifiers> {
    match token.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(KeyModifiers::CONTROL),
        "shift" => Some(KeyModifiers::SHIFT),
        "alt" | "option" | "meta" => Some(KeyModifiers::ALT),
        "cmd" | "command" | "super" => Some(KeyModifiers::SUPER),
        "hyper" => Some(KeyModifiers::HYPER),
        _ => None,
    }
}

/// 一串只有修饰键的写法。
fn parse_modifiers(value: &str) -> Result<KeyModifiers, String> {
    let mut mods = KeyModifiers::NONE;
    for part in value.split('+') {
        let part = part.trim();
        if part.is_empty() {
            return Err(format!("空键位片段：{value}"));
        }
        mods |= parse_modifier(part).ok_or_else(|| format!("无法识别的修饰键：{part}"))?;
    }
    Ok(mods)
}

/// 键名表，与上游 `parse_key_combo` 一致。
fn parse_key_name(token: &str) -> Option<KeyCode> {
    let lower = token.to_ascii_lowercase();
    let code = match lower.as_str() {
        "space" | " " => KeyCode::Char(' '),
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backspace" | "bs" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "minus" => KeyCode::Char('-'),
        "comma" => KeyCode::Char(','),
        "period" => KeyCode::Char('.'),
        "slash" => KeyCode::Char('/'),
        "backslash" => KeyCode::Char('\\'),
        "quote" => KeyCode::Char('\''),
        "double_quote" | "double-quote" => KeyCode::Char('"'),
        "semicolon" => KeyCode::Char(';'),
        "colon" => KeyCode::Char(':'),
        "percent" => KeyCode::Char('%'),
        "ampersand" => KeyCode::Char('&'),
        "backtick" => KeyCode::Char('`'),
        "plus" => KeyCode::Char('+'),
        name if name.len() > 1 && name.starts_with('f') => KeyCode::F(name[1..].parse().ok()?),
        _ => {
            let mut characters = token.chars();
            let single = characters.next()?;
            if characters.next().is_some() {
                return None;
            }
            KeyCode::Char(single)
        }
    };
    Some(code)
}

/// 主键的写法。
fn key_label(code: KeyCode) -> String {
    match code {
        KeyCode::Char(' ') => "space".to_string(),
        KeyCode::Char('+') => "plus".to_string(),
        KeyCode::Char(character) => character.to_string(),
        KeyCode::Enter => "enter".to_string(),
        KeyCode::Esc => "esc".to_string(),
        KeyCode::Tab => "tab".to_string(),
        KeyCode::BackTab => "shift+tab".to_string(),
        KeyCode::Backspace => "backspace".to_string(),
        KeyCode::Delete => "delete".to_string(),
        KeyCode::Insert => "insert".to_string(),
        KeyCode::Left => "left".to_string(),
        KeyCode::Right => "right".to_string(),
        KeyCode::Up => "up".to_string(),
        KeyCode::Down => "down".to_string(),
        KeyCode::Home => "home".to_string(),
        KeyCode::End => "end".to_string(),
        KeyCode::PageUp => "pageup".to_string(),
        KeyCode::PageDown => "pagedown".to_string(),
        KeyCode::F(number) => format!("f{number}"),
        other => format!("{other:?}").to_ascii_lowercase(),
    }
}

/// Shift+Tab 统一成 BackTab；Shift+ASCII 小写字母统一成大写。
fn normalize(code: KeyCode, mods: KeyModifiers) -> (KeyCode, KeyModifiers) {
    if code == KeyCode::Tab && mods.contains(KeyModifiers::SHIFT) {
        return (KeyCode::BackTab, mods - KeyModifiers::SHIFT);
    }
    if code == KeyCode::BackTab {
        return (KeyCode::BackTab, mods - KeyModifiers::SHIFT);
    }
    if mods.contains(KeyModifiers::SHIFT)
        && let KeyCode::Char(character) = code
        && character.is_ascii_lowercase()
    {
        return (KeyCode::Char(character.to_ascii_uppercase()), mods);
    }
    (code, mods)
}

/// 触发方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// 直接按下。
    Direct(Combo),
    /// 先按前缀键，再按这个组合。
    Prefix(Combo),
}

impl Trigger {
    fn matches(self, other: Self) -> bool {
        match (self, other) {
            (Self::Direct(bound), Self::Direct(combo)) | (Self::Prefix(bound), Self::Prefix(combo)) => {
                bound.matches_key(combo.code, combo.mods)
            }
            _ => false,
        }
    }

    fn matches_indexed(self, other: Self) -> bool {
        let (bound, combo) = match (self, other) {
            (Self::Direct(bound), Self::Direct(combo)) | (Self::Prefix(bound), Self::Prefix(combo)) => (bound, combo),
            _ => return false,
        };
        let (KeyCode::Char(digit @ '1'..='9'), KeyCode::Char(symbol)) = (bound.code, combo.code) else {
            return false;
        };
        combo.mods | KeyModifiers::SHIFT == bound.mods && unshifted_key(symbol) == Some(digit)
    }

    /// 用于比较与诊断的字符串。
    pub fn label(&self) -> String {
        match self {
            Trigger::Direct(combo) => combo.label(),
            Trigger::Prefix(combo) => format!("prefix+{}", combo.label()),
        }
    }
}

/// 默认绑定；空列表表示上游没有默认键。
const DEFAULTS: &[(&str, &[&str])] = &[
    ("new_workspace", &["prefix+shift+n"]),
    ("new_worktree", &["prefix+shift+g"]),
    ("open_worktree", &[]),
    ("remove_worktree", &[]),
    ("rename_workspace", &["prefix+shift+w"]),
    ("close_workspace", &["prefix+shift+d"]),
    ("switch_workspace", &[]),
    ("focus_agent", &[]),
    ("previous_agent", &[]),
    ("next_agent", &[]),
    ("workspace_picker", &["prefix+w"]),
    ("goto", &["prefix+g"]),
    ("previous_workspace", &[]),
    ("next_workspace", &[]),
    ("new_tab", &["prefix+c"]),
    ("rename_tab", &["prefix+shift+t"]),
    ("previous_tab", &["prefix+p"]),
    ("next_tab", &["prefix+n"]),
    ("move_tab_previous", &[]),
    ("move_tab_next", &[]),
    ("switch_tab", &["prefix+1..9"]),
    ("close_tab", &["prefix+shift+x"]),
    ("rename_pane", &["prefix+shift+p"]),
    ("copy_mode", &["prefix+["]),
    ("edit_scrollback", &["prefix+e"]),
    ("open_notification_target", &["prefix+o"]),
    ("focus_pane_left", &["prefix+h"]),
    ("focus_pane_down", &["prefix+j"]),
    ("focus_pane_up", &["prefix+k"]),
    ("focus_pane_right", &["prefix+l"]),
    ("swap_pane_left", &["prefix+shift+h"]),
    ("swap_pane_down", &["prefix+shift+j"]),
    ("swap_pane_up", &["prefix+shift+k"]),
    ("swap_pane_right", &["prefix+shift+l"]),
    ("cycle_pane_next", &["prefix+tab"]),
    ("cycle_pane_previous", &["prefix+shift+tab"]),
    ("last_pane", &[]),
    ("split_vertical", &["prefix+v"]),
    ("split_horizontal", &["prefix+minus"]),
    ("close_pane", &["prefix+x"]),
    ("zoom", &["prefix+z"]),
    ("resize_mode", &["prefix+r"]),
    ("resize_pane_left", &[]),
    ("resize_pane_down", &[]),
    ("resize_pane_up", &[]),
    ("resize_pane_right", &[]),
    ("toggle_sidebar", &["prefix+b"]),
    ("reload_config", &["prefix+shift+r"]),
    ("detach", &["prefix+q"]),
    ("help", &["prefix+?"]),
    ("settings", &["prefix+s"]),
];

/// `keys.navigate_*` 的默认键：动作名与缺省键。
const NAVIGATE_DEFAULTS: &[(&str, &str)] = &[
    ("navigate_workspace_up", "up"),
    ("navigate_workspace_down", "down"),
    ("navigate_pane_left", "h"),
    ("navigate_pane_down", "j"),
    ("navigate_pane_up", "k"),
    ("navigate_pane_right", "l"),
];

/// 默认前缀键。
const DEFAULT_PREFIX: &str = "ctrl+b";

/// 范围写法。
const RANGE: &str = "1..9";

/// 一个键位表。
pub struct KeyMap {
    prefixes: Vec<Combo>,
    bindings: BTreeMap<Action, Vec<Trigger>>,
    navigate: BTreeMap<&'static str, Vec<Combo>>,
    remote_image_paste: Option<Combo>,
    commands: Vec<CommandBinding>,
    diagnostics: Vec<String>,
}

/// 一条已绑定好的自定义命令：命令定义加它占用的触发。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandBinding {
    /// 命令定义。
    pub entry: crate::config::CommandEntry,
    /// 这条命令占用的触发。
    pub triggers: Vec<Trigger>,
}

impl CommandBinding {
    /// 第一个绑定的写法；用于帮助与诊断。
    pub fn label(&self) -> Option<String> {
        self.triggers.first().map(Trigger::label)
    }
}

impl KeyMap {
    /// 默认键位表。
    pub fn defaults() -> Self {
        Self::with_overrides(&[])
    }

    /// 默认表叠加覆盖；`prefix` 键改前缀键，其余键是动作名。
    /// 冲突的组合键会被移除并记入诊断。
    pub fn with_overrides(overrides: &[(String, Vec<String>)]) -> Self {
        Self::with_commands(overrides, &[])
    }

    /// 默认表叠加覆盖，并挂上 `[[keys.command]]` 的命令表。
    pub fn with_commands(
        overrides: &[(String, Vec<String>)],
        command_entries: &[crate::config::CommandEntry],
    ) -> Self {
        let mut diagnostics = Vec::new();
        let navigate = parse_navigate(overrides, &mut diagnostics);
        let remote_image_paste = match overrides.iter().find(|(key, _)| key == "remote_image_paste") {
            None => Some(Combo::from_key(KeyCode::Char('v'), KeyModifiers::CONTROL)),
            Some((_, values)) => match values.as_slice() {
                [raw] if raw.trim().is_empty() => None,
                [raw] => match Combo::parse(raw) {
                    Ok(combo) => Some(combo),
                    Err(reason) => {
                        diagnostics.push(format!("keys.remote_image_paste：{reason}"));
                        None
                    }
                },
                _ => {
                    diagnostics.push("keys.remote_image_paste 必须是单个键位".into());
                    None
                }
            },
        };
        let prefixes = match overrides.iter().find(|(key, _)| key == "prefix") {
            Some((_, values)) => parse_prefixes(values, &mut diagnostics),
            None => parse_prefixes(
                &[DEFAULT_PREFIX.to_string()],
                &mut diagnostics,
            ),
        };

        let mut entries: Vec<(String, Vec<String>)> = DEFAULTS
            .iter()
            .map(|(action, values)| {
                (
                    action.to_string(),
                    values.iter().map(|value| value.to_string()).collect(),
                )
            })
            .collect();
        for (name, values) in overrides {
            if matches!(name.as_str(), "prefix" | "remote_image_paste")
                || NAVIGATE_DEFAULTS.iter().any(|(key, _)| *key == name)
            {
                continue;
            }
            if parse_action(name).is_some() || is_indexed(name) {
                match entries.iter_mut().find(|(action, _)| action == name) {
                    Some(entry) => entry.1 = values.clone(),
                    None => entries.push((name.clone(), values.clone())),
                }
            } else if name == "clear_pane" {
                diagnostics.push("keys.clear_pane 不可用：core 缺少清除终端屏幕与 scrollback 的操作".to_owned());
            } else {
                diagnostics.push(format!("未知动作 {name}"));
            }
        }

        let mut commands = parse_commands(command_entries, &mut diagnostics);

        let mut bindings: BTreeMap<Action, Vec<Trigger>> = BTreeMap::new();
        for (name, values) in &entries {
            for value in values {
                match parse_binding(name, value) {
                    Ok(parsed) => {
                        for (action, trigger) in parsed {
                            let triggers = bindings.entry(action).or_default();
                            if !triggers.contains(&trigger) {
                                triggers.push(trigger);
                            }
                        }
                    }
                    Err(error) => diagnostics.push(format!("{name}：{error}")),
                }
            }
        }

        let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (action, triggers) in &bindings {
            for trigger in triggers {
                seen.entry(trigger.label())
                    .or_default()
                    .push(action.name().to_string());
            }
        }
        for binding in &commands {
            for trigger in &binding.triggers {
                seen.entry(trigger.label())
                    .or_default()
                    .push(format!("command {}", binding.entry.command));
            }
        }
        let mut conflicts = Vec::new();
        for (label, owners) in &seen {
            if owners.len() > 1 {
                diagnostics.push(format!("键 {label} 冲突：{}", owners.join("、")));
                conflicts.push(label.clone());
            }
        }
        for triggers in bindings.values_mut() {
            triggers.retain(|trigger| !conflicts.contains(&trigger.label()));
        }
        bindings.retain(|_, triggers| !triggers.is_empty());
        commands.retain_mut(|binding| {
            binding
                .triggers
                .retain(|trigger| !conflicts.contains(&trigger.label()));
            !binding.triggers.is_empty()
        });

        KeyMap {
            prefixes,
            bindings,
            navigate,
            remote_image_paste,
            commands,
            diagnostics,
        }
    }

    /// 已绑定的自定义命令。
    pub fn commands(&self) -> &[CommandBinding] {
        &self.commands
    }

    /// 这个触发对应的自定义命令。
    pub fn command(&self, trigger: Trigger) -> Option<&CommandBinding> {
        self.command_index(trigger).map(|index| &self.commands[index])
    }

    /// 这个触发对应的自定义命令在 [`KeyMap::commands`] 里的下标。
    pub fn command_index(&self, trigger: Trigger) -> Option<usize> {
        self.commands
            .iter()
            .position(|binding| binding.triggers.iter().any(|bound| bound.matches(trigger)))
    }

    /// 全部前缀键，任一都进入前缀模式。
    pub fn prefixes(&self) -> &[Combo] {
        &self.prefixes
    }

    /// 第一个前缀键；没有合法前缀键时为空。
    pub fn prefix(&self) -> Option<Combo> {
        self.prefixes.first().copied()
    }

    pub fn remote_image_paste(&self) -> Option<Combo> {
        self.remote_image_paste
    }

    /// 冲突与其他诊断。
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }

    /// 全部有效绑定。
    pub fn bindings(&self) -> &BTreeMap<Action, Vec<Trigger>> {
        &self.bindings
    }

    /// 导航模式下某个方向动作绑定的组合键；没有绑定时为空。
    pub fn navigate(&self, action: Action) -> &[Combo] {
        let name = match action {
            Action::PreviousWorkspace => "navigate_workspace_up",
            Action::NextWorkspace => "navigate_workspace_down",
            Action::FocusPaneLeft => "navigate_pane_left",
            Action::FocusPaneDown => "navigate_pane_down",
            Action::FocusPaneUp => "navigate_pane_up",
            Action::FocusPaneRight => "navigate_pane_right",
            _ => return &[],
        };
        self.navigate.get(name).map(Vec::as_slice).unwrap_or(&[])
    }

    /// 导航模式下某个方向动作的第一个绑定写法。
    pub fn navigate_label(&self, action: Action) -> Option<String> {
        self.navigate(action).first().map(Combo::label)
    }

    pub(super) fn matches_navigate(&self, action: Action, key: KeyEvent) -> bool {
        self.navigate(action).iter().any(|combo| combo.matches(key))
    }

    /// 某动作的第一个绑定写法，用于模式条提示。
    pub fn label_of(&self, action: Action) -> Option<String> {
        self.bindings
            .get(&action)?
            .first()
            .map(|trigger| trigger.label())
    }

    /// 前缀触发的第二键标签（不带 `prefix+`）；没有前缀绑定时为空。
    pub fn prefix_rhs_label(&self, action: Action) -> Option<String> {
        self.bindings.get(&action)?.iter().find_map(|trigger| match trigger {
            Trigger::Prefix(combo) => Some(combo.label()),
            Trigger::Direct(_) => None,
        })
    }

    /// 某触发方式对应的动作。
    pub fn action(&self, trigger: Trigger) -> Option<Action> {
        self.action_matching(trigger, |_| true)
    }

    pub(super) fn action_matching(
        &self,
        trigger: Trigger,
        accepts: impl Fn(Action) -> bool,
    ) -> Option<Action> {
        self.bindings.iter().find_map(|(&action, triggers)| {
            (accepts(action)
                && triggers.iter().any(|bound| {
                    bound.matches(trigger) || (action.is_indexed() && bound.matches_indexed(trigger))
                }))
                .then_some(action)
        })
    }

    /// 这个按键是否触发给定动作：前缀触发与直连触发各查一次。
    pub fn matches_action(&self, action: Action, key: KeyEvent) -> bool {
        self.bindings.get(&action).is_some_and(|triggers| {
            triggers.iter().any(|trigger| match trigger {
                Trigger::Direct(bound) | Trigger::Prefix(bound) => {
                    bound.matches_key(key.code, key.modifiers)
                }
            })
        })
    }

    /// 这个按键是否是前缀键。
    pub fn is_prefix(&self, key: KeyEvent) -> bool {
        self.prefixes
            .iter()
            .any(|prefix| prefix.matches_key(key.code, key.modifiers))
    }
}

/// 解析 `keys.navigate_*`：只接受直连写法，不接受 `prefix+` 与 `1..9`。
fn parse_navigate(
    overrides: &[(String, Vec<String>)],
    diagnostics: &mut Vec<String>,
) -> BTreeMap<&'static str, Vec<Combo>> {
    let mut out = BTreeMap::new();
    for (name, default) in NAVIGATE_DEFAULTS {
        let values: Vec<String> = match overrides.iter().find(|(key, _)| key == name) {
            Some((_, values)) => values.clone(),
            None => vec![default.to_string()],
        };
        let mut combos = Vec::new();
        for value in &values {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            if value.starts_with("prefix+") {
                diagnostics.push(format!("keys.{name}：导航键不支持 prefix 写法：{value}"));
                continue;
            }
            if value.contains(RANGE) {
                diagnostics.push(format!("keys.{name}：导航键不支持 1..9 范围：{value}"));
                continue;
            }
            match Combo::parse(value) {
                Ok(combo) => combos.push(combo),
                Err(error) => diagnostics.push(format!("keys.{name}：{error}")),
            }
        }
        if combos.is_empty() {
            if let Ok(combo) = Combo::parse(default) {
                combos.push(combo);
            }
        }
        out.insert(*name, combos);
    }
    out
}

/// 动作名到动作；按编号切换的动作不走这里。
pub fn parse_action(name: &str) -> Option<Action> {
    let action = match name {
        "focus_pane_left" => Action::FocusPaneLeft,
        "focus_pane_down" => Action::FocusPaneDown,
        "focus_pane_up" => Action::FocusPaneUp,
        "focus_pane_right" => Action::FocusPaneRight,
        "previous_workspace" => Action::PreviousWorkspace,
        "next_workspace" => Action::NextWorkspace,
        "new_workspace" => Action::NewWorkspace,
        "rename_workspace" => Action::RenameWorkspace,
        "close_workspace" => Action::CloseWorkspace,
        "new_tab" => Action::NewTab,
        "rename_tab" => Action::RenameTab,
        "previous_tab" => Action::PreviousTab,
        "next_tab" => Action::NextTab,
        "move_tab_previous" => Action::MoveTabPrevious,
        "move_tab_next" => Action::MoveTabNext,
        "close_tab" => Action::CloseTab,
        "rename_pane" => Action::RenamePane,
        "swap_pane_left" => Action::SwapPaneLeft,
        "swap_pane_down" => Action::SwapPaneDown,
        "swap_pane_up" => Action::SwapPaneUp,
        "swap_pane_right" => Action::SwapPaneRight,
        "cycle_pane_next" => Action::CyclePaneNext,
        "cycle_pane_previous" => Action::CyclePanePrevious,
        "split_vertical" => Action::SplitVertical,
        "split_horizontal" => Action::SplitHorizontal,
        "close_pane" => Action::ClosePane,
        "zoom" => Action::Zoom,
        "resize_mode" => Action::EnterResizeMode,
        "resize_pane_left" => Action::ResizePaneLeft,
        "resize_pane_down" => Action::ResizePaneDown,
        "resize_pane_up" => Action::ResizePaneUp,
        "resize_pane_right" => Action::ResizePaneRight,
        "last_pane" => Action::LastPane,
        "previous_agent" => Action::PreviousAgent,
        "next_agent" => Action::NextAgent,
        "toggle_sidebar" => Action::ToggleSidebar,
        "new_worktree" => Action::NewWorktree,
        "open_worktree" => Action::OpenWorktree,
        "remove_worktree" => Action::RemoveWorktree,
        "reload_config" => Action::ReloadConfig,
        "detach" => Action::Detach,
        "help" => Action::Help,
        "copy_mode" => Action::CopyMode,
        "edit_scrollback" => Action::EditScrollback,
        "workspace_picker" => Action::WorkspacePicker,
        "goto" => Action::OpenNavigator,
        "open_notification_target" => Action::OpenNotificationTarget,
        "settings" => Action::Settings,
        _ => return None,
    };
    Some(action)
}

/// 按编号切换的动作名。
fn is_indexed(name: &str) -> bool {
    matches!(name, "switch_tab" | "switch_workspace" | "focus_agent")
}

/// 一个动作名加一个键位字符串展开成若干绑定。
fn parse_binding(name: &str, value: &str) -> Result<Vec<(Action, Trigger)>, String> {
    let value = value.trim();
    if value == "unset" {
        return Ok(Vec::new());
    }
    if value.is_empty() {
        return Err("空键位".to_string());
    }
    if value.contains(RANGE) {
        let build: fn(usize) -> Action = match name {
            "switch_tab" => Action::SwitchTab,
            "switch_workspace" => Action::SwitchWorkspace,
            "focus_agent" => Action::FocusAgent,
            _ => return Err(format!("{name} 不支持 1..9 范围")),
        };
        let mut out = Vec::new();
        for (index, trigger) in expand_range(value)? {
            out.push((build(index), trigger));
        }
        return Ok(out);
    }
    let trigger = parse_trigger(value)?;
    let action = parse_action(name).ok_or_else(|| "无法识别的动作".to_string())?;
    Ok(vec![(action, trigger)])
}

/// 展开 `prefix+1..9` 与 `prefix+shift+1..9`。
fn expand_range(value: &str) -> Result<Vec<(usize, Trigger)>, String> {
    let mut prefix = false;
    let mut mods = KeyModifiers::NONE;
    let mut saw_range = false;
    for part in value.split('+') {
        let part = part.trim();
        if part == RANGE {
            if saw_range {
                return Err(format!("1..9 出现多次：{value}"));
            }
            saw_range = true;
            continue;
        }
        if part == "prefix" && !prefix {
            prefix = true;
            continue;
        }
        if let Some(modifier) = parse_modifier(part) {
            mods |= modifier;
            continue;
        }
        return Err(format!("范围写法里多出片段：{part}"));
    }
    if !saw_range {
        return Err(format!("缺少 1..9：{value}"));
    }
    let mut out = Vec::new();
    for digit in 1..=9 {
        let combo = Combo::from_key(KeyCode::Char(char::from(b'0' + digit)), mods);
        let trigger = if prefix {
            Trigger::Prefix(combo)
        } else {
            Trigger::Direct(combo)
        };
        out.push((digit as usize, trigger));
    }
    Ok(out)
}

/// 一个键位字符串的触发方式。
fn parse_trigger(value: &str) -> Result<Trigger, String> {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix("prefix+") {
        return Ok(Trigger::Prefix(Combo::parse(rest)?));
    }
    Ok(Trigger::Direct(Combo::parse(value)?))
}

/// 前缀键列表。
fn parse_prefixes(values: &[String], diagnostics: &mut Vec<String>) -> Vec<Combo> {
    let mut prefixes = Vec::new();
    for value in values {
        match Combo::parse(value) {
            Ok(combo) => prefixes.push(combo),
            Err(error) => diagnostics.push(format!("prefix：{error}")),
        }
    }
    if prefixes.is_empty() {
        match Combo::parse(DEFAULT_PREFIX) {
            Ok(combo) => prefixes.push(combo),
            Err(error) => diagnostics.push(format!("prefix：{error}")),
        }
    }
    prefixes
}

/// 解析 `[[keys.command]]`：键位走与动作相同的三种写法，冲突由调用方统一裁决。
fn parse_commands(
    entries: &[crate::config::CommandEntry],
    diagnostics: &mut Vec<String>,
) -> Vec<CommandBinding> {
    let mut out = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let field = format!("keys.command[{index}]");
        if entry.command.trim().is_empty() {
            diagnostics.push(format!("{field}：命令为空"));
            continue;
        }
        if entry.kind != crate::config::CommandKind::Popup
            && (entry.width.is_some() || entry.height.is_some())
        {
            diagnostics.push(format!(
                "{field}：width/height 只用于 popup，按忽略处理"
            ));
        }
        let mut triggers = Vec::new();
        for raw in entry.key.split(',') {
            let raw = raw.trim();
            if raw.is_empty() {
                continue;
            }
            if raw.contains(RANGE) {
                diagnostics.push(format!("{field}.key：命令键不支持 1..9 范围：{raw}"));
                continue;
            }
            match parse_trigger(raw) {
                Ok(trigger) => {
                    if !triggers.contains(&trigger) {
                        triggers.push(trigger);
                    }
                }
                Err(error) => diagnostics.push(format!("{field}.key：{error}")),
            }
        }
        if triggers.is_empty() {
            diagnostics.push(format!("{field}.key：没有可用的键位"));
            continue;
        }
        out.push(CommandBinding {
            entry: entry.clone(),
            triggers,
        });
    }
    out
}
