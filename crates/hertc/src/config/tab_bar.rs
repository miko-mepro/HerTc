//! `ui.tab_bar_right`：右侧条目的配置形状、缺省值与校验。
//!
//! 条目与上游 `herdr/src/config/tab_bar.rs` 的 `TabBarRightEntryConfig` 同名同形，
//! 校验口径沿用 `tab_bar_right_diagnostics`：超出的条目与无效条目不显示，原因
//! 逐条报出，其余条目继续生效。

use super::{Diagnostic, line_of};

/// 右侧条目最多几条；超出的条目不显示。
pub const MAX_TAB_BAR_RIGHT_ENTRIES: usize = 16;
/// `command` 省略 `interval_seconds` 时的周期（秒）。
pub const DEFAULT_COMMAND_INTERVAL_SECONDS: u64 = 5;
/// `command` 省略 `timeout_seconds` 时的期限（秒）。
pub const DEFAULT_COMMAND_TIMEOUT_SECONDS: u64 = 2;
/// `interval_seconds` 的合法上限（秒）。
pub const MAX_COMMAND_INTERVAL_SECONDS: u64 = 31_536_000;
/// `timeout_seconds` 的配置上限（秒）；实际执行仍受目标 core 的 `machine.exec` 上限约束。
pub const MAX_COMMAND_TIMEOUT_SECONDS: u64 = 3_600;
/// `datetime` 省略 `format` 时的 strftime 格式。
pub const DEFAULT_DATETIME_FORMAT: &str = "%H:%M";
/// `ui.tab_bar_right_separator` 的缺省值。
pub const DEFAULT_SEPARATOR: &str = " ";

/// `ui.tab_bar_right` 的一条条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabBarRightEntry {
    /// 当前 tab 实际 zoom 时显示 `ZOOM`。
    Zoom,
    /// 连接的 core 提供的 OS hostname。
    Hostname,
    /// 按 strftime 格式显示的本地时间，每秒刷新。
    Datetime {
        /// strftime 格式串。
        format: String,
    },
    /// 固定文本。
    Text {
        /// 文本内容。
        text: String,
    },
    /// 按周期在目标 core 上执行的命令，显示净化后的 stdout 末行。
    Command {
        /// 交给目标机器 shell 的整行命令。
        command: String,
        /// 两次执行的间隔（秒）。
        interval_seconds: u64,
        /// 单次执行的期限（秒）。
        timeout_seconds: u64,
    },
}

impl TabBarRightEntry {
    /// 该条目是否通过校验；不通过时条目隐藏，原因由 [`diagnostics`] 报出。
    pub fn valid(&self) -> bool {
        match self {
            Self::Zoom | Self::Hostname => true,
            Self::Datetime { format } => parse_datetime_format(format).is_ok(),
            Self::Text { text } => sanitize_literal_text(text).is_some(),
            Self::Command {
                command,
                interval_seconds,
                timeout_seconds,
            } => {
                !command.trim().is_empty()
                    && (1..=MAX_COMMAND_INTERVAL_SECONDS).contains(interval_seconds)
                    && (1..=MAX_COMMAND_TIMEOUT_SECONDS).contains(timeout_seconds)
            }
        }
    }
}

/// 解析 `datetime` 的 strftime 格式，并按一个具体时刻试格式化一次。
///
/// 空串、无法解析的格式与不受支持的指示符都返回原因。
pub fn parse_datetime_format(
    value: &str,
) -> Result<time::format_description::OwnedFormatItem, String> {
    if value.is_empty() {
        return Err("datetime format is empty".into());
    }
    let format = time::format_description::parse_strftime_owned(value)
        .map_err(|error| format!("invalid datetime format: {error}"))?;
    time::PrimitiveDateTime::MIN
        .format(&format)
        .map_err(|error| format!("unsupported datetime format: {error}"))?;
    Ok(format)
}

/// 读 `ui.tab_bar_right`：条目表，最多 [`MAX_TAB_BAR_RIGHT_ENTRIES`] 条。
///
/// 缺省为空表；形状不对的条目按位置报出键名并跳过，其余条目照常进入 `out`。
pub fn read(
    text: &str,
    value: &toml::Value,
    out: &mut Vec<TabBarRightEntry>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_array() else {
        diagnostics.push(Diagnostic {
            key: "ui.tab_bar_right".to_string(),
            line: line_of(text, "tab_bar_right"),
            message: "must be an array of entries".to_string(),
        });
        return;
    };
    for (index, entry) in entries.iter().enumerate() {
        if let Some(entry) = read_entry(text, entry, index, diagnostics) {
            out.push(entry);
        }
    }
}

