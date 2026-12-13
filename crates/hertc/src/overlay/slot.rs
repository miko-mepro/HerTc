//! 浮层槽位：同时只有一个浮层，`Mode::Overlay` 与它同进同出。

use crate::input::modes::Mode;
use crate::input::route::Router;
use crate::overlay::global_menu::GlobalMenu;
use crate::overlay::overlay::{Overlay, OverlayKind};
use crate::release_notes::ReleaseData;

/// 唯一的浮层槽位。
#[derive(Default)]
pub struct Overlays {
    active: Option<Overlay>,
    pub releases: ReleaseData,
    pub integration_updates_available: bool,
}

impl Overlays {
    /// 空槽位。
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前浮层。
    pub fn active(&self) -> Option<&Overlay> {
        self.active.as_ref()
    }

    /// 当前浮层，可变。
    pub fn active_mut(&mut self) -> Option<&mut Overlay> {
        self.active.as_mut()
    }

    /// 放入浮层；槽位已占用时替换当前浮层，浮层模式不重复压栈。
    pub fn open(&mut self, mut overlay: Overlay, router: &mut Router) {
        if overlay.kind() == OverlayKind::GlobalMenu {
            overlay.set_menu(self.menu());
        }
        if self.active.replace(overlay).is_none() {
            router.stack_mut().push(Mode::Overlay);
        }
    }

    /// 取走浮层并退出浮层模式；没有浮层时为空操作。
    pub fn close(&mut self, router: &mut Router) -> Option<Overlay> {
        let overlay = self.active.take()?;
        if router.stack().top() == Mode::Overlay {
            router.stack_mut().pop();
        }
        Some(overlay)
    }

    pub fn menu(&self) -> GlobalMenu {
        GlobalMenu {
            update_available: self.releases.update_available,
            latest_release_notes_available: self.releases.notes.is_some(),
            integration_updates_available: self.integration_updates_available,
        }
    }

    pub fn open_release_notes(&mut self, router: &mut Router) {
        if let Some(notes) = self.releases.notes.clone() {
            self.open(Overlay::release(notes), router);
        }
    }

    pub fn dismiss_release(&mut self, router: &mut Router) -> std::io::Result<()> {
        let Some(release) = self.active().and_then(|overlay| overlay.release.as_ref()) else {
            return Ok(());
        };
        release.content.mark_seen()?;
        if self.releases.announcement.as_ref() == Some(&release.content) {
            self.releases.announcement = None;
        }
        self.close(router);
        Ok(())
    }

    /// 只在空槽位打开未读公告。发行方替换或撤回正文时同步当前浮层。
    pub fn reconcile_releases(&mut self, router: &mut Router, allow_announcement: bool) -> bool {
        let menu = self.menu();
        let next = match self.active.as_mut() {
            Some(overlay) if overlay.kind() == OverlayKind::GlobalMenu => {
                if overlay.menu() == menu {
                    return false;
                }
                overlay.set_menu(menu);
                return true;
            }
            Some(overlay) if overlay.kind() == OverlayKind::ReleaseNotes => {
                self.releases.notes.as_ref()
            }
            Some(overlay) if overlay.kind() == OverlayKind::ProductAnnouncement => {
                self.releases.announcement.as_ref()
            }
            None if allow_announcement => self.releases.announcement.as_ref(),
            _ => return false,
        };
        let current = self
            .active()
            .and_then(|o| o.release.as_ref())
            .map(|r| &r.content);
        if current == next {
            return false;
        }
        if let Some(content) = next.cloned() {
            self.open(Overlay::release(content), router);
        } else {
            self.close(router);
        }
        true
    }
}
