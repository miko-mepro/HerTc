//! 流式 OSC 采集：按 `ESC ]` … BEL/ST 切出完整序列，再交给
//! libghostty-vt 的 OSC 解析器，只向外暴露命令号与载荷。
//!
//! 解析器状态跨 `feed` 调用保留，因此分片到达的序列在拼接后同样有效。

use std::ptr;

use crate::ffi;
use crate::vt::Error;

/// 一条完整 OSC 序列：首个分号之前的命令号，以及其后的原始载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OscCommand {
    /// 命令号文本，例如 `0`、`2`、`9`。
    pub command: String,
    /// 首个分号之后的全部字节，按 UTF-8 有损解码。
    pub payload: String,
}

/// 单条 OSC 序列的载荷上限；超过后丢弃直到终止符。
const MAX_BODY_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ScanState {
    #[default]
    Ground,
    Escape,
    Body,
    BodyEscape,
    IgnoringString,
    IgnoringStringEscape,
    Discarding,
    DiscardingEscape,
}

fn is_ignored_string_intro(byte: u8) -> bool {
    matches!(byte, b'P' | b'_' | b'^' | b'X')
}

/// 围绕 `GhosttyOscParser` 的流式包装：喂原始终端字节，回调完整序列。
pub struct OscScanner {
    parser: ffi::OscParserHandle,
    state: ScanState,
    body: Vec<u8>,
    /// 单条序列的载荷上限。
    max_body_bytes: usize,
    /// 因超出上限被丢弃的序列条数。
    dropped: u64,
}

impl OscScanner {
    /// 创建解析器；单条 OSC 的载荷上限是 [`MAX_BODY_BYTES`]。
    /// 内存不足或设不上上限时返回底层错误。
    pub fn new() -> Result<Self, Error> {
        Self::with_max_body_bytes(MAX_BODY_BYTES)
    }

    /// 以指定载荷上限创建解析器。
    ///
    /// 上限只管单条序列的收集长度：超过它的序列不会交给 `receive`。
    /// OSC 52 的 base64 载荷随复制长度增长，需要这个上限可调。
    pub fn with_max_body_bytes(max: usize) -> Result<Self, Error> {
        let mut parser: ffi::OscParserHandle = ptr::null_mut();
        let rc = unsafe { ffi::ghostty_osc_new(ptr::null(), &mut parser) };
        if rc != ffi::SUCCESS {
            return Err(Error::Ghostty(rc));
        }
        let rc = unsafe {
            ffi::ghostty_osc_set(
                parser,
                ffi::OSC_OPT_UNKNOWN_MAX_BYTES,
                (&raw const max).cast(),
            )
        };
        if rc != ffi::SUCCESS {
            unsafe { ffi::ghostty_osc_free(parser) };
            return Err(Error::Ghostty(rc));
        }
        Ok(Self {
            parser,
            state: ScanState::Ground,
            body: Vec::new(),
            max_body_bytes: max,
            dropped: 0,
        })
    }

    /// 送入任意切分的终端字节；每完成一条序列调用一次 `receive`。
    ///
    /// `receive` 只收到被 libghostty-vt 识别为合法 OSC 的序列；被取消、
    /// 语法错误或超出载荷上限的序列不会出现。
    pub fn feed(&mut self, bytes: &[u8], mut receive: impl FnMut(OscCommand)) {
        let mut cursor = 0;
        while cursor < bytes.len() {
            if matches!(self.state, ScanState::Ground | ScanState::IgnoringString) {
                let Some(offset) = bytes[cursor..].iter().position(|&byte| byte == 0x1b) else {
                    break;
                };
                cursor += offset;
            }
            let byte = bytes[cursor];
            cursor += 1;
            match self.state {
                ScanState::Ground => {
                    if byte == 0x1b {
                        self.state = ScanState::Escape;
                    }
                }
                ScanState::Escape => match byte {
                    b']' => {
                        self.body.clear();
                        self.state = ScanState::Body;
                    }
                    0x1b => self.state = ScanState::Escape,
                    byte if is_ignored_string_intro(byte) => {
                        self.state = ScanState::IgnoringString;
                    }
                    _ => self.state = ScanState::Ground,
                },
                ScanState::Body => match byte {
                    0x07 => self.finish(0x07, &mut receive),
                    0x1b => self.state = ScanState::BodyEscape,
                    _ => {
                        self.push(byte);
                    }
                },
                ScanState::BodyEscape => match byte {
                    b'\\' => self.finish(0x5c, &mut receive),
                    0x07 => {
                        let collecting = self.push(0x1b);
                        if collecting {
                            self.finish(0x07, &mut receive);
                        } else {
                            self.state = ScanState::Ground;
                        }
                    }
                    0x1b => {
                        self.push(0x1b);
                        if matches!(self.state, ScanState::Body) {
                            self.state = ScanState::BodyEscape;
                        }
                    }
                    _ => {
                        if self.push(0x1b) {
                            self.push(byte);
                        }
                    }
                },
                ScanState::IgnoringString => {
                    if byte == 0x1b {
                        self.state = ScanState::IgnoringStringEscape;
                    }
                }
                ScanState::IgnoringStringEscape => {
                    if byte == b'\\' {
                        self.state = ScanState::Ground;
                    } else if byte != 0x1b {
                        self.state = ScanState::IgnoringString;
                    }
                }
                ScanState::Discarding => {
                    if byte == 0x07 {
                        self.state = ScanState::Ground;
                    } else if byte == 0x1b {
                        self.state = ScanState::DiscardingEscape;
                    }
                }
                ScanState::DiscardingEscape => {
                    if byte == b'\\' {
                        self.state = ScanState::Ground;
                    } else if byte != 0x1b {
                        self.state = ScanState::Discarding;
                    }
                }
            }
        }
    }

