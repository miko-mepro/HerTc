//! tab bar 右侧条目的运行时状态：活动 endpoint 的 `datetime` 刷新与 `command` 调度。
//!
//! 条目顺序、上限与校验属于配置（[`crate::config::tab_bar`]）；这里只维护每条
//! 条目当前的显示文本与下一期限。命令本身在目标 core 上执行，结果带着配置代次
//! 与条目下标回到主循环，再交给 [`TabBarStatus::finished`]。

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::config::tab_bar::{
    self, DEFAULT_SEPARATOR, MAX_TAB_BAR_RIGHT_ENTRIES, TabBarRightEntry,
};

/// `datetime` 的刷新周期。
const DATETIME_REFRESH_INTERVAL: Duration = Duration::from_secs(1);
/// 一条条目最多显示的字符数。
const MAX_STATUS_TEXT_CHARS: usize = 80;

/// 右侧段里一段可见文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabBarSegment {
    /// 显示文本。
    pub text: String,
    /// 是否用强调样式（`ZOOM`）。
    pub accent: bool,
}

/// 渲染右侧段所需的当前事实。
#[derive(Debug, Clone, Copy)]
pub struct TabBarContext<'a> {
    /// 当前 tab 是否实际 zoom。
    pub zoomed: bool,
    /// 活动 endpoint 的 OS hostname，查询失败时为空。
    pub hostname: &'a str,
}

/// 一次待执行的命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabBarCommandRequest {
    /// 派发时的配置代次。
    pub generation: u64,
    /// 条目在 `ui.tab_bar_right` 里的下标。
    pub index: usize,
    /// 交给目标机器 shell 的整行命令。
    pub command: String,
    /// 单次执行的期限。
    pub timeout: Duration,
    /// 兼容环境变量。
    pub env: BTreeMap<String, String>,
    /// 执行目录；由调度方按焦点 pane 的位置给出。
    pub cwd: Option<String>,
    /// 执行所在的机器；本机为 `None`。
    pub on: Option<String>,
}

/// 一条命令结束后的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabBarCommandOutcome {
    /// 条目文本是否变化。
    pub changed: bool,
    /// 需要写进状态行的原因：失败、超时或输出截断。
    pub report: Option<String>,
}

/// 一条 `datetime` 条目的刷新参数。
struct DatetimeRuntime {
    /// 条目在生效条目里的下标。
    index: usize,
    /// 已解析的 strftime 格式。
    format: time::format_description::OwnedFormatItem,
}

/// 一条 `command` 条目的调度参数。
struct CommandRuntime {
    /// 条目在生效条目里的下标。
    index: usize,
    /// 交给目标机器 shell 的整行命令。
    command: String,
    /// 两次执行的间隔。
    interval: Duration,
    /// 单次执行的期限。
    timeout: Duration,
    /// 下一次可以启动的时刻。
    next_run_at: Instant,
    /// 是否已有在途执行；在途期间不再启动下一次。
    in_flight: bool,
}

/// 右侧条目的运行时状态。
pub struct TabBarStatus {
    /// 生效的条目，已截到上限并去掉无效条目。
    entries: Vec<TabBarRightEntry>,
    /// 条目之间的分隔符。
    separator: String,
    /// 与 `entries` 一一对应的当前文本；`None` 表示该条目不显示。
    texts: Vec<Option<String>>,
    /// 配置代次：重载后自增，旧结果据此失效。
    generation: u64,
    /// `datetime` 条目的刷新参数。
    datetimes: Vec<DatetimeRuntime>,
    /// `datetime` 的下一个刷新点。
    next_datetime_refresh: Option<Instant>,
    /// 最近一次时间查询错误，同一原因只报告一次。
    datetime_error: Option<String>,
    /// `command` 条目的调度参数。
    commands: Vec<CommandRuntime>,
}

impl Default for TabBarStatus {
    fn default() -> Self {
        Self::new()
    }
}

