//! 全局菜单与单列 switcher 共用的发布条目及动作。

use crate::i18n;
use crate::input::keys::Action;
use crate::overlay::overlay::OverlayOutcome;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalMenuAction {
    Binding(Action),
    WhatsNew,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GlobalMenu {
    pub update_available: bool,
    pub latest_release_notes_available: bool,
    pub integration_updates_available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub label: &'static str,
    pub action: GlobalMenuAction,
    pub badge: bool,
}

impl GlobalMenu {
    pub fn items(self) -> impl Iterator<Item = Item> {
        use GlobalMenuAction::{Binding, WhatsNew};
        [
            Some(Item {
                label: i18n::text("settings", "设置"),
                action: Binding(Action::Settings),
                badge: self.integration_updates_available,
            }),
            Some(Item {
                label: i18n::text("keybinds", "快捷键"),
                action: Binding(Action::Help),
                badge: false,
            }),
            Some(Item {
                label: i18n::text("reload config", "重载配置"),
                action: Binding(Action::ReloadConfig),
                badge: false,
            }),
            (self.update_available || self.latest_release_notes_available).then_some(Item {
                label: if self.update_available {
                    i18n::text("update ready", "更新就绪")
                } else {
                    i18n::text("what's new", "新内容")
                },
                action: WhatsNew,
                badge: self.update_available,
            }),
            Some(Item {
                label: i18n::text("detach", "脱离"),
                action: Binding(Action::Detach),
                badge: false,
            }),
        ]
        .into_iter()
        .flatten()
    }

    pub fn moved(self, highlighted: usize, delta: isize) -> usize {
        highlighted
            .saturating_add_signed(delta)
            .min(self.items().count() - 1)
    }

    pub fn activate(self, index: usize) -> OverlayOutcome {
        match self.items().nth(index).map(|item| item.action) {
            Some(GlobalMenuAction::Binding(action)) => OverlayOutcome::Action(action),
            Some(GlobalMenuAction::WhatsNew) if self.latest_release_notes_available => {
                OverlayOutcome::OpenReleaseNotes
            }
            _ => OverlayOutcome::None,
        }
    }

    pub fn rows(self, highlighted: usize) -> Vec<(&'static str, bool)> {
        let selected = self.moved(highlighted, 0);
        self.items()
            .enumerate()
            .map(|(index, item)| (item.label, index == selected))
            .collect()
    }
}
