// 改编自 hc-tui 的 clipboard.rs、clipboard/linux.rs 与 clipdrop.rs（Apache-2.0）。
//! 宿主剪贴板和文件拖放的图片读取。

use std::io::Read;
use std::path::PathBuf;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::process::Stdio;
use std::time::Duration;

#[cfg(unix)]
use tokio::io::AsyncReadExt;
#[cfg(unix)]
use tokio::process::Command;
use tokio::time::timeout;
#[cfg(unix)]
use tokio::time::{Instant, timeout_at};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(2);

pub struct Image {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
}

pub enum ReadError {
    TooLarge,
    Unavailable(String),
}

pub enum Source {
    Clipboard,
    File(PathBuf, &'static str),
}

impl Source {
    pub fn from_paste(text: &str) -> Option<Self> {
        if text.is_empty() {
            return Some(Self::Clipboard);
        }
        let (path, extension) = drop_path(text)?;
        Some(Self::File(path, extension))
    }

    pub async fn read(self) -> Result<Option<Image>, ReadError> {
        match self {
            Self::Clipboard => read_clipboard().await,
            Self::File(path, extension) => read_file(path, extension).await,
        }
    }
}

fn drop_path(text: &str) -> Option<(PathBuf, &'static str)> {
    let text = text.trim_end_matches(['\r', '\n']);
    if text.is_empty() || text.contains(['\r', '\n']) {
        return None;
    }
    let text = text
        .strip_prefix('\'')
        .and_then(|text| text.strip_suffix('\''))
        .or_else(|| {
            text.strip_prefix('"')
                .and_then(|text| text.strip_suffix('"'))
        })
        .unwrap_or(text);
    let mut decoded = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        decoded.push(if ch == '\\' {
            chars.next().unwrap_or(ch)
        } else {
            ch
        });
    }
    image_path(PathBuf::from(decoded))
}

fn image_path(path: PathBuf) -> Option<(PathBuf, &'static str)> {
    if !path.is_absolute() {
        return None;
    }
    let extension = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "png",
        "jpg" | "jpeg" => "jpg",
        "gif" => "gif",
        "webp" => "webp",
        "bmp" => "bmp",
        _ => return None,
    };
    Some((path, extension))
}

#[cfg(target_os = "linux")]
fn clipboard_paths(text: &str) -> impl Iterator<Item = (PathBuf, &'static str)> + '_ {
    drop_path(text)
        .into_iter()
        .chain(text.lines().filter_map(|line| {
            let rest = line.strip_prefix("file://")?;
            let (authority, raw_path) = rest.split_at(rest.find('/')?);
            if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
                return None;
            }
            let mut decoded = Vec::with_capacity(raw_path.len());
            let mut bytes = raw_path.bytes();
            while let Some(byte) = bytes.next() {
                let byte = if byte == b'%' {
                    let high = char::from(bytes.next()?).to_digit(16)?;
                    let low = char::from(bytes.next()?).to_digit(16)?;
                    (high * 16 + low) as u8
                } else {
                    byte
                };
                decoded.push(byte);
            }
            image_path(PathBuf::from(String::from_utf8(decoded).ok()?))
        }))
}

async fn read_file(path: PathBuf, extension: &'static str) -> Result<Option<Image>, ReadError> {
    let task = tokio::task::spawn_blocking(move || {
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;

        if !path.metadata()?.is_file() {
            return Ok(Vec::new());
        }
        // 防止检查和打开之间替换成 FIFO 时阻塞读线程。
        let mut options = std::fs::OpenOptions::new();
        #[cfg(unix)]
        options.custom_flags(libc::O_NONBLOCK);
        let file = options.read(true).open(path)?;
        let mut bytes = Vec::new();
        if file.metadata()?.is_file() {
            file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
        }
        Ok::<_, std::io::Error>(bytes)
    });
    let bytes = match timeout(READ_TIMEOUT, task).await {
        Ok(Ok(Ok(bytes))) => bytes,
        Ok(Ok(Err(error))) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(Ok(Err(error))) => return Err(ReadError::Unavailable(error.to_string())),
        Ok(Err(error)) => return Err(ReadError::Unavailable(error.to_string())),
        Err(_) => return Err(ReadError::Unavailable("读取图片文件超时".into())),
    };
    checked_image(extension, bytes)
}

fn checked_image(extension: &'static str, bytes: Vec<u8>) -> Result<Option<Image>, ReadError> {
    let matches = match extension {
        "png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "jpg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        "bmp" if bytes.len() >= 26 && bytes.starts_with(b"BM") => {
            let offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
            (26..=bytes.len()).contains(&offset)
        }
        _ => false,
    };
    if !matches {
        return Ok(None);
    }
    if bytes.len() > MAX_BYTES {
        return Err(ReadError::TooLarge);
    }
    Ok(Some(Image { bytes, extension }))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn read_tool(
    program: &str,
    args: &[&str],
    limit: usize,
    deadline: Instant,
) -> Result<Option<Vec<u8>>, String> {
    timeout_at(deadline, async {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| format!("{program}：{error}"))?;
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .expect("剪贴板命令的输出管道")
            .take((limit + 1) as u64)
            .read_to_end(&mut bytes)
            .await
            .map_err(|error| format!("{program}：{error}"))?;
        if bytes.len() > limit {
            return Ok(Some(bytes));
        }
        let status = child
            .wait()
            .await
            .map_err(|error| format!("{program}：{error}"))?;
        Ok(status.success().then_some(bytes))
    })
    .await
    .map_err(|_| format!("{program} 读取超时"))?
}

