//! OSC 0/2 标题与 OSC 9 进度的被动采集。

use hc_vt::{Error, OscScanner};

/// 保留字符串的字符上限：标题与进度都来自不受信的程序输出。
const MAX_CHARS: usize = 256;

/// 采集程序通过 OSC 发出的标题与进度。
///
/// 序列解析状态跨 `observe` 调用保留；`clear` 只丢弃已保留的证据，
/// 不打断正在解析的序列。
pub struct AgentOscTracker {
    scanner: OscScanner,
    title: Option<String>,
    progress: Option<String>,
}

impl AgentOscTracker {
    /// 创建采集器；OSC 解析器分配失败时返回底层错误。
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            scanner: OscScanner::new()?,
            title: None,
            progress: None,
        })
    }

    /// 送入任意切分的终端字节，返回标题或进度证据是否变化。
    pub fn observe(&mut self, bytes: &[u8]) -> bool {
        let (scanner, title, progress) = (&mut self.scanner, &mut self.title, &mut self.progress);
        let mut changed = false;
        scanner.feed(bytes, |command| match command.command.as_str() {
            "0" | "2" => {
                let value = sanitize(&command.payload);
                let value = (!value.is_empty()).then_some(value);
                changed |= *title != value;
                *title = value;
            }
            "9" => {
                let value = Some(sanitize(&command.payload));
                changed |= *progress != value;
                *progress = value;
            }
            _ => {}
        });
        changed
    }

    /// 最近一次 OSC 0/2 标题；空载荷表示清空。
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// 最近一次 OSC 9 进度载荷。
    pub fn progress(&self) -> Option<&str> {
        self.progress.as_deref()
    }

    /// 前台 agent 变化时丢弃旧进程留下的证据；进行中的解析保持不变。
    pub fn clear(&mut self) {
        self.title = None;
        self.progress = None;
    }
}

fn sanitize(payload: &str) -> String {
    payload
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_CHARS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracker() -> AgentOscTracker {
        AgentOscTracker::new().expect("tracker")
    }

    #[test]
    fn collects_a_title_split_across_feeds() {
        let mut tracker = tracker();
        tracker.observe(b"\x1b]2;hel");
        assert_eq!(tracker.title(), None);
        tracker.observe(b"lo\x07");
        assert_eq!(tracker.title(), Some("hello"));
    }

    #[test]
    fn collects_progress_from_osc_nine() {
        let mut tracker = tracker();
        tracker.observe(b"\x1b]9;4;1;50\x07");
        assert_eq!(tracker.progress(), Some("4;1;50"));
    }

    #[test]
    fn truncates_long_payloads_to_256_chars() {
        let mut tracker = tracker();
        let mut bytes = b"\x1b]2;".to_vec();
        bytes.extend(std::iter::repeat_n(b'a', 300));
        bytes.push(0x07);
        tracker.observe(&bytes);
        assert_eq!(tracker.title().map(str::len), Some(MAX_CHARS));
    }

    #[test]
    fn clear_then_collect_again() {
        let mut tracker = tracker();
        tracker.observe(b"\x1b]2;old\x07");
        tracker.observe(b"\x1b]9;working\x07");
        assert_eq!(tracker.title(), Some("old"));
        assert_eq!(tracker.progress(), Some("working"));

        tracker.clear();
        assert_eq!(tracker.title(), None);
        assert_eq!(tracker.progress(), None);

        tracker.observe(b"\x1b]0;new\x07");
        assert_eq!(tracker.title(), Some("new"));
    }

    #[test]
    fn an_empty_title_clears_the_retained_value() {
        let mut tracker = tracker();
        tracker.observe(b"\x1b]2;old\x07");
        tracker.observe(b"\x1b]2;\x07");
        assert_eq!(tracker.title(), None);
    }
}
