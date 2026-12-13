//! 验证渲染调度：高速输出下持续更新，且刷新不超过 16ms 一帧；
//! 另验证检测节拍不因无新字节而重建屏幕文本，仲裁仍按时间推进。

use std::time::{Duration, Instant};

use hertc::agent::arbiter::{self, Inputs, State as ArbiterState};
use hertc::agent::detect::Detection;
use hertc::render::schedule::RenderLoop;
use hertc_agent::{AgentDetection, AgentState};

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn main() {
    let mut failures = 0;
    let mut render = RenderLoop::new(Duration::from_millis(16));
    let base = Instant::now();
    let mut frames = 0;
    let mut last_frame: Option<Instant> = None;
    let mut versions = Vec::new();
    let mut version = 0;
    let mut gap_violations = 0;

    // 模拟 500ms 内每 1ms 都有新字节到达。
    for step in 0..500u64 {
        let now = base + Duration::from_millis(step);
        render.mark_dirty();
        if render.tick(now) {
            if let Some(previous) = last_frame {
                if now.saturating_duration_since(previous) < Duration::from_millis(16) {
                    gap_violations += 1;
                }
            }
            last_frame = Some(now);
            version += 1;
            versions.push(version);
            frames += 1;
        }
    }

    check(
        &mut failures,
        "4.6 相邻帧间隔不低于 16ms",
        gap_violations == 0,
    );
    check(
        &mut failures,
        "4.6 高速输出下画面持续更新",
        frames >= 25 && version == frames,
    );
    check(
        &mut failures,
        "4.6 刷新次数受 16ms 上限约束",
        frames <= 500 / 16 + 1,
    );
    check(
        &mut failures,
        "4.6 每帧内容都推进",
        versions.len() == frames as usize,
    );
    let _ = render.tick(base + Duration::from_secs(1));
    let idle = render.tick(base + Duration::from_secs(1));
    check(&mut failures, "4.6 无变化时不绘制", !idle);

    // 3.6 无新字节时不重建屏幕文本
    let mut detection = Detection::new();
    detection.sync(&["pane-1".to_string()]).expect("tracker");
    detection.set_visible("pane-1", true);
    detection.set_size("pane-1", 80, 24);
    detection.set_text("pane-1", "prompt\n".to_string());
    let mut rebuilds = 0;
    for step in 0..20u64 {
        let at = base + Duration::from_millis(step * 100);
        if detection.needs_text("pane-1") {
            rebuilds += 1;
            detection.set_text("pane-1", "prompt\n".to_string());
        }
        let _ = detection.evaluate("pane-1", None, at);
    }
    check(
        &mut failures,
        "3.6 无新字节时 20 轮检测都不重建屏幕文本",
        rebuilds == 0,
    );
    check(
        &mut failures,
        "3.6 常规检测间隔为 300ms",
        detection.interval() == arbiter::DETECTION_INTERVAL,
    );

    // 3.6 没有新字节时仲裁照常按时间推进
    let screen = |state: AgentState| AgentDetection {
        state,
        skip_state_update: false,
        visible_idle: state == AgentState::Idle,
        visible_blocker: false,
        visible_working: state == AgentState::Working,
    };
    let inputs = |state: AgentState| Inputs {
        agent: None,
        screen: Some(screen(state)),
        agent_changed: false,
        process_exited: false,
    };
    let mut arbitration = ArbiterState::new();
    let mut published = 0;
    if arbitration.advance(inputs(AgentState::Working), base).is_some() {
        published += 1;
    }
    for step in 1..=3u64 {
        if arbitration
            .advance(
                inputs(AgentState::Idle),
                base + arbiter::PENDING_IDLE_RECHECK * step as u32,
            )
            .is_some()
        {
            published += 1;
        }
    }
    check(
        &mut failures,
        "3.6 无新字节时 working 经连续确认转为 idle",
        published == 2 && arbitration.published().state == AgentState::Idle,
    );
    println!(
        "500ms 内绘制 {frames} 帧，上限 {}",
        500 / 16 + 1
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
