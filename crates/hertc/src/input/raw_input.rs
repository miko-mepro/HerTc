// 改编自 hc-tui 的 raw_input.rs 与herdr 的 raw_input.rs（Apache-2.0）。
//! 按宿主查询窗口和键盘时序把 stdin 切成完整事件。

use std::time::{Duration, Instant};

use crate::input::raw_events::Decoded;
use crate::input::raw_frames::*;

mod flush;
mod limits;

/// 等待普通键位前缀后续字节的时间。
pub(crate) const RAW_INPUT_IDLE_FLUSH_TIMEOUT_MS: i32 = 10;
/// 鼠标捕获时保留可能分段到达的 CSI 前缀。
pub(crate) const MOUSE_ACTIVE_CSI_INTRODUCER_FLUSH_TIMEOUT_MS: i32 = 50;
/// 鼠标捕获时为单独的 ESC 保留 SGR 报告的后续窗口。
pub(crate) const MOUSE_ACTIVE_ESCAPE_SEQUENCE_FLUSH_TIMEOUT_MS: i32 = 150;
/// 已确认 Escape 消歧时等待迟到的鼠标报告尾部。
const DISAMBIGUATED_MOUSE_TAIL_FLUSH_TIMEOUT_MS: i32 = 500;
/// 已进入控制序列后容许较长的分段间隔。
pub(crate) const INCOMPLETE_SEQUENCE_FLUSH_TIMEOUT_MS: i32 = 500;

const HOST_COLOR_QUERY_REPLIES: u16 = 258;
/// 从最近一次探测或答复起算的宿主答复窗口。
const HOST_REPLY_QUIET_WINDOW: Duration = Duration::from_secs(1);
/// 一条未完成的 OSC 默认色答复所占用的最长空闲时间。
const HOST_COLOR_REPLY_IDLE_LIMIT: Duration = Duration::from_secs(1);
const HOST_CELL_SIZE_QUERY_REPLIES: u16 = 1;

#[derive(Default)]
pub(crate) struct RawInputByteFramer {
    limits: limits::InputLimits,
    buffer: Vec<u8>,
    discard_until: Option<ControlStringFamily>,
    discarded_tail_bytes: usize,
    // 将已超时的鼠标前缀留作校验后续字节。
    timed_out_mouse_prefix: Option<Vec<u8>>,
    lone_escape_recently_flushed: bool,
    host_color_replies_awaited: u16,
    host_cell_size_replies_awaited: u16,
    host_appearance_reply_awaited: bool,
    /// 最近一次探测或答复的时间，用于部分答复时判断窗口是否到期。
    host_reply_activity_at: Option<Instant>,
    /// 最近一次读到未完成 OSC 默认色答复的时间。
    partial_host_color_reply_read_at: Option<Instant>,
    held_pending_host_reply_esc: bool,
    split_coalesced_escape: bool,
    host_escape_disambiguation_active: bool,
    awaiting_mouse_tail_after: Option<usize>,
}

impl RawInputByteFramer {
    pub(crate) fn for_host_input() -> Self {
        Self {
            split_coalesced_escape: true,
            ..Self::default()
        }
    }

    pub(crate) fn push(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        if data.is_empty() {
            return self.push_extended();
        }
        let mut chunks = Vec::new();
        for part in data.chunks(8192) {
            let part = self.limits.consume(part);
            if part.is_empty() {
                continue;
            }
            self.drop_abandoned_host_color_reply();
            self.buffer.extend_from_slice(part);
            self.enforce_limits();
            chunks.extend(self.push_extended());
            self.partial_host_color_reply_read_at =
                starts_with_incomplete_default_color_response(&self.buffer).then(Instant::now);
        }
        chunks
    }

    fn push_extended(&mut self) -> Vec<Vec<u8>> {
        if let Some(prefix_len) = self.awaiting_mouse_tail_after.take()
            && !continues_escape_sequence(&self.buffer)
        {
            // 后续字节形成独立输入时，先派发已经等待的键位。
            let mut chunks = vec![self.buffer.drain(..prefix_len).collect()];
            chunks.extend(self.drain_available_chunks());
            return chunks;
        }
        self.drain_available_chunks()
    }

