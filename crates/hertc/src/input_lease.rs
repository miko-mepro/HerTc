// 改编自 herdr 的 input/lease.rs 与 client/shell/input.rs（Apache-2.0）。
//! 在当前 viewer 内，将重复与释放配回实际收到按下的 attach。

use std::collections::HashMap;
use std::sync::Arc;

use hc_vt::{Action, Key};

use super::{AttachTarget, Attachments, PaneAttachment, PaneCmd, TerminalKey, View};

struct InputLease {
    release: TerminalKey,
    target: Option<Arc<AttachTarget>>,
}

#[derive(Default)]
pub(super) struct InputLeaseTable {
    held: HashMap<Key, InputLease>,
}

impl InputLeaseTable {
    /// 在浮层、Peek 和快捷键消费之前登记按下。只有实际送达的键才取得目标。
    pub(super) fn press(&mut self, key: &TerminalKey, reports_releases: bool) {
        let id = key.identity();
        if key.tracks_release(reports_releases) {
            self.held.insert(id, InputLease { release: key.release(key.input.mods), target: None });
        } else {
            self.held.remove(&id);
        }
    }

    pub(super) fn forward_press(&mut self, key: &TerminalKey, view: &mut View, attach: &PaneAttachment) {
        view.scroll_to_bottom(&attach.target.pane);
        if send_key(key, view, attach) && let Some(lease) = self.held.get_mut(&key.identity()) {
            lease.target = Some(attach.target.clone());
        }
    }

    fn take_release(&mut self, key: &TerminalKey) -> Option<InputLease> {
        let id = key.identity();
        if let Some(lease) = self.held.remove(&id) {
            return Some(lease);
        }
        let Key::Char(ch) = id else { return None };
        fn single(mut chars: impl Iterator<Item = char>) -> Option<char> {
            let first = chars.next()?;
            chars.next().is_none().then_some(first)
        }
        let other = if ch.is_lowercase() {
            single(ch.to_uppercase())
        } else {
            single(ch.to_lowercase())
        };
        for alias in key.shifted_codepoint().into_iter().chain(other) {
            if let Some(lease) = self.held.remove(&Key::Char(alias)) {
                return Some(lease);
            }
        }
        // 宿主可能先交付 Shift 产生的文字，再以已松开 Shift 的键名上报释放。
        if self.held.len() == 1 {
            let (&id, lease) = self.held.iter().next()?;
            if lease.target.is_some() && lease.release.is_plain_text() {
                return self.held.remove(&id);
            }
        }
        None
    }

    pub(super) fn release(&mut self, key: &TerminalKey, view: &View, attachments: &Attachments) {
        let Some(mut lease) = self.take_release(key) else { return };
        let Some(attach) = lease.attachment(attachments) else { return };
        if key.identity() == lease.release.identity() && key.input.key != lease.release.input.key {
            lease.release.input.mods = key.input.mods;
            send_key(&lease.release, view, attach);
        } else {
            send_key(key, view, attach);
        }
    }

    pub(super) fn repeat(&self, key: &TerminalKey, view: &View, attachments: &Attachments, input: Option<&PaneAttachment>) -> bool {
        let Some(lease) = self.held.get(&key.identity()).filter(|lease| lease.target.is_some()) else { return false };
        if let Some(attach) = lease.attachment(attachments)
            && input.is_some_and(|current| current.target.popup == attach.target.popup)
        {
            send_key(key, view, attach);
        }
        true
    }

    pub(super) fn release_all(&mut self, view: &View, attachments: &Attachments) {
        for (_, lease) in self.held.drain() {
            if !lease.release.is_plain_text() && let Some(attach) = lease.attachment(attachments) {
                send_key(&lease.release, view, attach);
            }
        }
    }

    pub(super) fn retain_targets(&mut self, mut current: impl FnMut(&Arc<AttachTarget>) -> bool) {
        self.held.retain(|_, lease| lease.target.as_ref().is_none_or(&mut current));
    }
}

impl InputLease {
    fn attachment<'a>(&self, attachments: &'a Attachments) -> Option<&'a PaneAttachment> {
        let target = self.target.as_ref()?;
        attachments.get(&target.terminal).filter(|attach| Arc::ptr_eq(&attach.target, target))
    }
}

fn send_key(key: &TerminalKey, view: &View, attach: &PaneAttachment) -> bool {
    let pane = &attach.target.pane;
    let bytes = match key.vt_event() {
        Some(spec) => view.encode_key_event(pane, &spec),
        None => view.encode_key(pane, &key.input),
    };
    let Some(bytes) = bytes.filter(|bytes| !bytes.is_empty()) else {
        return false;
    };
    let command = if key.input.action == Action::Release {
        PaneCmd::Release(bytes)
    } else {
        PaneCmd::Bytes(bytes)
    };
    attach.command.send(command).is_ok()
}