    /// 因超出载荷上限被丢弃的序列条数。
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// 追加一个正文字节；返回 `true` 表示序列仍在正常收集。
    fn push(&mut self, byte: u8) -> bool {
        self.body.push(byte);
        if self.body.len() > self.max_body_bytes {
            self.body.clear();
            self.state = ScanState::Discarding;
            self.dropped = self.dropped.saturating_add(1);
            false
        } else {
            self.state = ScanState::Body;
            true
        }
    }

    fn finish(&mut self, terminator: u8, receive: &mut impl FnMut(OscCommand)) {
        let command = self.parse(terminator);
        self.body.clear();
        self.state = ScanState::Ground;
        if let Some(command) = command {
            receive(command);
        }
    }

    /// 用 libghostty-vt 校验正文并取出命令号与载荷。
    fn parse(&mut self, terminator: u8) -> Option<OscCommand> {
        let body = std::mem::take(&mut self.body);
        unsafe {
            ffi::ghostty_osc_reset(self.parser);
            for &byte in &body {
                ffi::ghostty_osc_next(self.parser, byte);
            }
            let command = ffi::ghostty_osc_end(self.parser, terminator);
            let kind = ffi::ghostty_osc_command_type(command);
            ffi::ghostty_osc_reset(self.parser);
            if kind == ffi::OSC_COMMAND_INVALID {
                return None;
            }
        }
        let separator = body.iter().position(|&byte| byte == b';')?;
        if separator == 0 {
            return None;
        }
        Some(OscCommand {
            command: String::from_utf8_lossy(&body[..separator]).into_owned(),
            payload: String::from_utf8_lossy(&body[separator + 1..]).into_owned(),
        })
    }
}

impl Drop for OscScanner {
    fn drop(&mut self) {
        unsafe { ffi::ghostty_osc_free(self.parser) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(scanner: &mut OscScanner, bytes: &[u8]) -> Vec<OscCommand> {
        let mut out = Vec::new();
        scanner.feed(bytes, |command| out.push(command));
        out
    }

    #[test]
    fn reassembles_a_sequence_split_across_feeds() {
        let mut scanner = OscScanner::new().expect("parser");
        assert!(collect(&mut scanner, b"\x1b]2;hel").is_empty());
        let commands = collect(&mut scanner, b"lo\x07");
        assert_eq!(
            commands,
            vec![OscCommand {
                command: "2".into(),
                payload: "hello".into(),
            }]
        );
    }

    #[test]
    fn string_terminator_split_across_feeds_completes_the_sequence() {
        let mut scanner = OscScanner::new().expect("parser");
        collect(&mut scanner, b"\x1b]0;title\x1b");
        let commands = collect(&mut scanner, b"\\");
        assert_eq!(
            commands,
            vec![OscCommand {
                command: "0".into(),
                payload: "title".into(),
            }]
        );
    }

    #[test]
    fn cancelled_and_non_osc_input_is_not_reported() {
        let mut scanner = OscScanner::new().expect("parser");
        assert!(collect(&mut scanner, b"\x1bPpayload\x1b\\").is_empty());
        assert!(collect(&mut scanner, b"plain text").is_empty());
    }
}
