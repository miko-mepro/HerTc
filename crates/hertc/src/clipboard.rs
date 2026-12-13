//! 宿主剪贴板读取、写出选路与 pane 的 OSC 52 写请求。
//!
//! 选路由 [`plan`] 完成，只描述一次写出的意图；真正写标准输出的时机由调用方
//! 在帧末统一安排。平台工具由 [`execute`] 跑，OSC 52 由调用方直接写出。

pub mod image;

use std::io::Write;
use std::process::{Command as ProcessCommand, Stdio};
use std::time::Duration;

use base64::Engine as _;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::time::{Instant, timeout_at};

/// 决定通道所需的环境事实，便于检查程序注入。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClipboardEnv {
    pub ssh_connection: bool,
    pub ssh_tty: bool,
    pub vscode_ipc_hook: bool,
    pub wsl: bool,
}

/// 平台剪贴板工具，按尝试顺序排列。
const PLATFORM_TOOLS: [&str; 3] = ["wl-copy", "xclip", "pbcopy"];

/// 读进程环境；只读这几个变量。
pub fn env_from_process() -> ClipboardEnv {
    ClipboardEnv {
        ssh_connection: env_present("SSH_CONNECTION"),
        ssh_tty: env_present("SSH_TTY"),
        vscode_ipc_hook: env_present("VSCODE_IPC_HOOK_CLI"),
        wsl: env_present("WSL_DISTRO_NAME") || proc_version_mentions_wsl(),
    }
}

fn env_present(name: &str) -> bool {
    std::env::var_os(name).is_some()
}

fn proc_version_mentions_wsl() -> bool {
    std::fs::read_to_string("/proc/version")
        .map(|text| text.to_ascii_lowercase().contains("microsoft"))
        .unwrap_or(false)
}

/// 从宿主会话读取 UTF-8 文本。多个平台通道共用读取时限。
pub async fn read_text() -> Result<String, String> {
    const TIMEOUT: Duration = Duration::from_secs(5);
    const LIMIT: u64 = 1024 * 1024;

    let mut commands: Vec<(&str, &[&str])> = Vec::new();
    if cfg!(target_os = "macos") {
        commands.push(("pbpaste", &[]));
    }
    if cfg!(target_os = "linux") {
        if env_present("WAYLAND_DISPLAY") {
            commands.push(("wl-paste", &["--type", "text/plain;charset=utf-8"]));
            commands.push(("wl-paste", &["--type", "text/plain"]));
        }
        if env_present("DISPLAY") {
            commands.push(("xclip", &["-selection", "clipboard", "-out"]));
            commands.push(("xsel", &["--clipboard", "--output"]));
        }
    }
    let deadline = Instant::now() + TIMEOUT;
    let mut failures = Vec::new();
    for (program, args) in commands {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let result = timeout_at(deadline, async {
            let mut child = command.spawn().map_err(|error| error.to_string())?;
            let stdout = child.stdout.take().expect("剪贴板命令已配置输出管道");
            let mut bytes = Vec::new();
            stdout
                .take(LIMIT + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|error| error.to_string())?;
            if bytes.len() as u64 > LIMIT {
                return Err("文本超过 1 MiB".to_string());
            }
            let status = child.wait().await.map_err(|error| error.to_string())?;
            if !status.success() {
                return Err(format!("退出状态 {status}"));
            }
            if bytes.is_empty() {
                return Err("没有可读文本".to_string());
            }
            String::from_utf8(bytes).map_err(|_| "文本不是 UTF-8".to_string())
        })
        .await;
        match result {
            Ok(Ok(text)) => return Ok(text),
            Ok(Err(reason)) => failures.push(format!("{program}：{reason}")),
            Err(_) => return Err(format!("{program} 读取超时")),
        }
    }
    if failures.is_empty() {
        Err("宿主会话没有可用的文本剪贴板通道".into())
    } else {
        Err(failures.join("。"))
    }
}

