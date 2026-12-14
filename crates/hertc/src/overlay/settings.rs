//! Settings 的分节、选中项与按键意图。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::{Config, ConfigEdit, StatusIndicatorStyle, ToastDelivery};
use crate::host::HostAppearance;
use crate::i18n::{self, Language};
use crate::input::keys::Combo;
use crate::render::theme::{THEME_NAMES, effective_theme_name};

/// 一节里的选项：英文文案、中文文案与保存值。
type Choice = (&'static str, &'static str, ConfigEdit<'static>);

const INDICATORS: [Choice; 2] = [
    (
        "color dots  ● ● ● ○ ·",
        "彩色圆点  ● ● ● ○ ·",
        ConfigEdit::StatusIndicators(StatusIndicatorStyle::Dots),
    ),
    (
        "distinct symbols  × ◐ ✓ ○ ·",
        "区分符号  × ◐ ✓ ○ ·",
        ConfigEdit::StatusIndicators(StatusIndicatorStyle::Symbols),
    ),
];
const SOUND: [Choice; 2] = [
    ("on", "开", ConfigEdit::Sound(true)),
    ("off", "关", ConfigEdit::Sound(false)),
];
const TOAST: [Choice; 4] = [
    ("off", "关闭", ConfigEdit::ToastDelivery(ToastDelivery::Off)),
    (
        "inside herdr",
        "在 herdr 内",
        ConfigEdit::ToastDelivery(ToastDelivery::Herdr),
    ),
    (
        "via terminal",
        "经终端",
        ConfigEdit::ToastDelivery(ToastDelivery::Terminal),
    ),
    (
        "via system",
        "经系统",
        ConfigEdit::ToastDelivery(ToastDelivery::System),
    ),
];

/// 一节选项的当前语言文案。
fn labels(choices: &[Choice]) -> Vec<&'static str> {
    choices
        .iter()
        .map(|&(en, zh, _)| i18n::text(en, zh))
        .collect()
}

fn choice_index(choices: &[Choice], current: ConfigEdit<'static>) -> usize {
    choices
        .iter()
        .position(|&(_, _, edit)| edit == current)
        .expect("Settings 选项覆盖所有配置值")
}

fn theme_index(config: &Config, appearance: Option<HostAppearance>) -> usize {
    let name = effective_theme_name(&config.theme, appearance);
    THEME_NAMES.iter().position(|&item| item == name).unwrap_or(0)
}

/// Settings 的分节。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Theme,
    Language,
    Indicators,
    Sound,
    Toast,
    Integrations,
}

impl SettingsSection {
    /// 绘制与切节使用的顺序。
    pub const ALL: [Self; 6] = [
        Self::Theme,
        Self::Language,
        Self::Indicators,
        Self::Sound,
        Self::Toast,
        Self::Integrations,
    ];

    /// 分节的显示名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Theme => i18n::text("theme", "主题"),
            Self::Language => i18n::text("language", "语言"),
            Self::Indicators => i18n::text("indicators", "指示器"),
            Self::Sound => i18n::text("sound", "声音"),
            Self::Toast => i18n::text("toasts", "通知"),
            Self::Integrations => i18n::text("integrations", "集成"),
        }
    }

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|&section| section == self)
            .expect("SettingsSection::ALL 覆盖所有分节")
    }
}

/// Settings 交给浮层编排层的按键意图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    Consumed,
    Close,
    SectionChanged,
    Save(ConfigEdit<'static>),
    Integration,
}

/// Settings 当前分节、已保存值与 Theme 预览状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    section: SettingsSection,
    selected: usize,
    applied: [usize; SettingsSection::ALL.len()],
    theme_preview: Option<usize>,
}

impl Settings {
    /// 打开 Theme，并按当前配置选中各节初始项。
    pub fn new(config: &Config) -> Self {
        let applied = SettingsSection::ALL.map(|section| match section {
            SettingsSection::Theme => theme_index(config, None),
            SettingsSection::Language => Language::ALL
                .iter()
                .position(|&item| item == config.ui.language)
                .unwrap_or(0),
            SettingsSection::Indicators => choice_index(
                &INDICATORS,
                ConfigEdit::StatusIndicators(config.ui.status_indicators),
            ),
            SettingsSection::Sound => choice_index(&SOUND, ConfigEdit::Sound(config.ui.sound.enabled)),
            SettingsSection::Toast => {
                choice_index(&TOAST, ConfigEdit::ToastDelivery(config.ui.toast.delivery))
            }
            SettingsSection::Integrations => 0,
        });
        Self {
            section: SettingsSection::Theme,
            selected: applied[SettingsSection::Theme.index()],
            applied,
            theme_preview: None,
        }
    }

