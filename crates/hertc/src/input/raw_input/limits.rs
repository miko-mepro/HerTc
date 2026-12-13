// 改编自 hc-tui 的 raw_input/limits.rs 与herdr 的 raw_input.rs（Apache-2.0）。
//! 超长输入只保留结束符识别状态，直至消费完整记录。

use super::*;
const MAX_INPUT_BYTES: usize = 256 * 1024;

#[derive(Default)]
pub(super) struct InputLimits {
    discard: Option<Discard>,
    rejection: Option<&'static str>,
}

enum Discard {
    Paste(usize),
    Control {
        family: ControlStringFamily,
        escape: bool,
    },
    Csi,
}

impl InputLimits {
    pub(super) fn consume<'a>(&mut self, bytes: &'a [u8]) -> &'a [u8] {
        if self.discard.is_none() {
            return bytes;
        }
        for (index, &byte) in bytes.iter().enumerate() {
            let done = match self.discard.as_mut().expect("discard state") {
                Discard::Paste(matched) => {
                    *matched = if byte == BRACKETED_PASTE_END[*matched] {
                        *matched + 1
                    } else {
                        usize::from(byte == ESC)
                    };
                    *matched == BRACKETED_PASTE_END.len()
                }
                Discard::Control { family, escape } => {
                    let done = (*escape && byte == b'\\')
                        || (*family == ControlStringFamily::Osc && byte == 7);
                    *escape = byte == ESC;
                    done
                }
                Discard::Csi => (0x40..=0x7e).contains(&byte),
            };
            if done {
                self.discard = None;
                return &bytes[index + 1..];
            }
        }
        &[]
    }
}

impl RawInputByteFramer {
    pub(super) fn enforce_limits(&mut self) {
        let (discard, skip, rejection) = if self.buffer.starts_with(BRACKETED_PASTE_START) {
            let end =
                find_subsequence(&self.buffer, BRACKETED_PASTE_END).unwrap_or(self.buffer.len());
            if end.saturating_sub(BRACKETED_PASTE_START.len()) <= MAX_INPUT_BYTES {
                return;
            }
            (
                Discard::Paste(0),
                BRACKETED_PASTE_START.len(),
                Some("粘贴超过 256 KiB 输入上限"),
            )
        } else if self.buffer.len() > MAX_INPUT_BYTES {
            if let Some(family) = self.discard_until.take() {
                let discard = if family == ControlStringFamily::HostReplyCsi {
                    Discard::Csi
                } else {
                    Discard::Control {
                        family,
                        escape: false,
                    }
                };
                (discard, 0, None)
            } else if let Some(control) = control_string(&self.buffer) {
                let family = match control {
                    ControlString::Complete { family, .. }
                    | ControlString::Incomplete { family } => family,
                };
                (
                    Discard::Control {
                        family,
                        escape: false,
                    },
                    2,
                    None,
                )
            } else if self.buffer.starts_with(b"\x1b[") {
                (Discard::Csi, 2, Some("键盘序列超过 256 KiB 输入上限"))
            } else {
                return;
            }
        } else {
            return;
        };
        self.limits.discard = Some(discard);
        if rejection.is_some() {
            self.limits.rejection = rejection;
        }
        let oversized = std::mem::take(&mut self.buffer);
        self.buffer
            .extend_from_slice(self.limits.consume(&oversized[skip..]));
    }

    pub(crate) fn take_rejection(&mut self) -> Option<&'static str> {
        self.limits.rejection.take()
    }

    /// 括号粘贴和未完成的 UTF-8 都由后续字节推进。
    pub(crate) fn needs_timeout(&self) -> bool {
        let incomplete_paste = self.buffer.starts_with(BRACKETED_PASTE_START)
            && find_subsequence(&self.buffer, BRACKETED_PASTE_END).is_none();
        let incomplete_text = starts_with_incomplete_utf8_char(&self.buffer)
            || (self.buffer.first() == Some(&ESC)
                && starts_with_incomplete_utf8_char(&self.buffer[1..]));
        self.has_pending_input() && !incomplete_paste && !incomplete_text
    }

    /// EOF 仅派发已经完整的键位和报告。
    pub(crate) fn finish(&mut self) -> Vec<Vec<u8>> {
        self.host_color_replies_awaited = 0;
        self.host_cell_size_replies_awaited = 0;
        self.host_appearance_reply_awaited = false;
        self.host_reply_activity_at = None;
        self.host_escape_disambiguation_active = false;
        self.awaiting_mouse_tail_after = None;
        self.flush_timeout()
    }
}
