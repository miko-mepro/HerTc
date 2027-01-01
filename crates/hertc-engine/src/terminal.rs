//! 终端 RPC 封装。

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::time::Duration;

use base64::Engine as _;
use hc_proto::client::{CallError, Client};
use hc_proto::machine::MachineView;
use hc_proto::terminal::{
    ListParams, ListResult, ReadParams, ReadResult, RunParams, RunResult, Terminal, TerminalParams,
};

/// `machine.exec` 的结果：输出已按 base64 解码，退出码、信号与截断标记原样保留。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecResult {
    /// 程序写到 stdout 的字节；core 保留前 8 MB。
    pub stdout: Vec<u8>,
    /// 程序写到 stderr 的字节；core 保留前 1 MB。
    pub stderr: Vec<u8>,
    /// 退出码；被信号结束时为 `None`。
    pub code: Option<i32>,
    /// 结束它的信号。
    pub signal: Option<i32>,
    /// 到时间被结束：输出是已经写出的部分。
    pub timed_out: bool,
    /// 输出超过保留上限。
    pub truncated: bool,
    /// 运行时长，毫秒。
    pub ms: u64,
}

/// `machine.exec` 调用失败。
#[derive(Debug)]
pub enum ExecError {
    /// 调用本身失败：连接断开、超时、core 不提供该方法。
    Call(CallError),
    /// 本机未安装所需的 shell。
    MissingShell,
    /// 回复里的输出不是 base64。
    Base64(&'static str),
}

impl std::fmt::Display for ExecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExecError::MissingShell => f.write_str("找不到 sh.exe，请安装 Git for Windows"),
            ExecError::Call(error) => write!(f, "{error}"),
            ExecError::Base64(field) => write!(f, "machine.exec 的 {field} 不是 base64"),
        }
    }
}

impl std::error::Error for ExecError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ExecError::Call(error) => Some(error),
            ExecError::MissingShell | ExecError::Base64(_) => None,
        }
    }
}

/// 终端相关方法，全部走同一条 framed 连接。
pub struct Terminals<'a> {
    client: Cow<'a, Client>,
}

impl Terminals<'static> {
    pub fn owned(client: Client) -> Self {
        Self { client: Cow::Owned(client) }
    }
}

impl<'a> Terminals<'a> {
    pub fn new(client: &'a Client) -> Self {
        Self { client: Cow::Borrowed(client) }
    }

    /// `all` 为真时包含已结束的终端。
    pub async fn list(&self, all: bool) -> Result<ListResult, CallError> {
        let params = ListParams {
            all,
            labels: BTreeMap::new(),
        };
        self.client.terminal_list(params).await
    }

    /// 读取 core 登记的 machine 身份与连接状态。
    pub async fn machines(&self) -> Result<Vec<MachineView>, CallError> {
        self.client.machine_list().await.map(|result| result.machines)
    }

    /// 读取一个终端的记录。
    pub async fn get(&self, terminal: &str) -> Result<Terminal, CallError> {
        let params = TerminalParams {
            terminal: terminal.to_owned(),
            caller: None,
        };
        self.client.terminal_get(params).await
    }

    /// 按给定参数启动一个新终端。
    pub async fn run(&self, params: RunParams) -> Result<RunResult, CallError> {
        self.client.terminal_run(params).await
    }

    /// 读取屏幕及其上方 `lines` 行历史。
    pub async fn read(&self, terminal: &str, lines: u64) -> Result<ReadResult, CallError> {
        let params = ReadParams {
            terminal: terminal.to_owned(),
            lines,
            caller: None,
        };
        self.client.terminal_read(params).await
    }

    /// 粘贴文本并提交。
    pub async fn send(&self, terminal: &str, text: &str) -> Result<(), CallError> {
        self.client
            .call(
                "terminal.send",
                Some(serde_json::json!({ "terminal": terminal, "text": text })),
            )
            .await?;
        Ok(())
    }

    /// 按键名：enter、esc、tab、ctrl+c、a……
    pub async fn keys(&self, terminal: &str, keys: &[&str]) -> Result<(), CallError> {
        self.client
            .call(
                "terminal.keys",
                Some(serde_json::json!({ "terminal": terminal, "keys": keys })),
            )
            .await?;
        Ok(())
    }