/// 条目的配置诊断：超出上限与无效条目逐条给出原因。
pub fn diagnostics(entries: &[TabBarRightEntry]) -> Vec<String> {
    let mut diagnostics = Vec::new();
    if entries.len() > MAX_TAB_BAR_RIGHT_ENTRIES {
        diagnostics.push(format!(
            "ui.tab_bar_right may contain at most {MAX_TAB_BAR_RIGHT_ENTRIES} entries; ignoring extras"
        ));
    }

    for (index, entry) in entries.iter().enumerate().take(MAX_TAB_BAR_RIGHT_ENTRIES) {
        match entry {
            TabBarRightEntry::Datetime { format } => {
                if format.is_empty() {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] datetime format is empty; hiding entry"
                    ));
                } else if let Err(error) = parse_datetime_format(format) {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] has {error}; hiding entry"
                    ));
                }
            }
            TabBarRightEntry::Text { text } => {
                if sanitize_literal_text(text).is_none() {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] text is empty; hiding entry"
                    ));
                }
            }
            TabBarRightEntry::Command {
                command,
                interval_seconds,
                timeout_seconds,
            } => {
                if command.trim().is_empty() {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] command is empty; hiding entry"
                    ));
                }
                if *interval_seconds == 0 {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] interval_seconds must be at least 1; hiding entry"
                    ));
                }
                if *interval_seconds > MAX_COMMAND_INTERVAL_SECONDS {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] interval_seconds may be at most {MAX_COMMAND_INTERVAL_SECONDS}; hiding entry"
                    ));
                }
                if *timeout_seconds == 0 {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] timeout_seconds must be at least 1; hiding entry"
                    ));
                }
                if *timeout_seconds > MAX_COMMAND_TIMEOUT_SECONDS {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] timeout_seconds may be at most {MAX_COMMAND_TIMEOUT_SECONDS}; hiding entry"
                    ));
                }
            }
            TabBarRightEntry::Zoom | TabBarRightEntry::Hostname => {}
        }
    }

    diagnostics
}

/// 读一条条目：按 `type` 分派，缺字段或类型不对时返回 `None` 并报原因。
fn read_entry(
    text: &str,
    value: &toml::Value,
    index: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<TabBarRightEntry> {
    let Some(table) = value.as_table() else {
        report(text, index, "must be a table", diagnostics);
        return None;
    };
    let Some(kind) = table.get("type").and_then(toml::Value::as_str) else {
        report(text, index, "missing string field type", diagnostics);
        return None;
    };
    match kind {
        "zoom" => Some(TabBarRightEntry::Zoom),
        "hostname" => Some(TabBarRightEntry::Hostname),
        "datetime" => {
            let format = match table.get("format") {
                None => DEFAULT_DATETIME_FORMAT.to_string(),
                Some(value) => match value.as_str() {
                    Some(format) => format.to_string(),
                    None => {
                        report(text, index, "datetime format must be a string", diagnostics);
                        return None;
                    }
                },
            };
            Some(TabBarRightEntry::Datetime { format })
        }
        "text" => {
            let Some(value) = table.get("text").and_then(toml::Value::as_str) else {
                report(text, index, "missing string field text", diagnostics);
                return None;
            };
            Some(TabBarRightEntry::Text {
                text: value.to_string(),
            })
        }
        "command" => {
            let Some(command) = table.get("command").and_then(toml::Value::as_str) else {
                report(text, index, "missing string field command", diagnostics);
                return None;
            };
            let interval_seconds = read_seconds(
                text,
                table,
                "interval_seconds",
                DEFAULT_COMMAND_INTERVAL_SECONDS,
                index,
                diagnostics,
            )?;
            let timeout_seconds = read_seconds(
                text,
                table,
                "timeout_seconds",
                DEFAULT_COMMAND_TIMEOUT_SECONDS,
                index,
                diagnostics,
            )?;
            Some(TabBarRightEntry::Command {
                command: command.to_string(),
                interval_seconds,
                timeout_seconds,
            })
        }
        other => {
            report(text, index, format!("unknown type «{other}»"), diagnostics);
            None
        }
    }
}

/// 读一个秒数字段：缺省时取 `default`，负值或非整数返回 `None`。
fn read_seconds(
    text: &str,
    table: &toml::Table,
    field: &str,
    default: u64,
    index: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<u64> {
    let Some(value) = table.get(field) else {
        return Some(default);
    };
    match value
        .as_integer()
        .and_then(|number| u64::try_from(number).ok())
    {
        Some(number) => Some(number),
        None => {
            report(
                text,
                index,
                format!("{field} must be a non-negative integer"),
                diagnostics,
            );
            None
        }
    }
}

/// 按条目下标报一条配置诊断。
fn report(text: &str, index: usize, message: impl Into<String>, diagnostics: &mut Vec<Diagnostic>) {
    diagnostics.push(Diagnostic {
        key: "ui.tab_bar_right".to_string(),
        line: line_of(text, "tab_bar_right"),
        message: format!("[{index}] {}", message.into()),
    });
}

/// 去掉控制字符；结果为空时按无效处理。
fn sanitize_literal_text(value: &str) -> Option<String> {
    let value: String = value
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    (!value.is_empty()).then_some(value)
}
