// 改编自 hc-tui 的 raw_input/flush.rs 与herdr 的 raw_input.rs（Apache-2.0）。
//! 在读取空闲期处理尚未完成的控制序列。

use super::*;

impl RawInputByteFramer {
    /// 空闲超时后解析缓冲的键位，确认仍有效的报告前缀继续等待。
    pub(crate) fn flush_timeout(&mut self) -> Vec<Vec<u8>> {
        let mut chunks = self.drain_available_chunks();
        self.expire_unanswered_host_queries();

        // 迟到的鼠标报告以有效尾部为准。
        if self.timed_out_mouse_prefix.is_some() {
            return chunks;
        }

        if let Some(family) = self.discard_until {
            if family == ControlStringFamily::HostReplyCsi {
                return chunks;
            }
            let keep_split_st = self.buffer.last() == Some(&ESC);
            let keep_discarding = plausible_control_string_tail(family, &self.buffer);
            self.discarded_tail_bytes = self.discarded_tail_bytes.saturating_add(self.buffer.len());
            self.buffer.clear();
            if keep_discarding && self.discarded_tail_bytes <= MAX_DISCARDED_CONTROL_TAIL_BYTES {
                if keep_split_st {
                    self.buffer.push(ESC);
                }
            } else {
                self.discard_until = None;
                self.discarded_tail_bytes = 0;
            }
            return chunks;
        }

        if self.buffer.is_empty() {
            return chunks;
        }

        // 已确认 `CSI 27u` 的宿主继续等待迟到的鼠标尾部，等待合并到一次查询窗口。
        let mouse_wait_served = self.awaiting_mouse_tail_after.take().is_some();
        if !mouse_wait_served
            && self.host_escape_disambiguation_active
            && self.pending_could_be_escape_key()
            && could_continue_as_mouse_report(&self.buffer)
        {
            self.awaiting_mouse_tail_after = Some(self.buffer.len());
            return chunks;
        }

        if self.lone_escape_recently_flushed && self.buffer.starts_with(b"[<") {
            let mut prefix = vec![ESC];
            prefix.append(&mut self.buffer);
            self.retain_timed_out_mouse_prefix(prefix);
            self.lone_escape_recently_flushed = false;
            return chunks;
        }

        // 括号粘贴一直保留到结束符到达。
        if self.buffer.starts_with(BRACKETED_PASTE_START)
            && find_subsequence(&self.buffer, BRACKETED_PASTE_END).is_none()
        {
            return chunks;
        }

        if starts_with_incomplete_sgr_mouse_sequence(&self.buffer) && !self.awaiting_host_reply() {
            if !self.held_pending_host_reply_esc && !mouse_wait_served {
                self.held_pending_host_reply_esc = true;
                return chunks;
            }
            self.retain_timed_out_mouse_prefix(self.buffer.clone());
            self.buffer.clear();
            self.held_pending_host_reply_esc = false;
            return chunks;
        }

        if starts_with_incomplete_default_color_response(&self.buffer) {
            if self.host_color_reply_abandoned() {
                self.buffer.clear();
                self.partial_host_color_reply_read_at = None;
                return chunks;
            }
            return chunks;
        }

        if (self.host_cell_size_replies_awaited > 0 || self.host_appearance_reply_awaited)
            && self.buffer.as_slice() == b"\x1b["
        {
            if !self.held_pending_host_reply_esc && !mouse_wait_served {
                self.held_pending_host_reply_esc = true;
                return chunks;
            }
            self.host_cell_size_replies_awaited = 0;
            self.host_appearance_reply_awaited = false;
            self.held_pending_host_reply_esc = false;
        }

        if self.host_cell_size_replies_awaited > 0
            && starts_with_incomplete_host_cell_size_report(&self.buffer)
        {
            self.host_cell_size_replies_awaited = 0;
            self.held_pending_host_reply_esc = false;
            self.discard_until = Some(ControlStringFamily::HostReplyCsi);
            self.discarded_tail_bytes = 0;
            self.buffer.clear();
            return chunks;
        }

        if starts_with_incomplete_host_color_scheme_report(&self.buffer) {
            if self.host_appearance_reply_awaited && !self.held_pending_host_reply_esc {
                self.held_pending_host_reply_esc = true;
                return chunks;
            }
            self.host_appearance_reply_awaited = false;
            self.held_pending_host_reply_esc = false;
            self.discard_until = Some(ControlStringFamily::HostReplyCsi);
            self.discarded_tail_bytes = 0;
            self.buffer.clear();
            return chunks;
        }

        // 无待收查询时按传统 Alt 键位识别孤立前缀。
        if is_alt_key_introducer(&self.buffer) && !self.awaiting_host_reply() {
            chunks.push(std::mem::take(&mut self.buffer));
            return chunks;
        }

        if let Some(ControlString::Incomplete { family }) = control_string(&self.buffer) {
            // 记录控制字符串类别，继续消费迟到的答复尾部。
            self.discard_until = Some(family);
            self.discarded_tail_bytes = 0;
            self.buffer.clear();
            return chunks;
        }

        if self.buffer.as_slice() == [ESC] {
            if self.awaiting_host_reply() && !self.held_pending_host_reply_esc && !mouse_wait_served
            {
                self.held_pending_host_reply_esc = true;
                return chunks;
            }
            // 派发独立 Escape 时结束该前缀占用的查询窗口。
            self.host_color_replies_awaited = 0;
            self.host_cell_size_replies_awaited = 0;
            self.host_appearance_reply_awaited = false;
            self.held_pending_host_reply_esc = false;
            self.lone_escape_recently_flushed = true;
            chunks.push(std::mem::take(&mut self.buffer));
            return chunks;
        }

        if let Ok(text) = std::str::from_utf8(&self.buffer)
            && crate::input::raw_events::parse_terminal_key_sequence(text).is_some()
        {
            chunks.push(std::mem::take(&mut self.buffer));
            return chunks;
        }

        if starts_with_incomplete_utf8_char(&self.buffer) {
            return chunks;
        }

        if self.buffer.first() == Some(&ESC) && starts_with_incomplete_utf8_char(&self.buffer[1..])
        {
            return chunks;
        }

        self.lone_escape_recently_flushed = false;
        self.buffer.clear();
        chunks
    }
}
