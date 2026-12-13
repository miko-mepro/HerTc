//! 自定义命令在聚焦 pane 所属机器与 cwd 执行。

use std::collections::BTreeMap;
use std::time::Duration;

use crate::config::{CommandEntry, CommandKind};
use crate::git::probe::machine_of;
use hertc_engine::terminal::Terminals;

/// 一次 `shell` 命令的执行期限。
pub const SHELL_TIMEOUT: Duration = Duration::from_secs(600);

/// 命令执行的输入：命令定义与它要落的机器与目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// 命令整行。
    pub line: String,
    /// 机器；本机为 `None`。
    pub machine: Option<String>,
    /// 工作目录。
    pub cwd: Option<String>,
    /// 发起时的 space、tab、pane 与 cwd。
    pub env: BTreeMap<String, String>,
}

/// 命令执行的失败原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// 类型在 TUI 侧还没有运行能力。
    Unsupported {
        /// 配置里的类型名。
        kind: &'static str,
        /// 缺失的能力。
        missing: &'static str,
    },
    /// 命令为空。
    Empty,
    /// 没有聚焦 pane，取不到机器与 cwd。
    NoPane,
    /// 目标机器没有提供 `machine.exec`。
    ExecUnavailable(String),
    /// 执行失败：非零退出、超时或连接失败。
    Exec(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unsupported { kind, missing } => {
                write!(f, "{kind} 命令尚不可用：缺少 {missing}")
            }
            Error::Empty => f.write_str("命令为空"),
            Error::NoPane => f.write_str("没有聚焦 pane，取不到执行机器与 cwd"),
            Error::ExecUnavailable(reason) => write!(f, "{reason}"),
            Error::Exec(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for Error {}

/// 命令能否由本模块执行；不能时返回缺失的能力。
pub fn support(entry: &CommandEntry) -> Result<CommandKind, Error> {
    if entry.command.trim().is_empty() {
        return Err(Error::Empty);
    }
    match entry.kind {
        CommandKind::Shell | CommandKind::Pane | CommandKind::Popup => Ok(entry.kind),
        CommandKind::PluginAction => Err(Error::Unsupported {
            kind: CommandKind::PluginAction.as_str(),
            missing: "plugin 宿主",
        }),
    }
}

/// 执行 `shell`：在目标机器上用它的 shell 跑整行命令，返回标准输出。
pub async fn run_shell(terminals: &Terminals<'_>, target: Target) -> Result<String, Error> {
    if target.line.trim().is_empty() {
        return Err(Error::Empty);
    }
    if let Some(reason) = terminals.exec_unavailable() {
        return Err(Error::ExecUnavailable(reason));
    }
    let result = terminals
        .exec(
            &target.line,
            target.cwd.as_deref(),
            target.env,
            target.machine.as_deref(),
            SHELL_TIMEOUT,
        )
        .await;
    match result {
        Ok(exec) => {
            if exec.timed_out {
                return Err(Error::Exec("命令超时".to_string()));
            }
            if exec.code == Some(0) {
                return Ok(String::from_utf8_lossy(&exec.stdout).into_owned());
            }
            let detail = String::from_utf8_lossy(&exec.stderr).trim().to_string();
            Err(Error::Exec(if detail.is_empty() {
                match (exec.code, exec.signal) {
                    (Some(code), _) => format!("退出码 {code}"),
                    (None, Some(signal)) => format!("命令被信号 {signal} 终止"),
                    (None, None) => "命令未给出退出码".to_string(),
                }
            } else {
                detail
            }))
        }
        Err(error) => Err(Error::Exec(error.to_string())),
    }
}

/// 终端地址里的机器前缀；本机为 `None`。
pub fn machine_of_terminal(terminal: &str) -> Option<String> {
    machine_of(terminal).map(|(machine, _)| machine.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: CommandKind) -> CommandEntry {
        CommandEntry {
            key: "prefix+g".to_string(),
            command: "echo hi".to_string(),
            kind,
            description: None,
            width: None,
            height: None,
        }
    }

    #[test]
    fn plugin_action_reports_its_missing_capability() {
        let plugin = support(&entry(CommandKind::PluginAction)).unwrap_err();
        assert_eq!(
            plugin,
            Error::Unsupported {
                kind: "plugin_action",
                missing: "plugin 宿主",
            }
        );
        assert!(plugin.to_string().contains("plugin 宿主"));
    }

    #[test]
    fn shell_pane_and_popup_are_supported() {
        assert_eq!(support(&entry(CommandKind::Shell)), Ok(CommandKind::Shell));
        assert_eq!(support(&entry(CommandKind::Pane)), Ok(CommandKind::Pane));
        assert_eq!(support(&entry(CommandKind::Popup)), Ok(CommandKind::Popup));
    }

    #[test]
    fn empty_commands_are_rejected() {
        let mut blank = entry(CommandKind::Shell);
        blank.command = "   ".to_string();
        assert_eq!(support(&blank), Err(Error::Empty));
    }

    #[test]
    fn machine_prefix_is_split_off_the_terminal_address() {
        assert_eq!(machine_of_terminal("t7"), None);
        assert_eq!(machine_of_terminal("box/t7"), Some("box".to_string()));
    }
}