    pub(crate) fn refresh_theme(&mut self, config: &Config, appearance: Option<HostAppearance>) {
        let index = theme_index(config, appearance);
        self.applied[SettingsSection::Theme.index()] = index;
        if self.section == SettingsSection::Theme && self.theme_preview.is_none() {
            self.selected = index;
        }
    }

    pub fn section(&self) -> SettingsSection {
        self.section
    }

    /// 分节打开时选中已保存值，Theme 优先保留正在预览的值。
    pub fn select_section(&mut self, section: SettingsSection) -> bool {
        let previous = self.section;
        self.section = section;
        self.selected = self.applied[section.index()];
        if section == SettingsSection::Theme
            && let Some(index) = self.theme_preview
        {
            self.selected = index;
        }
        previous != section
    }

    /// 当前节的配置选项，Integrations 的行由其状态提供。
    pub fn items(&self) -> Vec<&'static str> {
        match self.section {
            SettingsSection::Theme => THEME_NAMES.to_vec(),
            SettingsSection::Language => Language::ALL.iter().map(|item| item.label()).collect(),
            SettingsSection::Indicators => labels(&INDICATORS),
            SettingsSection::Sound => labels(&SOUND),
            SettingsSection::Toast => labels(&TOAST),
            SettingsSection::Integrations => Vec::new(),
        }
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn current_index(&self) -> usize {
        self.applied[self.section.index()]
    }

    pub(crate) fn mark_saved(&mut self) {
        self.applied[self.section.index()] = self.selected;
    }

    /// 选中有效配置项，Theme 同时预览该值。
    fn select(&mut self, index: usize) {
        if index >= self.items().len() {
            return;
        }
        self.selected = index;
        if self.section == SettingsSection::Theme {
            self.theme_preview = Some(index);
        }
    }

    pub(crate) fn click(&mut self, index: usize) -> KeyAction {
        if index >= self.items().len() {
            return KeyAction::Consumed;
        }
        self.select(index);
        if self.section == SettingsSection::Theme {
            KeyAction::Consumed
        } else {
            KeyAction::Save(self.edit())
        }
    }

    /// 以维持选中项可见所需的最小偏移作为首行。
    pub fn scroll_top(&self, visible_rows: usize) -> usize {
        self.selected_index()
            .saturating_sub(visible_rows.saturating_sub(1))
    }

    /// Theme 选中项首次移动后，预览随 Settings 保留。
    pub fn preview_theme(&self) -> Option<&'static str> {
        self.theme_preview.map(|index| THEME_NAMES[index])
    }

    pub fn key(&mut self, key: KeyEvent) -> KeyAction {
        let combo = Combo::from_key(key.code, key.modifiers);
        match combo.code {
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') if combo.mods.is_empty() => {
                self.move_section(1)
            }
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h')
                if combo.mods.difference(KeyModifiers::SHIFT).is_empty() =>
            {
                self.move_section(SettingsSection::ALL.len() - 1)
            }
            KeyCode::Esc if self.section != SettingsSection::Integrations => KeyAction::Close,
            _ if !combo.mods.is_empty() => KeyAction::Consumed,
            _ if self.section == SettingsSection::Integrations => KeyAction::Integration,
            KeyCode::Up | KeyCode::Char('k') => {
                self.select(self.selected_index().saturating_sub(1));
                KeyAction::Consumed
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.select((self.selected_index() + 1).min(self.items().len() - 1));
                KeyAction::Consumed
            }
            KeyCode::Enter | KeyCode::Char(' ') => KeyAction::Save(self.edit()),
            _ => KeyAction::Consumed,
        }
    }

    fn move_section(&mut self, offset: usize) -> KeyAction {
        let sections = SettingsSection::ALL;
        self.select_section(sections[(self.section.index() + offset) % sections.len()]);
        KeyAction::SectionChanged
    }

    fn edit(&self) -> ConfigEdit<'static> {
        let index = self.selected_index();
        match self.section {
            SettingsSection::Theme => ConfigEdit::Theme(THEME_NAMES[index]),
            SettingsSection::Language => ConfigEdit::Language(Language::ALL[index]),
            SettingsSection::Indicators => INDICATORS[index].2,
            SettingsSection::Sound => SOUND[index].2,
            SettingsSection::Toast => TOAST[index].2,
            SettingsSection::Integrations => unreachable!("Integrations 单独处理按键"),
        }
    }
}