#[cfg(target_os = "linux")]
async fn read_clipboard() -> Result<Option<Image>, ReadError> {
    const MIMES: [(&str, &str); 6] = [
        ("image/png", "png"),
        ("image/jpeg", "jpg"),
        ("image/jpg", "jpg"),
        ("image/gif", "gif"),
        ("image/webp", "webp"),
        ("image/bmp", "bmp"),
    ];
    const FILE_MIMES: [&str; 3] = [
        "x-special/gnome-copied-files",
        "text/uri-list",
        "text/plain",
    ];
    const TEXT_LIMIT: usize = 1024 * 1024;
    const WSL_SCRIPT: &str = "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; $image=[System.Windows.Forms.Clipboard]::GetImage(); if ($null -eq $image) { exit 1 }; $stream=[System.IO.MemoryStream]::new(); try { $image.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png); [Console]::OpenStandardOutput().Write($stream.GetBuffer(), 0, [int]$stream.Length) } finally { $stream.Dispose(); $image.Dispose() }";

    let mut errors = Vec::new();
    if super::env_from_process().wsl
        || super::env_present("WSL_INTEROP")
        || Path::new("/run/WSL").exists()
    {
        let args = [
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-Command",
            WSL_SCRIPT,
        ];
        match read_tool(
            "powershell.exe",
            &args,
            MAX_BYTES,
            Instant::now() + READ_TIMEOUT,
        )
        .await
        {
            Ok(Some(bytes)) => {
                if let Some(image) = checked_image("png", bytes)? {
                    return Ok(Some(image));
                }
            }
            Ok(None) => {}
            Err(error) => errors.push(error),
        }
    }

    let displays = [
        (
            super::env_present("WAYLAND_DISPLAY"),
            "wl-paste",
            Instant::now() + READ_TIMEOUT,
        ),
        (
            super::env_present("DISPLAY"),
            "xclip",
            Instant::now() + 2 * READ_TIMEOUT,
        ),
    ];
    let mut tools = displays
        .into_iter()
        .filter(|(available, _, _)| *available)
        .collect::<Vec<_>>();
    for (mime, extension) in MIMES
        .map(|(mime, extension)| (mime, Some(extension)))
        .into_iter()
        .chain(FILE_MIMES.map(|mime| (mime, None)))
    {
        let limit = if extension.is_some() {
            MAX_BYTES
        } else {
            TEXT_LIMIT
        };
        let mut unavailable = None;
        for &(_, program, deadline) in &tools {
            let args = if program == "wl-paste" {
                vec!["--type", mime]
            } else {
                vec!["-selection", "clipboard", "-t", mime, "-o"]
            };
            let bytes = match read_tool(program, &args, limit, deadline).await {
                Ok(Some(bytes)) => bytes,
                Ok(None) => continue,
                Err(error) => {
                    errors.push(error);
                    unavailable.get_or_insert_with(Vec::new).push(program);
                    continue;
                }
            };
            if let Some(extension) = extension {
                if let Some(image) = checked_image(extension, bytes)? {
                    return Ok(Some(image));
                }
            } else if bytes.len() <= limit
                && let Ok(text) = String::from_utf8(bytes)
            {
                for (path, extension) in clipboard_paths(&text) {
                    if let Some(image) = read_file(path, extension).await? {
                        return Ok(Some(image));
                    }
                }
            }
        }
        if let Some(unavailable) = unavailable {
            tools.retain(|(_, program, _)| !unavailable.contains(program));
        }
    }
    if !errors.is_empty() {
        return Err(ReadError::Unavailable(errors.join("。")));
    }
    if !displays.iter().any(|(available, _, _)| *available) && !super::env_from_process().wsl {
        return Err(ReadError::Unavailable(
            "宿主会话没有可用的图片剪贴板通道".into(),
        ));
    }
    Ok(None)
}

#[cfg(target_os = "macos")]
async fn read_clipboard() -> Result<Option<Image>, ReadError> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    const SCRIPT: &str = "on run argv\nset png_data to (the clipboard as «class PNGf»)\nset fp to open for access POSIX file (item 1 of argv) with write permission\nwrite png_data to fp\nclose access fp\nend run";
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "hertc-clipboard-{}-{}.png",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let Some(argument) = path.to_str() else {
        return Err(ReadError::Unavailable("剪贴板临时路径无法编码".into()));
    };
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| ReadError::Unavailable(error.to_string()))?;
    struct TempFile(PathBuf);
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let temp = TempFile(path.clone());
    match read_tool(
        "osascript",
        &["-e", SCRIPT, argument],
        1,
        Instant::now() + READ_TIMEOUT,
    )
    .await
    {
        Ok(Some(_)) => read_file(temp.0.clone(), "png").await,
        Ok(None) => Ok(None),
        Err(reason) => Err(ReadError::Unavailable(reason)),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
async fn read_clipboard() -> Result<Option<Image>, ReadError> {
    Err(ReadError::Unavailable(
        "宿主平台没有图片剪贴板读取通道".into(),
    ))
}