impl TabBarStatus {
    /// 空配置。
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            separator: DEFAULT_SEPARATOR.to_string(),
            texts: Vec::new(),
            generation: 0,
            datetimes: Vec::new(),
            next_datetime_refresh: None,
            datetime_error: None,
            commands: Vec::new(),
        }
    }

    /// 应用一份新配置；返回需要写进状态行的诊断。
    ///
    /// 前置条件：`entries` 是 `ui.tab_bar_right` 的原样读取结果。
    pub fn configure(
        &mut self,
        entries: &[TabBarRightEntry],
        separator: &str,
        now: Instant,
    ) -> Vec<String> {
        self.generation = self.generation.wrapping_add(1);
        self.entries.clear();
        self.texts.clear();
        self.datetimes.clear();
        self.commands.clear();
        self.datetime_error = None;
        self.next_datetime_refresh = None;
        self.separator = sanitize_separator(separator);

        for entry in entries.iter().take(MAX_TAB_BAR_RIGHT_ENTRIES) {
            if !entry.valid() {
                continue;
            }
            let index = self.entries.len();
            match entry {
                TabBarRightEntry::Zoom | TabBarRightEntry::Hostname => {
                    self.entries.push(entry.clone());
                    self.texts.push(None);
                }
                TabBarRightEntry::Datetime { format } => {
                    let Ok(format) = tab_bar::parse_datetime_format(format) else {
                        continue;
                    };
                    self.entries.push(entry.clone());
                    self.texts.push(None);
                    self.datetimes.push(DatetimeRuntime { index, format });
                }
                TabBarRightEntry::Text { text } => {
                    let value = sanitize_literal_text(text);
                    self.entries.push(entry.clone());
                    self.texts.push(value);
                }
                TabBarRightEntry::Command {
                    command,
                    interval_seconds,
                    timeout_seconds,
                } => {
                    self.entries.push(entry.clone());
                    self.texts.push(None);
                    self.commands.push(CommandRuntime {
                        index,
                        command: command.clone(),
                        interval: Duration::from_secs(*interval_seconds),
                        timeout: Duration::from_secs(*timeout_seconds),
                        next_run_at: now,
                        in_flight: false,
                    });
                }
            }
        }

        self.next_datetime_refresh = (!self.datetimes.is_empty()).then_some(now);
        tab_bar::diagnostics(entries)
    }

    /// 同一次配置的窗口标题与 tab bar 共用查询代次。
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn uses_hostname(&self) -> bool {
        self.entries.contains(&TabBarRightEntry::Hostname)
    }

    /// 条目之间的分隔符。
    pub fn separator(&self) -> &str {
        &self.separator
    }

    /// 本帧右侧段：按配置顺序给出可见文本。
    pub fn segments(&self, context: TabBarContext<'_>) -> Vec<TabBarSegment> {
        let mut segments = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            match entry {
                TabBarRightEntry::Zoom => {
                    if context.zoomed {
                        segments.push(TabBarSegment {
                            text: "ZOOM".to_string(),
                            accent: true,
                        });
                    }
                }
                TabBarRightEntry::Hostname => {
                    if let Some(text) = sanitize_status_text(context.hostname) {
                        segments.push(TabBarSegment {
                            text,
                            accent: false,
                        });
                    }
                }
                TabBarRightEntry::Datetime { .. }
                | TabBarRightEntry::Text { .. }
                | TabBarRightEntry::Command { .. } => {
                    if let Some(text) = &self.texts[index]
                        && !text.is_empty()
                    {
                        segments.push(TabBarSegment {
                            text: text.clone(),
                            accent: false,
                        });
                    }
                }
            }
        }
        segments
    }

    /// 每轮所有 datetime 共用活动 endpoint 的一次查询。
    pub fn due_datetime(&mut self, now: Instant) -> Option<u64> {
        if now < self.next_datetime_refresh? {
            return None;
        }
        self.next_datetime_refresh = None;
        Some(self.generation)
    }

    /// 按各条目的 strftime 格式显示目标机器同一时刻的本地日期和时间。
    pub fn datetime_finished(
        &mut self,
        generation: u64,
        result: Result<time::PrimitiveDateTime, String>,
        now: Instant,
    ) -> TabBarCommandOutcome {
        if generation != self.generation || self.datetimes.is_empty() || self.next_datetime_refresh.is_some() {
            return TabBarCommandOutcome { changed: false, report: None };
        }
        self.next_datetime_refresh = Some(now + DATETIME_REFRESH_INTERVAL);
        let changed = self.update_datetimes(result.as_ref().ok());
        let error = result.err();
        let report = error.as_ref().filter(|_| error != self.datetime_error)
            .map(|reason| format!("ui.tab_bar_right datetime：{reason}"));
        self.datetime_error = error;
        TabBarCommandOutcome { changed, report }
    }

    /// 离线时清空当前 endpoint 的时钟，重连时由 configure 重新调度。
    pub fn disconnect(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.next_datetime_refresh = None;
        self.update_datetimes(None);
    }

    fn update_datetimes(&mut self, datetime: Option<&time::PrimitiveDateTime>) -> bool {
        let mut changed = false;
        for runtime in &self.datetimes {
            let value = datetime.and_then(|dt| dt.format(&runtime.format).ok())
                .and_then(|text| sanitize_status_text(&text));
            let current = &mut self.texts[runtime.index];
            changed |= *current != value;
            *current = value;
        }
        changed
    }

    /// 下一期限：`datetime` 的刷新点与空闲命令的到期点取最早。
    pub fn next_deadline(&self) -> Option<Instant> {
        self.commands
            .iter()
            .filter(|runtime| !runtime.in_flight)
            .map(|runtime| runtime.next_run_at)
            .chain(self.next_datetime_refresh)
            .min()
    }

    /// 取走到期且没有在途执行的命令，并把它们的下一期限推到之后。
    pub fn due_commands(
        &mut self,
        now: Instant,
        env: BTreeMap<String, String>,
        cwd: Option<String>,
        on: Option<String>,
    ) -> Vec<TabBarCommandRequest> {
        let mut requests = Vec::new();
        for runtime in &mut self.commands {
            if runtime.in_flight || now < runtime.next_run_at {
                continue;
            }
            runtime.next_run_at = now.checked_add(runtime.interval).unwrap_or(now);
            runtime.in_flight = true;
            requests.push(TabBarCommandRequest {
                generation: self.generation,
                index: runtime.index,
                command: runtime.command.clone(),
                timeout: runtime.timeout,
                env: env.clone(),
                cwd: cwd.clone(),
                on: on.clone(),
            });
        }
        requests
    }

    /// 收一条命令结果；代次不符或该位置已无在途执行时忽略。
    pub fn finished(
        &mut self,
        generation: u64,
        index: usize,
        result: Result<Option<String>, String>,
    ) -> TabBarCommandOutcome {
        if generation != self.generation {
            return TabBarCommandOutcome {
                changed: false,
                report: None,
            };
        }
        let Some(runtime) = self
            .commands
            .iter_mut()
            .find(|runtime| runtime.index == index)
        else {
            return TabBarCommandOutcome {
                changed: false,
                report: None,
            };
        };
        if !runtime.in_flight {
            return TabBarCommandOutcome {
                changed: false,
                report: None,
            };
        }
        runtime.in_flight = false;

        match result {
            Ok(output) => {
                let changed = self
                    .texts
                    .get(index)
                    .is_some_and(|current| *current != output);
                if let Some(current) = self.texts.get_mut(index) {
                    *current = output;
                }
                TabBarCommandOutcome {
                    changed,
                    report: None,
                }
            }
            Err(reason) => {
                let changed = self
                    .texts
                    .get(index)
                    .is_some_and(|current| current.is_some());
                if let Some(current) = self.texts.get_mut(index) {
                    *current = None;
                }
                TabBarCommandOutcome {
                    changed,
                    report: Some(format!("ui.tab_bar_right[{index}] {reason}")),
                }
            }
        }
    }
}

