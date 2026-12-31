//! 聚焦 pane 的目录归属与系统资源管理器。

use std::io::ErrorKind;
use std::path::Path;
use std::process::Stdio;

use tokio::process::Command;

use crate::endpoint::ClientEndpointId;
use crate::git::probe::machine_of;

use super::{Facts, Failure};

pub(super) const GLYPHS: (&str, &str) = ("\u{f07b}", "\u{f07c}");

const UNKNOWN: Failure = Failure {
    en: "Cannot determine which machine owns the focused pane",
    zh: "无法确定聚焦 pane 所属的 machine",
};
const MANAGED: Failure = Failure {
    en: "Cannot open a managed machine directory locally",
    zh: "无法在本机打开受管 machine 的目录",
};

pub(super) fn target(facts: &Facts<'_>) -> Result<String, Failure> {
    if facts.endpoint.id != ClientEndpointId::Local {
        return Err(Failure {
            en: "Cannot open a remote endpoint directory locally",
            zh: "无法在本机打开远程 endpoint 的目录",
        });
    }
    if !facts.online
        || facts
            .endpoint
            .connection()
            .is_none_or(|c| c.client().is_closed())
    {
        return Err(Failure {
            en: "Cannot open directory while the endpoint is offline",
            zh: "endpoint 已断开，无法打开目录",
        });
    }
    let app = facts.app;
    let space = app.workspace().space(app.space()).ok_or(UNKNOWN)?;
    if space.worktree.as_ref().is_some_and(|w| w.machine.is_some()) {
        return Err(MANAGED);
    }

    let pane = app.focus().ok_or(UNKNOWN)?;
    let address = app.terminal_of(&pane).ok_or(UNKNOWN)?;
    let record = facts
        .records
        .get(&address)
        .filter(|record| !address.is_empty() && record.address == address)
        .ok_or(UNKNOWN)?;
    if machine_of(&address).is_some() {
        return Err(MANAGED);
    }
    // machine_of 只识别两端都非空的地址，残缺的前缀无法证明本机归属。
    if address.contains('/') {
        return Err(UNKNOWN);
    }

    let cwd = record
        .foreground
        .as_ref()
        .map(|foreground| foreground.cwd.as_str())
        .filter(|cwd| !cwd.is_empty())
        .unwrap_or(&record.cwd);
    if cwd.is_empty() {
        return Err(Failure {
            en: "No directory recorded for the focused pane",
            zh: "聚焦 pane 没有记录目录",
        });
    }
    if cwd.contains('\0') || !Path::new(cwd).is_absolute() {
        return Err(Failure {
            en: "The focused pane requires a valid absolute directory path",
            zh: "聚焦 pane 的目录无效，需要有效的绝对路径",
        });
    }
    Ok(cwd.to_owned())
}

const ACCESS: Failure = Failure {
    en: "Cannot access the focused pane directory",
    zh: "无法访问聚焦 pane 的目录",
};
const NOT_DIRECTORY: Failure = Failure {
    en: "The focused pane path is not a directory",
    zh: "聚焦 pane 的路径不是目录",
};
const CONVERSION: Failure = Failure {
    en: "wslpath failed to return an absolute Windows directory",
    zh: "wslpath 未能转换出有效的 Windows 绝对目录",
};
const LAUNCH: Failure = Failure {
    en: "Could not start the system file manager",
    zh: "无法启动系统资源管理器",
};

fn directory_error(error: std::io::Error) -> Failure {
    match error.kind() {
        ErrorKind::NotFound => Failure {
            en: "The focused pane directory does not exist",
            zh: "聚焦 pane 的目录不存在",
        },
        ErrorKind::NotADirectory => NOT_DIRECTORY,
        ErrorKind::PermissionDenied => Failure {
            en: "Permission denied for the focused pane directory",
            zh: "没有权限访问聚焦 pane 的目录",
        },
        _ => ACCESS,
    }
}

fn command(program: &'static str) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

// WSL 上的 Path 按 Unix 规则判断，需显式识别 Windows 盘符和 UNC 共享目录。
fn windows_absolute(path: &str) -> bool {
    if path
        .chars()
        .any(|c| c.is_ascii_control() || matches!(c, '"' | '<' | '>' | '|' | '*' | '?'))
    {
        return false;
    }
    if let Some(unc) = path.strip_prefix(r"\\") {
        let mut parts = unc.split('\\');
        let valid = |part: &str| !matches!(part, "" | "." | "..");
        return !unc.contains([':', '/'])
            && parts.next().is_some_and(valid)
            && parts.next().is_some_and(valid);
    }
    matches!(path.as_bytes(), [drive, b':', b'\\', rest @ ..]
        if drive.is_ascii_alphabetic() && !rest.contains(&b':') && !rest.contains(&b'/'))
}

async fn wsl_path(path: &str) -> Result<String, Failure> {
    let output = command("wslpath")
        .arg("-w")
        .arg(path)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| Failure {
            en: "Cannot start wslpath",
            zh: "无法启动 wslpath",
        })?
        .wait_with_output()
        .await
        .map_err(|_| CONVERSION)?;
    let raw = std::str::from_utf8(&output.stdout).map_err(|_| CONVERSION)?;
    let path = raw
        .strip_suffix("\r\n")
        .or_else(|| raw.strip_suffix('\n'))
        .unwrap_or(raw);
    if !output.status.success() || !windows_absolute(path) {
        return Err(CONVERSION);
    }
    Ok(path.to_owned())
}

pub(super) async fn open(cwd: String) -> Result<(), Failure> {
    let cwd = tokio::task::spawn_blocking(move || {
        let path = Path::new(&cwd);
        if !path.metadata().map_err(directory_error)?.is_dir() {
            return Err(NOT_DIRECTORY);
        }
        // 同时核对读取和进入目录的权限，保留交给系统的原始路径。
        std::fs::read_dir(path.join(".")).map_err(directory_error)?;
        Ok(cwd)
    })
    .await
    .map_err(|_| ACCESS)??;

    let (program, path) = if crate::host::running_inside_wsl() {
        ("explorer.exe", wsl_path(&cwd).await?)
    } else if cfg!(windows) {
        ("explorer.exe", cwd)
    } else if cfg!(target_os = "macos") {
        ("open", cwd)
    } else {
        ("xdg-open", cwd)
    };
    let status = command(program).arg(path).status().await.map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            Failure {
                en: "The system file manager command was not found",
                zh: "未找到系统资源管理器命令",
            }
        } else {
            LAUNCH
        }
    })?;
    // Explorer 将请求转交已有进程后也可能返回 1。
    if status.success() || (program == "explorer.exe" && status.code() == Some(1)) {
        Ok(())
    } else {
        Err(Failure {
            en: "The system file manager failed to open the directory",
            zh: "系统资源管理器打开目录失败",
        })
    }
}