    /// 每次查询增加待收答复数，并延长分段 OSC 的归属窗口。
    pub(crate) fn host_color_query_sent(&mut self) {
        self.host_color_query_sent_with_replies(HOST_COLOR_QUERY_REPLIES);
    }

    fn host_color_query_sent_with_replies(&mut self, replies: u16) {
        self.host_color_replies_awaited = self.host_color_replies_awaited.saturating_add(replies);
        self.held_pending_host_reply_esc = false;
        self.host_reply_activity_at = Some(Instant::now());
    }

    /// 按最大报告长度和空闲时间判定未完成答复是否到期。
    fn host_color_reply_abandoned(&self) -> bool {
        self.buffer.len() >= MAX_DISCARDED_CONTROL_TAIL_BYTES
            || self
                .partial_host_color_reply_read_at
                .is_none_or(|at| at.elapsed() >= HOST_COLOR_REPLY_IDLE_LIMIT)
    }

    fn drop_abandoned_host_color_reply(&mut self) {
        if self.partial_host_color_reply_read_at.is_none()
            || !starts_with_incomplete_default_color_response(&self.buffer)
            || !self.host_color_reply_abandoned()
        {
            return;
        }
        self.buffer.clear();
        self.partial_host_color_reply_read_at = None;
    }

    /// 为 XTWINOPS 单元格尺寸答复保留分段窗口。
    pub(crate) fn host_cell_size_query_sent(&mut self) {
        self.host_cell_size_replies_awaited = HOST_CELL_SIZE_QUERY_REPLIES;
        self.held_pending_host_reply_esc = false;
        self.host_reply_activity_at = Some(Instant::now());
    }

    /// 为宿主明暗答复保留分段窗口。
    pub(crate) fn host_appearance_query_sent(&mut self) {
        self.host_appearance_reply_awaited = true;
        self.held_pending_host_reply_esc = false;
        self.host_reply_activity_at = Some(Instant::now());
    }

    fn awaiting_host_reply(&self) -> bool {
        (self.host_color_replies_awaited > 0
            || self.host_cell_size_replies_awaited > 0
            || self.host_appearance_reply_awaited)
            && self
                .host_reply_activity_at
                .is_some_and(|at| at.elapsed() < HOST_REPLY_QUIET_WINDOW)
    }

    /// 宿主答复窗口到期后恢复普通键位时序。
    fn expire_unanswered_host_queries(&mut self) {
        if self.awaiting_host_reply() || self.host_reply_activity_at.is_none() {
            return;
        }
        self.host_color_replies_awaited = 0;
        self.host_cell_size_replies_awaited = 0;
        self.host_appearance_reply_awaited = false;
        self.held_pending_host_reply_esc = false;
        self.host_reply_activity_at = None;
    }

    pub(crate) fn has_pending_input(&self) -> bool {
        !self.buffer.is_empty()
    }

    pub(crate) fn set_host_escape_disambiguation_active(&mut self, active: bool) {
        self.host_escape_disambiguation_active = active;
    }

    fn pending_could_be_escape_key(&self) -> bool {
        is_escape_key_prefix(&self.buffer)
    }

    /// 前缀仍可能是键位时用短等待，控制序列内部用长等待。
    pub(crate) fn idle_flush_timeout_ms(&self, host_mouse_capture_active: bool) -> i32 {
        if self.buffer.is_empty() {
            return RAW_INPUT_IDLE_FLUSH_TIMEOUT_MS;
        }
        if self.awaiting_host_reply() && matches!(self.buffer.as_slice(), b"\x1b[" | b"\x1b]") {
            return INCOMPLETE_SEQUENCE_FLUSH_TIMEOUT_MS;
        }
        if self.pending_could_be_escape_key() {
            if !host_mouse_capture_active {
                return RAW_INPUT_IDLE_FLUSH_TIMEOUT_MS;
            }
            return match self.buffer.as_slice() {
                [ESC] => MOUSE_ACTIVE_ESCAPE_SEQUENCE_FLUSH_TIMEOUT_MS,
                b"\x1b[" => MOUSE_ACTIVE_CSI_INTRODUCER_FLUSH_TIMEOUT_MS,
                _ => RAW_INPUT_IDLE_FLUSH_TIMEOUT_MS,
            };
        }
        if self.buffer.first() == Some(&ESC) || starts_with_incomplete_utf8_char(&self.buffer) {
            return INCOMPLETE_SEQUENCE_FLUSH_TIMEOUT_MS;
        }
        RAW_INPUT_IDLE_FLUSH_TIMEOUT_MS
    }