/// 从命令的 stdout 取净化后的末行，最多 80 字符。
///
/// 先去掉终端控制序列，再取最后一行并去掉控制字符与零宽格式控制符；结果为空时
/// 返回 `None`。
pub fn command_output_text(stdout: &[u8]) -> Option<String> {
    let output = String::from_utf8_lossy(stdout);
    let output = strip_terminal_control_sequences(output.as_bytes());
    let output = String::from_utf8_lossy(&output);
    output.lines().next_back().and_then(sanitize_status_text)
}

/// 去掉控制字符；分隔符其余内容原样保留。
fn sanitize_separator(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .collect()
}

/// 去掉控制字符；结果为空时按无效处理。
fn sanitize_literal_text(value: &str) -> Option<String> {
    let value: String = value
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    (!value.is_empty()).then_some(value)
}

/// 去掉首尾空白与控制字符、零宽格式控制符，最多保留 80 字符。
fn sanitize_status_text(value: &str) -> Option<String> {
    let value: String = value
        .trim()
        .chars()
        .filter(|character| !character.is_control() && !is_unicode_format_control(*character))
        .take(MAX_STATUS_TEXT_CHARS)
        .collect();
    (!value.is_empty()).then_some(value)
}

/// Unicode 的格式控制符（方向控制、零宽字符、标签字符等）。
fn is_unicode_format_control(character: char) -> bool {
    matches!(
        character,
        '\u{00ad}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061c}'
            | '\u{06dd}'
            | '\u{070f}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08e2}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

/// 终端控制序列状态机的状态。
#[derive(Clone, Copy)]
enum ControlSequenceState {
    Text,
    Escape,
    EscapeIntermediate,
    Csi,
    Osc,
    StString,
}

/// 按状态机去掉 CSI、OSC、ST 与 ESC 中间字节等终端控制序列。
fn strip_terminal_control_sequences(value: &[u8]) -> Vec<u8> {
    use ControlSequenceState::*;

    let mut output = Vec::with_capacity(value.len());
    let mut state = Text;
    for &byte in value {
        state = match (state, byte) {
            (Text, b'\x1b') => Escape,
            (Text, _) => {
                output.push(byte);
                Text
            }
            (Escape, b'[') => Csi,
            (Escape, b']') => Osc,
            (Escape, b'P' | b'X' | b'^' | b'_') => StString,
            (Escape, 0x20..=0x2f) => EscapeIntermediate,
            (Escape, 0x30..=0x7e) => Text,
            (Escape, b'\x1b') => Escape,
            (Escape, b'\x18' | b'\x1a') => Text,
            (Escape, byte) if byte.is_ascii_control() => Escape,
            (Escape, _) => {
                output.push(byte);
                Text
            }
            (EscapeIntermediate, 0x20..=0x2f) => EscapeIntermediate,
            (EscapeIntermediate, 0x30..=0x7e) => Text,
            (EscapeIntermediate, b'\x1b') => Escape,
            (EscapeIntermediate, b'\x18' | b'\x1a') => Text,
            (EscapeIntermediate, byte) if byte.is_ascii_control() => EscapeIntermediate,
            (EscapeIntermediate, _) => {
                output.push(byte);
                Text
            }
            (Csi, 0x20..=0x3f) => Csi,
            (Csi, 0x40..=0x7e) => Text,
            (Csi, b'\x1b') => Escape,
            (Csi, b'\x18' | b'\x1a') => Text,
            (Csi, byte) if byte.is_ascii_control() => Csi,
            (Csi, _) => {
                output.push(byte);
                Text
            }
            (Osc, b'\x07') => Text,
            (Osc, b'\x1b') => Escape,
            (Osc, b'\x18' | b'\x1a') => Text,
            (Osc, _) => Osc,
            (StString, b'\x1b') => Escape,
            (StString, b'\x18' | b'\x1a') => Text,
            (StString, _) => StString,
        };
    }
    output
}
