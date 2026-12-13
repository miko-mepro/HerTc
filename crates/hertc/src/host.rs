// 改编自 hc-tui 的 host.rs，以及 herdr 的 terminal_theme.rs 和 client/terminal_geometry.rs（Apache-2.0）。
//! 宿主终端的颜色、能力和单元格像素尺寸。

use std::io::Write;

use hc_vt::Rgb;

/// 宿主终端已答复的默认色与调色板。
#[derive(Debug, Clone, PartialEq)]
pub struct HostTheme {
    pub foreground: Option<Rgb>,
    pub background: Option<Rgb>,
    /// 调色板条目以 `OSC 4` 答复为准。
    pub palette: [Option<Rgb>; 256],
}

impl Default for HostTheme {
    fn default() -> Self {
        HostTheme {
            foreground: None,
            background: None,
            palette: [None; 256],
        }
    }
}

/// 由宿主终端确认的能力、颜色与单元格尺寸。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostFacts {
    pub theme: HostTheme,
    /// 每个单元格的像素宽高。
    pub cell_px: Option<(u32, u32)>,
    pub appearance: Option<HostAppearance>,
    pub keyboard_flags: Option<u16>,
    pub sgr_pixel_mouse: Option<bool>,
    pub primary_device_attributes: bool,
}

/// 外层终端的明暗外观。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostAppearance {
    Dark,
    Light,
}

impl HostFacts {
    /// 显式报告优先，其次按 OSC 11 底色亮度推断。
    pub fn appearance(&self) -> Option<HostAppearance> {
        self.appearance.or_else(|| {
            self.theme.background.map(|color| {
                let luminance =
                    u32::from(color.r) * 299 + u32::from(color.g) * 587 + u32::from(color.b) * 114;
                if luminance >= 128_000 {
                    HostAppearance::Light
                } else {
                    HostAppearance::Dark
                }
            })
        })
    }
}

/// reader 从 stdin 分流的宿主答复。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostReply {
    Foreground(Rgb),
    Background(Rgb),
    Palette(u8, Rgb),
    /// `CSI ? 997 ; 1 n`，宿主明暗报告为 dark。
    Dark,
    /// `CSI ? 997 ; 2 n`，宿主明暗报告为 light。
    Light,
    /// XTWINOPS 答复按高度、宽度排序。
    CellSize {
        width_px: u32,
        height_px: u32,
    },
    /// `CSI ? flags u`，bit 0 标记 Escape 消歧。
    KeyboardFlags(u16),
    // SGR 像素鼠标状态为 2 时可由客户端启用。
    SgrPixelMouse(bool),
    /// DA 答复确认宿主已处理此前的能力探测。
    PrimaryDeviceAttributes,
}

/// 更新宿主答复对应的事实，晚到答复同样生效。
pub fn apply_reply(reply: HostReply, facts: &mut HostFacts) {
    match reply {
        HostReply::Foreground(c) => facts.theme.foreground = Some(c),
        HostReply::Background(c) => facts.theme.background = Some(c),
        HostReply::Palette(i, c) => facts.theme.palette[usize::from(i)] = Some(c),
        HostReply::Dark => facts.appearance = Some(HostAppearance::Dark),
        HostReply::Light => facts.appearance = Some(HostAppearance::Light),
        HostReply::CellSize {
            width_px,
            height_px,
        } => facts.cell_px = Some((width_px, height_px)),
        HostReply::KeyboardFlags(flags) => facts.keyboard_flags = Some(flags),
        HostReply::SgrPixelMouse(supported) => facts.sgr_pixel_mouse = Some(supported),
        HostReply::PrimaryDeviceAttributes => facts.primary_device_attributes = true,
    }
}

const CAPABILITY_QUERY: &str = "\x1b[?1016$p\x1b[?u\x1b[c";
const COLOR_QUERY: &str = "\x1b]10;?\x1b\\\x1b]11;?\x1b\\";
const CELL_SIZE_QUERY: &str = "\x1b[16t";
pub(crate) const SCHEME_QUERY: &str = "\x1b[?996n";
pub const HOST_COLOR_SCHEME_REPORT_ENABLE_SEQUENCE: &str = "\x1b[?2031h";
pub const HOST_COLOR_SCHEME_REPORT_DISABLE_SEQUENCE: &str = "\x1b[?2031l";