/// 一次写出要做什么。`Osc52` 只携带要写出的字节，由调用方在帧末写进标准输出；
/// `Command` 由 [`execute`] 跑。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WritePlan {
    Osc52(Vec<u8>),
    Command(&'static str),
}

/// 选择通道：`env` 是 SSH / VS Code / WSL 之一时只用 OSC 52；否则按
/// `wl-copy`、`xclip`、`pbcopy` 的顺序找，`has_tool` 回答某个命令是否可用。
pub fn plan(text: &str, env: ClipboardEnv, has_tool: impl Fn(&str) -> bool) -> WritePlan {
    if env.ssh_connection || env.ssh_tty || env.vscode_ipc_hook || env.wsl {
        return WritePlan::Osc52(osc52_sequence(text));
    }
    for program in PLATFORM_TOOLS {
        if has_tool(program) {
            return WritePlan::Command(program);
        }
    }
    WritePlan::Osc52(osc52_sequence(text))
}

/// 执行 `Command` 通道：把 `text` 写进该命令的标准输入。
/// `Osc52` 不走这里，直接返回 `Ok(())`。
pub fn execute(plan: &WritePlan, text: &str) -> Result<(), String> {
    let WritePlan::Command(program) = plan else {
        return Ok(());
    };
    let program = *program;
    let mut command = ProcessCommand::new(program);
    match program {
        "wl-copy" => {
            command.args(["--type", "text/plain;charset=utf-8"]);
        }
        "xclip" => {
            command.args(["-selection", "clipboard"]);
        }
        _ => {}
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = command
        .spawn()
        .map_err(|error| format!("无法启动 {program}: {error}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| format!("{program} 没有标准输入管道"))?;
    let write_result = stdin.write_all(text.as_bytes());
    drop(stdin);
    if let Err(error) = write_result {
        let _ = child.wait();
        return Err(format!("向 {program} 写入失败: {error}"));
    }

    let output = child
        .wait_with_output()
        .map_err(|error| format!("等待 {program} 失败: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr.trim();
        if reason.is_empty() {
            return Err(format!("{program} 以 {} 退出", output.status));
        }
        return Err(format!("{program} 以 {} 退出: {reason}", output.status));
    }
    Ok(())
}

/// OSC 52 序列：`ESC ] 52 ; c ; <base64> BEL`。
pub fn osc52_sequence(text: &str) -> Vec<u8> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    let mut sequence = Vec::with_capacity(7 + encoded.len() + 1);
    sequence.extend_from_slice(b"\x1b]52;c;");
    sequence.extend_from_slice(encoded.as_bytes());
    sequence.push(0x07);
    sequence
}

/// pane 里程序发出的 OSC 52 该怎么处理。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneClipboard {
    /// 不写：查询形态（载荷为 `?`）或与 TUI 无关的选择目标。
    Ignore,
    /// 解码成功的文本。
    Copy(String),
    /// 载荷不是合法 base64 或不是 UTF-8；调用方在状态行报原因。
    Invalid,
}

/// 解析一条 OSC 命令：`command` 是命令号文本（`"52"`），`payload` 是首个
/// 分号之后的内容（`c;aGk=` 这样的形式）。
pub fn pane_osc52(command: &str, payload: &str) -> PaneClipboard {
    if command != "52" {
        return PaneClipboard::Ignore;
    }
    let Some((_selection, data)) = payload.split_once(';') else {
        return PaneClipboard::Invalid;
    };
    if data == "?" {
        return PaneClipboard::Ignore;
    }
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
        return PaneClipboard::Invalid;
    };
    match String::from_utf8(bytes) {
        Ok(text) => PaneClipboard::Copy(text),
        Err(_) => PaneClipboard::Invalid,
    }
}

/// 复制成功的状态行文案。
pub const OK_MESSAGE: &str = "copied to clipboard";
