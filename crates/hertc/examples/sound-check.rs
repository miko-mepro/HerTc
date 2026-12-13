//! 验证内嵌声音资源、播放器链选路、跳过条件与自定义文件回落。
//!
//! 只断言选路与参数，不启动任何播放器。

use std::path::{Path, PathBuf};

use hertc::config::{AgentSound, Sound};
use hertc::sound::{self, Kind, Source};
use hertc_agent::Agent;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn main() {
    let mut failures = 0u32;

    // ---- 内嵌资源 ----
    let done = sound::embedded(Kind::Done);
    let request = sound::embedded(Kind::Request);
    check(&mut failures, "1.1 done.mp3 非空", !done.is_empty());
    check(&mut failures, "1.2 request.mp3 非空", !request.is_empty());

    // ---- 播放器链顺序 ----
    #[cfg(target_os = "macos")]
    let expected: &[(&str, &[&str])] = &[("afplay", &[])];
    #[cfg(not(target_os = "macos"))]
    let expected: &[(&str, &[&str])] = &[
        ("paplay", &[]),
        ("pw-play", &[]),
        ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"]),
        ("mpg123", &["-q"]),
        ("mpv", &["--no-video", "--really-quiet"]),
    ];
    check(
        &mut failures,
        "2.1 players() 与平台顺序一致",
        sound::players() == expected,
    );
    check(
        &mut failures,
        "2.2 单次播放上限 15 秒",
        sound::TIMEOUT == std::time::Duration::from_secs(15),
    );

    // ---- 跳过条件：环境变量与按 agent 过滤 ----
    let original_disable = std::env::var_os("HERDR_DISABLE_SOUND");
    // SAFETY: 本示例单线程运行，先清掉开关再逐项验证。
    unsafe { std::env::remove_var("HERDR_DISABLE_SOUND") };

    let default_config = Sound::default();
    check(
        &mut failures,
        "3.1 缺省配置可发声",
        sound::should_play(None, &default_config),
    );
    check(
        &mut failures,
        "3.2 缺省配置下指定 agent 可发声",
        sound::should_play(Some(Agent::Claude), &default_config),
    );

    let mut agents_off = Sound::default();
    agents_off
        .agents
        .insert("claude".to_string(), AgentSound::Off);
    check(
        &mut failures,
        "3.3 off 的 agent 不发声",
        !sound::should_play(Some(Agent::Claude), &agents_off),
    );
    check(
        &mut failures,
        "3.4 未列出的 agent 不受影响",
        sound::should_play(Some(Agent::Codex), &agents_off),
    );

    let mut disabled = Sound::default();
    disabled.enabled = false;
    check(
        &mut failures,
        "3.5 enabled=false 全部不发声",
        !sound::should_play(None, &disabled),
    );

    // SAFETY: 单线程运行，设置开关验证跳过。
    unsafe { std::env::set_var("HERDR_DISABLE_SOUND", "1") };
    check(
        &mut failures,
        "3.6 HERDR_DISABLE_SOUND 存在时跳过",
        !sound::should_play(None, &default_config),
    );

    match original_disable {
        // SAFETY: 单线程运行，恢复检查前的环境。
        Some(value) => unsafe { std::env::set_var("HERDR_DISABLE_SOUND", value) },
        // SAFETY: 单线程运行，恢复检查前的环境。
        None => unsafe { std::env::remove_var("HERDR_DISABLE_SOUND") },
    }

    // ---- 来源优先与回落 ----
    let done_path = PathBuf::from("/sounds/done.mp3");
    let request_path = PathBuf::from("/sounds/request.mp3");
    let shared_path = PathBuf::from("/sounds/shared.mp3");

    let mut config = Sound::default();
    config.path = Some(shared_path.clone());
    config.done_path = Some(done_path.clone());
    config.request_path = Some(request_path.clone());

    let all_readable = |_: &Path| true;
    check(
        &mut failures,
        "4.1 done 优先用 done_path",
        sound::source(Kind::Done, &config, all_readable)
            == Source::Custom(done_path.clone()),
    );
    check(
        &mut failures,
        "4.2 request 优先用 request_path",
        sound::source(Kind::Request, &config, all_readable)
            == Source::Custom(request_path.clone()),
    );

    let mut only_shared = Sound::default();
    only_shared.path = Some(shared_path.clone());
    check(
        &mut failures,
        "4.3 没有专属文件时用 path",
        sound::source(Kind::Done, &only_shared, all_readable)
            == Source::Custom(shared_path.clone()),
    );

    let unreadable = |_: &Path| false;
    check(
        &mut failures,
        "4.4 自定义文件读不出来时回落内嵌声",
        sound::source(Kind::Done, &config, unreadable) == Source::Embedded,
    );
    check(
        &mut failures,
        "4.5 没有自定义文件时用内嵌声",
        sound::source(Kind::Request, &Sound::default(), all_readable) == Source::Embedded,
    );

    // ---- 播放器链：顺序、首个成功与全部失败的原因 ----
    let file = Path::new("/sounds/check.mp3");
    let first = sound::players()[0].0;
    let mut tried = Vec::new();
    let result = sound::run_chain(file, sound::players(), |program, _, _| {
        tried.push(program.to_string());
        if program == first {
            Ok(())
        } else {
            Err("不可用".to_string())
        }
    });
    check(
        &mut failures,
        "5.1 按顺序尝试并在首个成功后停止",
        result.is_ok() && tried == [first.to_string()],
    );

    let mut all_tried = Vec::new();
    let failed = sound::run_chain(file, sound::players(), |program, _, _| {
        all_tried.push(program.to_string());
        Err("拒绝".to_string())
    });
    let expected_all: Vec<String> = sound::players()
        .iter()
        .map(|(program, _)| (*program).to_string())
        .collect();
    check(
        &mut failures,
        "5.2 全部失败时遍历完整链并返回原因",
        matches!(&failed, Err(reason) if reason.contains("没有可用的播放器"))
            && all_tried == expected_all,
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
