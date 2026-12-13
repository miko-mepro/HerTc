//! pane 网页链接的命中与本机 opener。

use std::ops::Range;
use std::process::Stdio;

use hc_vt::{Error, Link, Vt};

/// OSC 8 与纯文本共用网页协议校验和可见区域。
pub fn resolve(vt: &Vt, col: u16, row: u16) -> Result<Option<Link>, Error> {
    Ok(vt
        .viewport_link(col, row, url_byte_range)?
        .filter(|link| safe_web_url(&link.uri)))
}

fn web_url_remainder(url: &str) -> Option<&str> {
    url.strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
}

fn safe_web_url(url: &str) -> bool {
    web_url_remainder(url).is_some_and(|rest| {
        !rest.is_empty()
            && !rest.starts_with(['/', '?', '#'])
            && !rest.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    })
}

/// 对齐上游 `url_byte_range` 的协议起点、尾部标点和成对括号。
fn url_byte_range(text: &str, clicked: usize) -> Option<Range<usize>> {
    let (start, _) = text
        .match_indices("http")
        .find(|(start, _)| web_url_remainder(&text[*start..]).is_some())?;
    let url = trim_url_edges(&text[start..]);
    let range = start..start + url.len();
    (range.contains(&clicked) && safe_web_url(url)).then_some(range)
}

fn trim_url_edges(url: &str) -> &str {
    let mut parentheses = 0;
    let mut brackets = 0;
    let mut braces = 0;
    for byte in url.bytes() {
        match byte {
            b'(' => parentheses += 1,
            b')' => parentheses -= 1,
            b'[' => brackets += 1,
            b']' => brackets -= 1,
            b'{' => braces += 1,
            b'}' => braces -= 1,
            _ => {}
        }
    }
    url.trim_end_matches(|ch| {
        let balance = match ch {
            '"' | '\'' | '`' | '.' | ',' | ';' | ':' | '!' | '?' => return true,
            ')' => &mut parentheses,
            ']' => &mut brackets,
            '}' => &mut braces,
            _ => return false,
        };
        if *balance < 0 {
            *balance += 1;
            true
        } else {
            false
        }
    })
}

/// 在 TUI 所在机器启动 opener。URI 作为一个进程参数传入。
pub async fn open_url(uri: &str) -> Result<(), String> {
    if !safe_web_url(uri) {
        return Err("需要有效的 HTTP(S) URI".to_string());
    }
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let status = tokio::process::Command::new(program)
        .arg(uri)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map_err(|error| format!("{program}：{error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program}：{status}"))
    }
}
