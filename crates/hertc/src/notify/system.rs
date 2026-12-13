//! 桌面通知：按平台选择命令并执行。
//!
//! Linux 用 `notify-send`，没有桌面会话时按规则跳过；macOS 先试
//! `terminal-notifier`，再回落 `osascript`。

use std::process::{Command as ProcessCommand, Stdio};

/// 桌面通知所在的平台。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Linux。
    Linux,
    /// macOS。
    Macos,
}

/// 当前编译目标对应的平台。
pub fn current_platform() -> Platform {
    #[cfg(target_os = "macos")]
    {
        Platform::Macos
    }
    #[cfg(not(target_os = "macos"))]
    {
        Platform::Linux
    }
}

/// 需要尝试的命令行，按顺序；空表示该环境没有桌面通知通道。
/// `has_desktop` 表示 Linux 上存在 `DISPLAY` 或 `WAYLAND_DISPLAY`。
pub fn commands_for(
    platform: Platform,
    has_desktop: bool,
    title: &str,
    body: Option<&str>,
) -> Vec<(String, Vec<String>)> {
    match platform {
        Platform::Linux => {
            if !has_desktop {
                return Vec::new();
            }
            let mut args = vec![
                "--app-name".to_string(),
                "Herdr".to_string(),
                "--".to_string(),
                title.to_string(),
            ];
            if let Some(body) = body.filter(|body| !body.is_empty()) {
                args.push(body.to_string());
            }
            vec![("notify-send".to_string(), args)]
        }
        Platform::Macos => {
            let message = body.unwrap_or_default();
            let notifier = vec![
                "-title".to_string(),
                title.to_string(),
                "-message".to_string(),
                message.to_string(),
            ];
            let osascript = vec![
                "-e".to_string(),
                "on run argv".to_string(),
                "-e".to_string(),
                "display notification (item 2 of argv) with title (item 1 of argv)".to_string(),
                "-e".to_string(),
                "end run".to_string(),
                title.to_string(),
                message.to_string(),
            ];
            vec![
                ("terminal-notifier".to_string(), notifier),
                ("/usr/bin/osascript".to_string(), osascript),
            ]
        }
    }
}

/// 按当前平台与环境构造命令行。
pub fn commands(title: &str, body: Option<&str>) -> Vec<(String, Vec<String>)> {
    commands_for(current_platform(), desktop_available(), title, body)
}

/// 投递一次桌面通知；`Ok(false)` 表示按规则跳过（没有桌面会话或没有可用命令）。
pub fn emit(title: &str, body: Option<&str>) -> Result<bool, String> {
    emit_with(commands(title, body), run_command)
}

/// 按顺序执行命令行；`run` 执行一次并返回成功或失败原因。
/// 第一个成功的返回 `Ok(true)`，全部失败时汇总原因返回 `Err`。
pub fn emit_with(
    commands: Vec<(String, Vec<String>)>,
    mut run: impl FnMut(&str, &[String]) -> Result<(), String>,
) -> Result<bool, String> {
    if commands.is_empty() {
        return Ok(false);
    }
    let mut errors = Vec::new();
    for (program, args) in &commands {
        match run(program, args) {
            Ok(()) => return Ok(true),
            Err(reason) => errors.push(format!("{program}: {reason}")),
        }
    }
    Err(format!("桌面通知全部失败: {}", errors.join("; ")))
}

fn desktop_available() -> bool {
    std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn run_command(program: &str, args: &[String]) -> Result<(), String> {
    let status = ProcessCommand::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("以 {status} 退出"))
    }
}
