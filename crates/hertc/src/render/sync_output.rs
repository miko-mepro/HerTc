//! 接收端的同步输出（DECSET 2026）：程序用 `CSI ?2026h` … `CSI ?2026l`
//! 包住一帧，这里在结束标记到达之前不放行，VT 里因此始终只有完整的一帧。
//!
//! 源自上游 hc-tui 的 `app/pane/sync_output.rs`。每次 `push` 按线上顺序返回
//! 现在可以喂给 VT 的字节：开始标记本身立即放行（VT 自己记录该模式），
//! 结束标记连同它前面的帧内容一起放行，标记之后只有光标变化的后缀也立即
//! 放行。标记可能被 chunk 边界切开，所以不完整的标记后缀要留到下一块。
//!
//! 压住的字节有两个上限：`SYNC_OUTPUT_TIMEOUT` 到点（Ghostty 用 1 秒）或
//! 超过 `SYNC_OUTPUT_MAX_HELD`（256 KiB）就整段放行，程序忘了写结束标记时
//! 只会卡一帧，不会冻住 pane。

use std::time::{Duration, Instant};

/// 一帧最多压多久；到点无论有没有结束标记都放行。
pub const SYNC_OUTPUT_TIMEOUT: Duration = Duration::from_secs(1);
/// 一帧最多压多少字节；超出说明程序有错，整段放行。
pub const SYNC_OUTPUT_MAX_HELD: usize = 256 * 1024;

/// `CSI ?2026` 前缀，后面紧跟 `h` 或 `l`。
const PREFIX: &[u8] = b"\x1b[?2026";
/// 完整标记的长度。
const MARKER_LEN: usize = PREFIX.len() + 1;

/// 一个 pane 的同步块状态：已收到但还没喂的字节，以及是否正在压帧。
#[derive(Default)]
pub struct SyncOutput {
    /// 还没喂的字节：压住的帧，或没有压帧时可能构成标记的尾巴。
    buffer: Vec<u8>,
    /// 正在压帧：`2026h` 已放行（或已收到），`2026l` 还没到。
    open: bool,
    /// 压帧开始的时刻，超时上限的起点。
    since: Option<Instant>,
}

impl SyncOutput {
    /// 追加一块输出，返回按顺序现在可以喂给 VT 的字节；压帧期间可能为空。
    pub fn push(&mut self, bytes: &[u8], now: Instant) -> Vec<u8> {
        self.buffer.extend_from_slice(bytes);
        // 压得太多的帧不是正常程序写的，整段放行让 pane 继续画。
        if self.open && self.buffer.len() >= SYNC_OUTPUT_MAX_HELD {
            return self.flush();
        }
        let mut feed_to = 0usize;
        let mut scan = 0usize;
        while let Some((at, begin)) = next_marker(&self.buffer, scan) {
            let end = at + MARKER_LEN;
            if begin {
                if !self.open {
                    // 开始标记立刻放行：VT 按自己的状态回答 DECRQM，
                    // 帧内容在我们这里等待。
                    self.open = true;
                    self.since = Some(now);
                    feed_to = end;
                }
                // 帧内重复的开始标记不重新计时。
            } else {
                // 结束标记连同它前面的帧内容一起放行。
                self.open = false;
                self.since = None;
                feed_to = end;
            }
            scan = end;
        }
        if !self.open {
            // 没有压帧：喂掉尾巴，但可能是下一块标记开头的后缀要留下。
            let keep = partial_marker_len(&self.buffer[feed_to..]);
            feed_to = self.buffer.len() - keep;
        }
        self.take(feed_to)
    }

    /// 压帧的超时到点时刻；没有压帧时为 `None`。
    pub fn wake(&self) -> Option<Instant> {
        self.since.map(|since| since + SYNC_OUTPUT_TIMEOUT)
    }

    /// 超时到点：返回现在应当放行的字节；还没到点时为 `None`。
    pub fn release(&mut self, now: Instant) -> Option<Vec<u8>> {
        let due = self.wake()?;
        (now >= due).then(|| self.flush())
    }

    fn flush(&mut self) -> Vec<u8> {
        self.open = false;
        self.since = None;
        std::mem::take(&mut self.buffer)
    }

    fn take(&mut self, to: usize) -> Vec<u8> {
        if to == 0 {
            return Vec::new();
        }
        self.buffer.drain(..to).collect()
    }
}

/// `from` 之后第一个 `2026h`/`2026l`，返回 `(偏移, 是否为开始标记)`。
fn next_marker(bytes: &[u8], from: usize) -> Option<(usize, bool)> {
    let mut at = from;
    while at + PREFIX.len() <= bytes.len() {
        if &bytes[at..at + PREFIX.len()] == PREFIX {
            match bytes.get(at + PREFIX.len()) {
                Some(b'h') => return Some((at, true)),
                Some(b'l') => return Some((at, false)),
                _ => {}
            }
        }
        at += 1;
    }
    None
}

/// `bytes` 末尾最长的、可以成为下一个标记开头的后缀长度。
fn partial_marker_len(bytes: &[u8]) -> usize {
    let max = PREFIX.len().min(bytes.len());
    (1..=max)
        .rev()
        .find(|len| bytes[bytes.len() - len..] == PREFIX[..*len])
        .unwrap_or(0)
}
