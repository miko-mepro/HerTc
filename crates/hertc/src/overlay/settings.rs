//! Settings 的分节、选中项与按键意图。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::{Config, ConfigEdit, StatusIndicatorStyle, ToastDelivery};
use crate::input::keys::Combo;
use crate::host::HostAppearance;
use crate::render::theme::{THEME_NAMES, effective_theme_name};

const INDICATORS: [(&str, ConfigEdit<'static>); 2] = [
    (
        "color dots  ● ● ● ○ ·",
        ConfigEdit::StatusIndicators(StatusIndicatorStyle::Dots),
    ),
    (
        "distinct symbols  × ◐ ✓ ○ ·",
        ConfigEdit::StatusIndicators(StatusIndicatorStyle::Symbols),
    ),
];
const SOUND: [(&str, ConfigEdit<'static>); 2] = [
    ("on", ConfigEdit::Sound(true)),
    ("off", ConfigEdit::Sound(false)),
];
const TOAST: [(&str, ConfigEdit<'static>); 4] = [
    ("off", ConfigEdit::ToastDelivery(ToastDelivery::Off)),
    (
        "inside herdr",
        ConfigEdit::ToastDelivery(ToastDelivery::Herdr),
    ),
    (
        "via terminal",
        ConfigEdit::ToastDelivery(ToastDelivery::Terminal),
    ),
    ("via system", ConfigEdit::ToastDelivery(ToastDelivery::System)),
];

const INDICATOR_LABELS: [&str; INDICATORS.len()] = labels(&INDICATORS);
const SOUND_LABELS: [&str; SOUND.len()] = labels(&SOUND);
const TOAST_LABELS: [&str; TOAST.len()] = labels(&TOAST);

const fn labels<const N: usize>(
    choices: &[(&'static str, ConfigEdit<'static>); N],
) -> [&'static str; N] {
    let mut labels = [""; N];
    let mut index = 0;
    while index < N {
        labels[index] = choices[index].0;
        index += 1;
    }
    labels
}

fn choice_index(choices: &[(&str, ConfigEdit<'static>)], current: ConfigEdit<'static>) -> usize {
    choices
        .iter()
        .position(|&(_, edit)| edit == current)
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
    Indicators,
    Sound,
    Toast,
    Integrations,
}

impl SettingsSection {
    /// 绘制与切节使用的顺序。
    pub const ALL: [Self; 5] = [
        Self::Theme,
        Self::Indicators,
        Self::Sound,
        Self::Toast,
        Self::Integrations,
    ];

    /// 分节的显示名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Indicators => "indicators",
            Self::Sound => "sound",
            Self::Toast => "toasts",
            Self::Integrations => "integrations",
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
    pub fn items(&self) -> &'static [&'static str] {
        match self.section {
            SettingsSection::Theme => THEME_NAMES,
            SettingsSection::Indicators => &INDICATOR_LABELS,
            SettingsSection::Sound => &SOUND_LABELS,
            SettingsSection::Toast => &TOAST_LABELS,
            SettingsSection::Integrations => &[],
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
            SettingsSection::Indicators => INDICATORS[index].1,
            SettingsSection::Sound => SOUND[index].1,
            SettingsSection::Toast => TOAST[index].1,
            SettingsSection::Integrations => unreachable!("Integrations 单独处理按键"),
        }
    }
}