/// 由 ioctl 报告的窗口像素宽高和行列数换算平均单元格尺寸。
pub fn ioctl_cell_px() -> Option<(u32, u32)> {
    let size = crossterm::terminal::window_size().ok()?;
    let width = u32::from(size.width).checked_div(u32::from(size.columns))?;
    let height = u32::from(size.height).checked_div(u32::from(size.rows))?;
    (width > 0 && height > 0).then_some((width, height))
}

/// 初始化内核已报告的单元格尺寸，其他事实由 reader 的答复补齐。
pub fn unprobed_facts() -> HostFacts {
    HostFacts {
        cell_px: ioctl_cell_px(),
        ..HostFacts::default()
    }
}

/// 将宿主答复中的 1–4 位十六进制分量换算为 8 位 RGB。
pub(crate) fn parse_rgb_color(value: &str) -> Option<Rgb> {
    let component = |s: &str| -> Option<u8> {
        if s.is_empty() || s.len() > 4 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(s, 16).ok()?;
        let max = (1u32 << (s.len() * 4)) - 1;
        Some(((v * 255 + max / 2) / max) as u8)
    };
    if let Some(rgb) = value.strip_prefix("rgb:") {
        let mut parts = rgb.split('/');
        let color = Rgb {
            r: component(parts.next()?)?,
            g: component(parts.next()?)?,
            b: component(parts.next()?)?,
        };
        return parts.next().is_none().then_some(color);
    }
    if let Some(hex) = value.strip_prefix('#') {
        // 先验证 ASCII 字节，再按分量宽度分割。
        if !hex.is_ascii() {
            return None;
        }
        let digits = hex.len() / 3;
        if !(1..=4).contains(&digits) || hex.len() != digits * 3 {
            return None;
        }
        return Some(Rgb {
            r: component(&hex[..digits])?,
            g: component(&hex[digits..digits * 2])?,
            b: component(&hex[digits * 2..])?,
        });
    }
    None
}

/// 写出查询序列，由已运行的 reader 分流答复。
pub fn send_theme_query(cell_query: bool) -> std::io::Result<()> {
    send_query(&query_sequence(cell_query))
}

/// 回焦时询问宿主当前明暗外观。
pub fn send_appearance_query() -> std::io::Result<()> {
    send_query(SCHEME_QUERY)
}

/// 宿主窗口变化时重新查询单元格像素尺寸。
pub fn send_cell_size_query() -> std::io::Result<()> {
    send_query(CELL_SIZE_QUERY)
}

/// 宿主外观变化后重新测量默认色与调色板。
pub fn send_color_query() -> std::io::Result<()> {
    send_query(&color_query_sequence())
}

fn send_query(sequence: &str) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(sequence.as_bytes())?;
    out.flush()
}

/// 依次探测能力、颜色、明暗和缺失的单元格尺寸。
fn query_sequence(cell_query: bool) -> String {
    let mut seq = String::from(CAPABILITY_QUERY);
    seq.push_str(&color_query_sequence());
    seq.push_str(SCHEME_QUERY);
    if cell_query {
        seq.push_str(CELL_SIZE_QUERY);
    }
    seq
}

pub(crate) fn color_query_sequence() -> String {
    let mut seq = String::from(COLOR_QUERY);
    if !running_inside_wsl() {
        for index in 0..=u8::MAX {
            seq.push_str(&format!("\x1b]4;{index};?\x1b\\"));
        }
    }
    seq
}

/// 上游在 WSL 使用绘制光标，颜色探测只查询默认前景和底色。
pub(crate) fn running_inside_wsl() -> bool {
    static RUNNING_INSIDE_WSL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *RUNNING_INSIDE_WSL.get_or_init(|| {
        cfg!(target_os = "linux")
            && (["/proc/sys/kernel/osrelease", "/proc/version"]
                .iter()
                .any(|path| {
                    std::fs::read_to_string(path).is_ok_and(|text| {
                        let text = text.to_ascii_lowercase();
                        text.contains("microsoft") || text.contains("wsl")
                    })
                })
                || ["WSL_DISTRO_NAME", "WSL_INTEROP"]
                    .iter()
                    .any(|key| std::env::var_os(key).is_some())
                || std::path::Path::new("/run/WSL").exists())
    })
}
