// 改编自 hc-tui 的 app/input.rs（Apache-2.0）。
//! 将宿主键位投影到 TUI 的键位表，并保留终端编码所用的文本。

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use hc_vt::{Action, Key, KeyInput, Mods, VtKeyEvent};

#[derive(Debug, Clone)]
pub struct TerminalKey {
    pub input: KeyInput,
    pub(super) text_commit: Option<String>,
    pub(super) shifted_codepoint: Option<char>,
    pub(super) event_type_present: bool,
    pub(super) layout_key: Option<char>,
    pub(super) plain_text: bool,
}

impl TerminalKey {
    pub(super) fn new(input: KeyInput) -> Self {
        Self {
            input,
            text_commit: None,
            shifted_codepoint: None,
            event_type_present: false,
            layout_key: None,
            plain_text: false,
        }
    }

    /// Kitty 键位序列明确携带了按下、重复或释放的类型。
    pub fn has_event_type(&self) -> bool {
        self.event_type_present
    }

    /// Ctrl 单独按住时，非拉丁键位的编码可采用 base-layout，配对仍以宿主布局为准。
    pub fn identity(&self) -> Key {
        self.layout_key.map_or(self.input.key, Key::Char)
    }

    pub fn is_plain_text(&self) -> bool {
        self.plain_text
    }

    pub fn tracks_release(&self, host_reports_releases: bool) -> bool {
        host_reports_releases || self.has_event_type() || !self.plain_text && self.text_commit.is_none()
    }

    pub fn shifted_codepoint(&self) -> Option<char> {
        self.shifted_codepoint
    }

    pub fn release(&self, mods: Mods) -> Self {
        let mut key = self.clone();
        key.input.mods = mods;
        key.input.action = Action::Release;
        key.text_commit = None;
        key
    }

    pub fn key_event(&self) -> KeyEvent {
        let code = match self.input.key {
            Key::Char(ch) => KeyCode::Char(self.shifted_codepoint.unwrap_or(ch)),
            Key::Space => KeyCode::Char(' '),
            Key::Enter => KeyCode::Enter,
            Key::Tab if self.input.mods.contains(Mods::SHIFT) => KeyCode::BackTab,
            Key::Tab => KeyCode::Tab,
            Key::BackTab => KeyCode::BackTab,
            Key::Backspace => KeyCode::Backspace,
            Key::Escape => KeyCode::Esc,
            Key::Delete => KeyCode::Delete,
            Key::Insert => KeyCode::Insert,
            Key::Home => KeyCode::Home,
            Key::End => KeyCode::End,
            Key::PageUp => KeyCode::PageUp,
            Key::PageDown => KeyCode::PageDown,
            Key::ArrowUp => KeyCode::Up,
            Key::ArrowDown => KeyCode::Down,
            Key::ArrowLeft => KeyCode::Left,
            Key::ArrowRight => KeyCode::Right,
            Key::F(n) => KeyCode::F(n),
            Key::Functional(_) => KeyCode::Null,
        };
        let kind = match self.input.action {
            Action::Press => KeyEventKind::Press,
            Action::Repeat => KeyEventKind::Repeat,
            Action::Release => KeyEventKind::Release,
        };
        KeyEvent::new_with_kind(code, key_modifiers(self.input.mods), kind)
    }

    /// 文本编辑区的宿主剪贴板快捷键。
    pub fn modal_paste_shortcut(&self) -> bool {
        let key = self.key_event();
        let modifiers = key.modifiers.difference(KeyModifiers::SHIFT);
        key.kind == KeyEventKind::Press
            && self.text_commit.as_deref().is_none_or(str::is_empty)
            && matches!(key.code, KeyCode::Char('v' | 'V'))
            && (modifiers == KeyModifiers::CONTROL
                || cfg!(target_os = "macos") && modifiers == KeyModifiers::SUPER)
    }

    pub fn vt_event(&self) -> Option<VtKeyEvent> {
        let Key::Char(ch) = self.input.key else {
            return None;
        };
        let base = if self.plain_text { ch.to_ascii_lowercase() } else { ch };
        let text = self
            .text_commit
            .clone()
            .or_else(|| self.shifted_codepoint.map(|ch| ch.to_string()))
            .or_else(|| self.plain_text.then(|| ch.to_string()))?;
        let consumed_mods = if self.input.mods.contains(Mods::SHIFT) && text != " " {
            Mods::SHIFT
        } else {
            Mods::NONE
        };
        Some(VtKeyEvent {
            key: Key::Char(base),
            mods: self.input.mods,
            action: self.input.action,
            unshifted_codepoint: Some(u32::from(base)),
            utf8: Some(text),
            consumed_mods,
            ..VtKeyEvent::default()
        })
    }
}

pub(super) fn key_modifiers(mods: Mods) -> KeyModifiers {
    let mut modifiers = KeyModifiers::NONE;
    for (source, target) in [
        (Mods::SHIFT, KeyModifiers::SHIFT),
        (Mods::ALT, KeyModifiers::ALT),
        (Mods::CTRL, KeyModifiers::CONTROL),
        (Mods::SUPER, KeyModifiers::SUPER),
        (Mods::HYPER, KeyModifiers::HYPER),
        (Mods::META, KeyModifiers::META),
    ] {
        if mods.contains(source) {
            modifiers |= target;
        }
    }
    modifiers
}
