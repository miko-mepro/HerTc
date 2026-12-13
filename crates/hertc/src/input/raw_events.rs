// 改编自 hc-tui 的 raw_events.rs 与herdr 的 input/parse.rs 与 raw_input.rs（Apache-2.0）。
//! 把完整的按键、鼠标、粘贴和宿主答复转换为事件。

use crossterm::event::MouseEvent;
use hc_vt::{Action, Key, KeyInput, Mods, Rgb};

use super::terminal_key::TerminalKey;
use crate::host::HostReply;
use crate::input::raw_frames::*;

#[derive(Debug)]
pub enum Decoded {
    Key(TerminalKey),
    Paste(String),
    Focus(bool),
    Mouse(MouseEvent),
    Resize,
    InputRejected(&'static str),
    Unsupported,
    Reply(HostReply),
}

pub fn events_from_framed_chunks(chunks: Vec<Vec<u8>>) -> Vec<Decoded> {
    chunks
        .into_iter()
        .filter_map(|chunk| {
            if chunk.as_slice() == [ESC] {
                return Some(Decoded::Key(TerminalKey::new(KeyInput {
                    key: Key::Escape,
                    mods: Mods::NONE,
                    action: Action::Press,
                })));
            }
            if is_alt_key_introducer(&chunk) {
                let text = std::str::from_utf8(&chunk).ok()?;
                return parse_terminal_key_sequence(text).map(Decoded::Key);
            }
            extract_one_event(&chunk).map(|(event, _)| event)
        })
        .filter(|event| !matches!(event, Decoded::Unsupported))
        .collect()
}

/// 按括号粘贴、控制序列、普通键位的顺序识别输入。
pub(crate) fn extract_one_event(buffer: &[u8]) -> Option<(Decoded, usize)> {
    if buffer.is_empty() {
        return None;
    }

    if buffer.starts_with(BRACKETED_PASTE_START) {
        let end = find_subsequence(buffer, BRACKETED_PASTE_END)?;
        let event = match std::str::from_utf8(&buffer[BRACKETED_PASTE_START.len()..end]) {
            Ok(content) => Decoded::Paste(content.to_owned()),
            Err(_) => Decoded::InputRejected("粘贴包含无效 UTF-8"),
        };
        return Some((event, end + BRACKETED_PASTE_END.len()));
    }

    if buffer[0] == ESC {
        let seq_len = complete_escape_sequence_len(buffer)?;
        if buffer[..seq_len].starts_with(b"\x1b[M") {
            let event = parse_default_mouse(&buffer[..seq_len])
                .map_or(Decoded::Unsupported, Decoded::Mouse);
            return Some((event, seq_len));
        }
        let Ok(seq) = std::str::from_utf8(&buffer[..seq_len]) else {
            return Some((Decoded::Unsupported, seq_len));
        };

        if let Some(reply) = parse_default_color_response(seq) {
            return Some((Decoded::Reply(reply), seq_len));
        }
        if let Some((index, color)) = parse_palette_color_response(seq) {
            return Some((Decoded::Reply(HostReply::Palette(index, color)), seq_len));
        }

        match seq {
            "\x1b[I" => return Some((Decoded::Focus(true), seq_len)),
            "\x1b[O" => return Some((Decoded::Focus(false), seq_len)),
            _ => {}
        }

        if let Some(appearance) = parse_host_color_scheme_report(&buffer[..seq_len]) {
            return Some((Decoded::Reply(appearance), seq_len));
        }

        if let Some((width_px, height_px)) = parse_host_cell_size_report(&buffer[..seq_len]) {
            return Some((
                Decoded::Reply(HostReply::CellSize {
                    width_px,
                    height_px,
                }),
                seq_len,
            ));
        }

        if let Some(mouse) = parse_sgr_mouse(seq) {
            return Some((Decoded::Mouse(mouse), seq_len));
        }

        if let Some(reply) = parse_host_capability_reply(seq) {
            return Some((Decoded::Reply(reply), seq_len));
        }

        if let Some(key) = parse_terminal_key_sequence(seq) {
            return Some((Decoded::Key(key), seq_len));
        }

        return Some((Decoded::Unsupported, seq_len));
    }

    let Some(consumed) = first_complete_utf8_char_len(buffer) else {
        let err = std::str::from_utf8(&buffer[..buffer.len().min(4)]).err()?;
        return Some((
            Decoded::InputRejected("键盘输入包含无效 UTF-8"),
            err.error_len()?,
        ));
    };
    let text = std::str::from_utf8(&buffer[..consumed]).ok()?;
    Some((Decoded::Key(parse_terminal_key_sequence(text)?), consumed))
}

/// 识别 `OSC 10` 与 `OSC 11` 的默认色答复。
fn parse_default_color_response(seq: &str) -> Option<HostReply> {
    let body = seq
        .strip_prefix("\x1b]")?
        .strip_suffix("\x1b\\")
        .or_else(|| seq.strip_prefix("\x1b]")?.strip_suffix('\u{7}'))?;
    let (cmd, value) = body.split_once(';')?;
    let color = crate::host::parse_rgb_color(value)?;
    match cmd {
        "10" => Some(HostReply::Foreground(color)),
        "11" => Some(HostReply::Background(color)),
        _ => None,
    }
}

/// 识别 `OSC 4` 的单个调色板条目答复。
fn parse_palette_color_response(seq: &str) -> Option<(u8, Rgb)> {
    let body = seq
        .strip_prefix("\x1b]")?
        .strip_suffix("\x1b\\")
        .or_else(|| seq.strip_prefix("\x1b]")?.strip_suffix('\u{7}'))?;
    let rest = body.strip_prefix("4;")?;
    let (index, value) = rest.split_once(';')?;
    let index: u8 = index.parse().ok()?;
    let color = crate::host::parse_rgb_color(value)?;
    Some((index, color))
}

fn parse_host_color_scheme_report(buffer: &[u8]) -> Option<HostReply> {
    match buffer {
        GHOSTTY_COLOR_SCHEME_DARK_REPORT => Some(HostReply::Dark),
        GHOSTTY_COLOR_SCHEME_LIGHT_REPORT => Some(HostReply::Light),
        _ => None,
    }
}

/// Kitty 键盘能力、DA 和 DECRPM 的答复使用带 `?` 的 CSI。
fn parse_host_capability_reply(seq: &str) -> Option<HostReply> {
    let body = seq.strip_prefix("\x1b[?")?;
    match seq.as_bytes().last()? {
        b'u' => {
            let flags = body.strip_suffix('u')?;
            if flags.is_empty() || !flags.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            flags.parse::<u16>().ok().map(HostReply::KeyboardFlags)
        }
        b'c' => {
            let attrs = body.strip_suffix('c')?;
            (!attrs.is_empty() && attrs.bytes().all(|b| b.is_ascii_digit() || b == b';'))
                .then_some(HostReply::PrimaryDeviceAttributes)
        }
        // SGR 像素鼠标状态为 2 时可由客户端启用。
        b'y' => {
            let report = body.strip_suffix("$y")?;
            let mut fields = report.split(';');
            (fields.next()? == "1016").then_some(())?;
            let status = fields.next()?.parse::<u8>().ok()?;
            (fields.next().is_none() && status <= 4)
                .then_some(HostReply::SgrPixelMouse(status == 2))
        }
        _ => None,
    }
}

/// XTWINOPS 答复按高度、宽度排序。
fn parse_host_cell_size_report(buffer: &[u8]) -> Option<(u32, u32)> {
    let body = buffer.strip_prefix(b"\x1b[")?.strip_suffix(b"t")?;
    let text = std::str::from_utf8(body).ok()?;
    let mut params = text.split(';');
    if params.next()? != "6" {
        return None;
    }
    let height_px = params.next()?.parse::<u32>().ok()?;
    let width_px = params.next()?.parse::<u32>().ok()?;
    if params.next().is_some() || width_px == 0 || height_px == 0 {
        return None;
    }
    Some((width_px, height_px))
}

#[path = "raw_events_keys.rs"]
mod keys;
pub use keys::parse_terminal_key_sequence;
