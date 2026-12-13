//! 通知声音：内嵌 mp3 与平台播放器。
//!
//! 播放器链在后台线程里逐个尝试；`HERDR_DISABLE_SOUND` 存在或
//! `config.allows(agent)` 为假时整次播放跳过。自定义文件读不出来时回落内嵌声。

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use hertc_agent::Agent;

use crate::config::Sound;

/// 单个播放器的执行上限。
pub const TIMEOUT: Duration = Duration::from_secs(15);

/// 轮询子进程退出的间隔。
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// 关闭声音的开关变量。
const DISABLE_SOUND_ENV: &str = "HERDR_DISABLE_SOUND";

/// 内嵌音频。
static SOUND_DONE: &[u8] = include_bytes!("../assets/sounds/done.mp3");
static SOUND_REQUEST: &[u8] = include_bytes!("../assets/sounds/request.mp3");

/// 临时文件的序号，保证同进程内多次播放不撞名。
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 声音种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// agent 结束了一轮工作。
    Done,
    /// agent 在等人工回答。
    Request,
}

/// 一次播放要用的音频来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// 用户配置且可读的文件。
    Custom(PathBuf),
    /// 内嵌声。
    Embedded,
}

/// 依次尝试的播放器与参数。
pub fn players() -> &'static [(&'static str, &'static [&'static str])] {
    #[cfg(target_os = "macos")]
    {
        &[("afplay", &[])]
    }
    #[cfg(not(target_os = "macos"))]
    {
        &[
            ("paplay", &[]),
            ("pw-play", &[]),
            ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"]),
            ("mpg123", &["-q"]),
            ("mpv", &["--no-video", "--really-quiet"]),
        ]
    }
}

/// 内嵌音频字节。
pub fn embedded(kind: Kind) -> &'static [u8] {
    match kind {
        Kind::Done => SOUND_DONE,
        Kind::Request => SOUND_REQUEST,
    }
}

/// `HERDR_DISABLE_SOUND` 是否存在。
pub fn disabled_by_env() -> bool {
    std::env::var_os(DISABLE_SOUND_ENV).is_some()
}

/// 是否该发声：环境开关关闭或该 agent 被关掉时返回 `false`。
pub fn should_play(agent: Option<Agent>, config: &Sound) -> bool {
    !disabled_by_env() && config.allows(agent)
}

/// 选音频来源：`done_path`/`request_path` 优先于 `path`，都不可读时用内嵌声。
/// `readable` 回答某个路径能否作为播放输入。
pub fn source(kind: Kind, config: &Sound, readable: impl Fn(&Path) -> bool) -> Source {
    let candidates: [Option<&PathBuf>; 2] = match kind {
        Kind::Done => [config.done_path.as_ref(), config.path.as_ref()],
        Kind::Request => [config.request_path.as_ref(), config.path.as_ref()],
    };
    for candidate in candidates.into_iter().flatten() {
        if readable(candidate) {
            return Source::Custom(candidate.clone());
        }
    }
    Source::Embedded
}

/// 播放一种声音；播放在后台线程里进行，不阻塞调用方。
///
/// 播放在缺播放器、播放器报错或超时时停在无声；声音是尽力而为的提示，
/// 调用方不因此改变 UI 状态。
pub fn play(kind: Kind, agent: Option<Agent>, config: &Sound) -> Result<(), String> {
    if !should_play(agent, config) {
        return Ok(());
    }
    let source = source(kind, config, is_readable);
    std::thread::spawn(move || {
        // 播放是尽力而为的提示：整条链都不可用时停在无声，不回写画面。
        let _ = match &source {
            Source::Custom(path) => play_chain(path),
            Source::Embedded => play_embedded(kind),
        };
    });
    Ok(())
}

/// 按顺序尝试播放器；`run` 执行一次并返回成功或失败原因。
/// 第一个成功的返回 `Ok(())`，全部失败时汇总原因返回 `Err`。
pub fn run_chain(
    file: &Path,
    players: &[(&'static str, &'static [&'static str])],
    mut run: impl FnMut(&str, &[&str], &Path) -> Result<(), String>,
) -> Result<(), String> {
    let mut errors = Vec::new();
    for (program, args) in players {
        match run(program, args, file) {
            Ok(()) => return Ok(()),
            Err(reason) => errors.push(format!("{program}: {reason}")),
        }
    }
    Err(format!("没有可用的播放器: {}", errors.join("; ")))
}

fn is_readable(path: &Path) -> bool {
    path.metadata().map(|metadata| metadata.is_file()).unwrap_or(false)
}

fn play_chain(file: &Path) -> Result<(), String> {
    run_chain(file, players(), run_player)
}

fn play_embedded(kind: Kind) -> Result<(), String> {
    let path = temp_sound_path();
    std::fs::write(&path, embedded(kind))
        .map_err(|error| format!("写入临时声音文件失败: {error}"))?;
    let result = play_chain(&path);
    let _ = std::fs::remove_file(&path);
    result
}

fn temp_sound_path() -> PathBuf {
    let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("hertc-sound-{}-{id}.mp3", std::process::id()))
}

/// 启动一个播放器，最多等 [`TIMEOUT`]，返回是否成功。
fn run_player(program: &str, args: &[&str], file: &Path) -> Result<(), String> {
    let mut child = ProcessCommand::new(program)
        .args(args)
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("无法启动: {error}"))?;

    let reader = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            buffer
        })
    });

    let deadline = Instant::now() + TIMEOUT;
    let outcome = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("等待进程失败: {error}"));
            }
        }
        let now = Instant::now();
        if now >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break Err(format!("播放超时（{} 秒）", TIMEOUT.as_secs()));
        }
        std::thread::sleep((deadline - now).min(POLL_INTERVAL));
    };

    let stderr = reader
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let status = outcome?;
    if status.success() {
        return Ok(());
    }
    let reason = String::from_utf8_lossy(&stderr);
    let reason = reason.trim();
    if reason.is_empty() {
        Err(format!("以 {status} 退出"))
    } else {
        Err(format!("以 {status} 退出: {reason}"))
    }
}