    pub(crate) fn held_input_flush_timeout_ms(&self) -> i32 {
        if self.awaiting_mouse_tail_after.is_some() {
            DISAMBIGUATED_MOUSE_TAIL_FLUSH_TIMEOUT_MS
        } else {
            RAW_INPUT_IDLE_FLUSH_TIMEOUT_MS
        }
    }

    fn retain_timed_out_mouse_prefix(&mut self, prefix: Vec<u8>) {
        self.timed_out_mouse_prefix = (prefix.len() < MAX_DISCARDED_CONTROL_TAIL_BYTES
            && plausible_sgr_mouse_prefix(&prefix))
        .then_some(prefix);
    }

    fn drain_available_chunks(&mut self) -> Vec<Vec<u8>> {
        let mut chunks = Vec::new();

        loop {
            if let Some(prefix) = &self.timed_out_mouse_prefix {
                match classify_sgr_mouse_continuation(prefix, &self.buffer) {
                    SgrMouseContinuation::Incomplete => break,
                    SgrMouseContinuation::Complete(len) => {
                        self.buffer.drain(..len);
                    }
                    SgrMouseContinuation::Invalid => {}
                }
                self.timed_out_mouse_prefix = None;
            }

            if self.lone_escape_recently_flushed {
                if starts_with_incomplete_orphaned_sgr_mouse_tail(&self.buffer) {
                    break;
                }
                if discard_complete_orphaned_sgr_mouse_tail(&mut self.buffer) {
                    self.lone_escape_recently_flushed = false;
                    continue;
                }
                self.lone_escape_recently_flushed = false;
            }

            if let Some(family) = self.discard_until {
                if family == ControlStringFamily::HostReplyCsi {
                    if discard_host_reply_csi_tail(&mut self.buffer, &mut self.discarded_tail_bytes)
                    {
                        self.discard_until = None;
                        self.discarded_tail_bytes = 0;
                        continue;
                    }
                    break;
                }
                let Some(terminator_len) =
                    control_string_terminator_for_family(&self.buffer, family)
                else {
                    break;
                };
                self.buffer.drain(..terminator_len);
                self.discard_until = None;
                self.discarded_tail_bytes = 0;
                continue;
            }

            // Kitty 报告携带自身修饰键。相邻的 ESC 独立派发。
            if self.buffer.starts_with(b"\x1b\x1b")
                && (self.split_coalesced_escape || starts_with_kitty_key_report(&self.buffer[1..]))
            {
                chunks.push(vec![ESC]);
                self.buffer.drain(..1);
                continue;
            }

            let Some((event, consumed)) = crate::input::raw_events::extract_one_event(&self.buffer)
            else {
                break;
            };
            use crate::host::HostReply as H;
            if matches!(
                event,
                Decoded::Reply(H::Foreground(_) | H::Background(_) | H::Palette(..))
            ) {
                self.host_color_replies_awaited = self.host_color_replies_awaited.saturating_sub(1);
            } else if matches!(event, Decoded::Reply(H::CellSize { .. })) {
                self.host_cell_size_replies_awaited =
                    self.host_cell_size_replies_awaited.saturating_sub(1);
            } else if matches!(event, Decoded::Reply(H::Dark | H::Light)) {
                self.host_appearance_reply_awaited = false;
            }
            if is_host_reply_event(&event) && self.host_reply_activity_at.is_some() {
                // 批量调色板答复到达期间续上当前查询窗口。
                self.host_reply_activity_at = Some(Instant::now());
            }
            self.held_pending_host_reply_esc = false;
            chunks.push(self.buffer[..consumed].to_vec());
            self.buffer.drain(..consumed);
        }

        chunks
    }
}

fn is_host_reply_event(event: &Decoded) -> bool {
    matches!(event, Decoded::Reply(_))
}
