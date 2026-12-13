//! 外层终端的通知序列：按终端选择 OSC 9 或 OSC 99，并在 tmux 里做 passthrough。

use std::io::Write as _;

/// 决定 backend 所需的环境事实，便于检查程序注入。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalEnv {
    /// `TERM_PROGRAM`。
    pub term_program: Option<String>,
    /// `TERM`。
    pub term: Option<String>,
    /// `KITTY_WINDOW_ID` 是否存在。
    pub kitty_window_id: bool,
    /// `TMUX` 是否存在。
    pub tmux: bool,
}

/// 支持通知的终端。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// Ghostty。
    Ghostty,
    /// iTerm2。
    Iterm2,
    /// Kitty。
    Kitty,
    /// WezTerm。
    WezTerm,
}

/// 读进程环境；只读这几个变量。
pub fn env_from_process() -> TerminalEnv {
    TerminalEnv {
        term_program: std::env::var("TERM_PROGRAM").ok(),
        term: std::env::var("TERM").ok(),
        kitty_window_id: std::env::var_os("KITTY_WINDOW_ID").is_some(),
        tmux: std::env::var_os("TMUX").is_some(),
    }
}

/// 按环境选 backend；不属于支持的终端时返回 `None`。
pub fn backend(env: &TerminalEnv) -> Option<Backend> {
    match env.term_program.as_deref() {
        Some("ghostty") => return Some(Backend::Ghostty),
        Some("iTerm.app") => return Some(Backend::Iterm2),
        Some("WezTerm") => return Some(Backend::WezTerm),
        _ => {}
    }

    if env.kitty_window_id {
        return Some(Backend::Kitty);
    }

    match env.term.as_deref() {
        Some("xterm-ghostty") => Some(Backend::Ghostty),
        Some("xterm-kitty") => Some(Backend::Kitty),
        Some(term) if term.contains("wezterm") => Some(Backend::WezTerm),
        _ => None,
    }
}

/// 构造要写出的完整字节序列；没有可用 backend 时返回 `None`。
/// `tmux` 为真时把整段包进 passthrough，文本按规则清洗。
pub fn sequence(env: &TerminalEnv, title: &str, body: Option<&str>) -> Option<Vec<u8>> {
    let backend = backend(env)?;
    let inner = match backend {
        Backend::Ghostty | Backend::Iterm2 | Backend::WezTerm => osc9_notification(title, body),
        Backend::Kitty => osc99_notification(title, body),
    };
    Some(if env.tmux {
        wrap_tmux_passthrough(&inner)
    } else {
        inner
    })
}

/// 投递一次通知；`Ok(false)` 表示该终端不支持通知、没有写出。
pub fn emit(env: &TerminalEnv, title: &str, body: Option<&str>) -> Result<bool, String> {
    let Some(bytes) = sequence(env, title, body) else {
        return Ok(false);
    };
    let mut stdout = std::io::stdout();
    stdout
        .write_all(&bytes)
        .map_err(|error| format!("写终端通知失败: {error}"))?;
    stdout
        .flush()
        .map_err(|error| format!("刷新终端通知失败: {error}"))?;
    Ok(true)
}

fn osc9_notification(title: &str, body: Option<&str>) -> Vec<u8> {
    let message = sanitize_text(match body {
        Some(body) if !body.is_empty() => format!("{title}: {body}"),
        _ => title.to_string(),
    });
    format!("\x1b]9;{message}\x1b\\").into_bytes()
}

fn osc99_notification(title: &str, body: Option<&str>) -> Vec<u8> {
    let title = sanitize_text(title);
    match body {
        Some(body) if !body.is_empty() => {
            let body = sanitize_text(body);
            format!(
                "\x1b]99;i=1:d=0;{title}\x1b\\\x1b]99;i=1:p=body;{body}\x1b\\"
            )
            .into_bytes()
        }
        _ => format!("\x1b]99;;{title}\x1b\\").into_bytes(),
    }
}

/// 去掉控制字符 `ESC`/`BEL`/`ST`，并把换行、回车、tab 折成空格。
fn sanitize_text(text: impl AsRef<str>) -> String {
    text.as_ref()
        .chars()
        .filter(|ch| *ch != '\u{1b}' && *ch != '\u{7}' && *ch != '\u{9c}')
        .map(|ch| match ch {
            '\n' | '\r' | '\t' => ' ',
            _ => ch,
        })
        .collect()
}

fn wrap_tmux_passthrough(sequence: &[u8]) -> Vec<u8> {
    let mut wrapped = Vec::with_capacity(sequence.len() + 16);
    wrapped.extend_from_slice(b"\x1bPtmux;");
    for &byte in sequence {
        if byte == 0x1b {
            wrapped.push(0x1b);
        }
        wrapped.push(byte);
    }
    wrapped.extend_from_slice(b"\x1b\\");
    wrapped
}