    /// 结束终端的程序并返回其记录。
    pub async fn kill(&self, terminal: &str) -> Result<Terminal, CallError> {
        let params = TerminalParams {
            terminal: terminal.to_owned(),
            caller: None,
        };
        self.client.terminal_kill(params).await
    }

    /// 设置标签；空值由 core 删除同名键。
    pub async fn label(
        &self,
        terminal: &str,
        labels: BTreeMap<String, String>,
    ) -> Result<(), CallError> {
        self.client
            .call(
                "terminal.label",
                Some(serde_json::json!({ "terminal": terminal, "labels": labels })),
            )
            .await?;
        Ok(())
    }

    /// core 不提供 `machine.exec` 时的原因；提供则是 `None`。
    pub fn exec_unavailable(&self) -> Option<String> {
        self.client.explain_unavailable("machine.exec")
    }

    /// 内置脚本使用 POSIX shell。Windows 的 machine.exec line 默认由 cmd.exe 执行。
    pub async fn exec_sh(
        &self,
        line: &str,
        cwd: Option<&str>,
        env: BTreeMap<String, String>,
        on: Option<&str>,
        timeout: Duration,
    ) -> Result<ExecResult, ExecError> {
        #[cfg(windows)]
        if self.client.is_local() && on.is_none() {
            let shell = git_shell().ok_or(ExecError::MissingShell)?;
            return self.run_exec(serde_json::json!({
                "argv": [shell, "-c", line],
                "cwd": cwd,
                "env": env,
                "timeout": timeout.as_secs_f64(),
            })).await;
        }
        self.exec(line, cwd, env, on, timeout).await
    }

    /// 一次 `machine.exec`：`line` 由目标机器的 shell 执行，`on` 指定另一台机器。
    pub async fn exec(
        &self,
        line: &str,
        cwd: Option<&str>,
        env: BTreeMap<String, String>,
        on: Option<&str>,
        timeout: Duration,
    ) -> Result<ExecResult, ExecError> {
        self.run_exec(serde_json::json!({
            "line": line,
            "cwd": cwd,
            "env": env,
            "on": on,
            "timeout": timeout.as_secs_f64(),
        })).await
    }

    async fn run_exec(&self, params: serde_json::Value) -> Result<ExecResult, ExecError> {
        let value = self
            .client
            .call("machine.exec", Some(params))
            .await
            .map_err(ExecError::Call)?;
        let number = |key: &str| value.get(key).and_then(serde_json::Value::as_i64);
        let flag = |key: &str| value.get(key).and_then(serde_json::Value::as_bool).unwrap_or(false);
        Ok(ExecResult {
            stdout: decode_output(&value, "stdout")?,
            stderr: decode_output(&value, "stderr")?,
            code: number("code").map(|code| code as i32),
            signal: number("signal").map(|signal| signal as i32),
            timed_out: flag("timed_out"),
            truncated: flag("truncated"),
            ms: number("ms").unwrap_or(0).max(0) as u64,
        })
    }
}

// Git for Windows 通常仅把 Git\cmd 加入 Path。bin\sh.exe 会为子进程设置工具路径。
#[cfg(windows)]
fn git_shell() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs = || std::env::split_paths(&path).filter(|dir| dir.is_absolute());
    for dir in dirs() {
        if dir.file_name().is_some_and(|name| name.eq_ignore_ascii_case(std::ffi::OsStr::new("cmd")))
            && dir.join("git.exe").is_file()
            && let Some(root) = dir.parent()
        {
            let shell = root.join(r"bin\sh.exe");
            if shell.is_file() {
                return Some(shell);
            }
        }
    }
    for (name, suffix) in [
        ("ProgramFiles", r"Git\bin\sh.exe"),
        ("LOCALAPPDATA", r"Programs\Git\bin\sh.exe"),
    ] {
        if let Some(root) = std::env::var_os(name) {
            let shell = PathBuf::from(root).join(suffix);
            if shell.is_absolute() && shell.is_file() {
                return Some(shell);
            }
        }
    }
    dirs().map(|dir| dir.join("sh.exe")).find(|path| path.is_file())
}

fn decode_output(value: &serde_json::Value, field: &'static str) -> Result<Vec<u8>, ExecError> {
    let text = value
        .get(field)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|_| ExecError::Base64(field))
}
