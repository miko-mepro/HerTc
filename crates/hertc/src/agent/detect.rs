//! 检测管线：每个 pane 的 OSC 证据、屏幕文本缓存与状态仲裁。
//!
//! 屏幕文本的重建由两个代数决定：自上次重建以来该 pane 喂入的字节数，以及视口
//! 尺寸。两者都没变时复用上次文本，仲裁仍按时间推进。文本来源随可见性切换，
//! 同一时刻一个 pane 只有一个来源。

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hertc_agent::{
    Agent, AgentDetection, AgentState, ForegroundProcess, detect_agent_with_osc, foreground_job,
    identify_agent_in_job, parse_agent_label,
};
use hc_proto::terminal::Terminal;

use crate::agent::arbiter::{self, Inputs, Publish, State as ArbiterState};
use crate::agent::osc::AgentOscTracker;

/// 隐藏 pane 的读取间隔。
pub const HIDDEN_READ_INTERVAL: Duration = Duration::from_secs(1);

/// 隐藏 pane 读失败后的退避上限；连续失败从 `HIDDEN_READ_INTERVAL` 翻倍到它为止。
pub const HIDDEN_READ_FAILED_INTERVAL: Duration = Duration::from_secs(60);

/// 屏幕文本来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextSource {
    /// 可见 pane 的本地 VT 视口文本。
    Local,
    /// 隐藏 pane 经 core 读取的文本。
    Core,
}

/// 优先识别 foreground。Windows 上它可能仍是 pwsh.exe，此时取当前根状态的 app。
pub fn foreground_agent(terminal: &Terminal) -> Option<Agent> {
    foreground_process_agent(terminal).or_else(|| {
        if !terminal.is_live_reporter() {
            return None;
        }
        parse_agent_label(&terminal.status.as_ref()?.app)
    })
}

fn foreground_process_agent(terminal: &Terminal) -> Option<Agent> {
    let foreground = terminal.foreground.as_ref()?;
    let pid = u32::try_from(foreground.pid).ok()?;
    let job = foreground_job(Some(ForegroundProcess::new(
        pid,
        foreground.name.clone(),
        foreground.argv.clone(),
        foreground.cwd.clone(),
    )))?;
    identify_agent_in_job(&job).map(|(agent, _)| agent)
}

/// 自报词表到判定状态的固定映射。
pub fn self_report_state(word: &str) -> AgentState {
    match word {
        "working" => AgentState::Working,
        "blocked" | "error" => AgentState::Blocked,
        "idle" | "done" => AgentState::Idle,
        _ => AgentState::Unknown,
    }
}

/// 自报状态：`status` 存在且 `status_ms` 不早于最近一次屏幕变化。
pub fn self_report(terminal: &Terminal, last_screen_change_ms: u64) -> Option<AgentState> {
    let status = terminal.status.as_ref()?;
    let status_ms = terminal.status_ms?;
    (status_ms >= last_screen_change_ms).then(|| self_report_state(&status.state))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// 一个 pane 的检测证据。
struct PaneTracker {
    osc: Option<AgentOscTracker>,
    arbiter: ArbiterState,
    agent: Option<Agent>,
    source: TextSource,
    bytes_generation: u64,
    size: (u16, u16),
    text_generation: Option<(u64, (u16, u16), TextSource)>,
    text: String,
    output_ms: Option<u64>,
    last_screen_change_ms: u64,
    last_read: Option<Instant>,
    /// 连续读失败的次数；成功一次就归零。
    read_failures: u32,
}

impl PaneTracker {
    fn new() -> Result<Self, hc_vt::Error> {
        Ok(Self {
            osc: Some(AgentOscTracker::new()?),
            arbiter: ArbiterState::new(),
            agent: None,
            source: TextSource::Local,
            bytes_generation: 0,
            size: (0, 0),
            text_generation: None,
            text: String::new(),
            output_ms: None,
            last_screen_change_ms: 0,
            last_read: None,
            read_failures: 0,
        })
    }

    /// 下一次读的时刻：按连续失败次数退避，退避到 `HIDDEN_READ_FAILED_INTERVAL` 为止。
    fn read_interval(&self) -> Duration {
        let shift = self.read_failures.min(6);
        HIDDEN_READ_INTERVAL
            .saturating_mul(1 << shift)
            .min(HIDDEN_READ_FAILED_INTERVAL)
    }

    fn current_generation(&self) -> (u64, (u16, u16), TextSource) {
        (self.bytes_generation, self.size, self.source)
    }

    fn observe_bytes(&mut self, bytes: &[u8]) -> bool {
        self.bytes_generation = self.bytes_generation.wrapping_add(1);
        self.osc.as_mut().is_some_and(|osc| osc.observe(bytes))
    }
}

/// 全部 pane 的检测管线。
pub struct Detection {
    panes: BTreeMap<String, PaneTracker>,
}

impl Detection {
    /// 空管线。
    pub fn new() -> Self {
        Self {
            panes: BTreeMap::new(),
        }
    }

    /// 按结构同步 pane 集合；消失的 pane 连同其证据一起丢弃。
    pub fn sync(&mut self, panes: &[String]) -> Result<(), hc_vt::Error> {
        for pane in panes {
            self.track(pane)?;
        }
        self.panes.retain(|pane, _| panes.contains(pane));
        Ok(())
    }

    pub fn track(&mut self, pane: &str) -> Result<(), hc_vt::Error> {
        if !self.panes.contains_key(pane) {
            self.panes.insert(pane.to_owned(), PaneTracker::new()?);
        }
        Ok(())
    }

    pub fn remove(&mut self, pane: &str) {
        self.panes.remove(pane);
    }

    /// 送入该 pane 的终端字节：喂 OSC 采集并推进字节代数。
    pub fn observe_bytes(&mut self, pane: &str, bytes: &[u8]) {
        let Some(tracker) = self.panes.get_mut(pane) else {
            return;
        };
        if bytes.is_empty() {
            return;
        }
        let now = now_ms();
        if tracker.observe_bytes(bytes) {
            tracker.last_screen_change_ms = now;
        }
        tracker.output_ms = Some(now);
    }

    /// attach 首帧重建文本缓存。状态时效继续以实时输出为准。
    pub fn observe_repaint(&mut self, pane: &str, bytes: &[u8]) {
        if let Some(tracker) = self.panes.get_mut(pane) {
            tracker.observe_bytes(bytes);
            tracker.output_ms = None;
        }
    }

    /// 记录该 pane 的视口尺寸；尺寸变化推进尺寸代数。
    pub fn set_size(&mut self, pane: &str, cols: u16, rows: u16) {
        if let Some(tracker) = self.panes.get_mut(pane) {
            tracker.size = (cols, rows);
        }
    }

    /// 记录可见性；来源切换时丢弃另一种来源留下的文本。
    pub fn set_visible(&mut self, pane: &str, visible: bool) {
        let source = if visible {
            TextSource::Local
        } else {
            TextSource::Core
        };
        if let Some(tracker) = self.panes.get_mut(pane)
            && tracker.source != source
        {
            tracker.source = source;
            tracker.text.clear();
            tracker.text_generation = None;
            tracker.output_ms = None;
        }
    }

    /// 该 pane 当前的文本来源。
    pub fn source(&self, pane: &str) -> Option<TextSource> {
        self.panes.get(pane).map(|tracker| tracker.source)
    }

    /// 该 pane 是否需要重建屏幕文本。
    pub fn needs_text(&self, pane: &str) -> bool {
        match self.panes.get(pane) {
            Some(tracker) => tracker.text_generation != Some(tracker.current_generation()),
            None => false,
        }
    }

    /// 记录调用方重建后的屏幕文本。
    pub fn set_text(&mut self, pane: &str, text: String) {
        if let Some(tracker) = self.panes.get_mut(pane) {
            // OSC 7501 本身随实时输出到达。只有检测所用的屏幕文本或 OSC 证据变化才更新时效。
            if let Some(output_ms) = tracker.output_ms.take()
                && tracker.source == TextSource::Local
                && tracker.text_generation.is_some_and(|(_, size, _)| size == tracker.size)
                && tracker.text != text
            {
                tracker.last_screen_change_ms = output_ms;
            }
            tracker.text_generation = Some(tracker.current_generation());
            tracker.text = text;
        }
    }

    /// 隐藏 pane 是否到了下一次读取时刻。
    ///
    /// 连续失败时按指数退避：从 `HIDDEN_READ_INTERVAL` 翻倍，到 `HIDDEN_READ_FAILED_INTERVAL` 封顶。
    pub fn hidden_read_due(&self, pane: &str, now: Instant) -> bool {
        match self.panes.get(pane) {
            Some(tracker) => tracker
                .last_read
                .is_none_or(|at| now.duration_since(at) >= tracker.read_interval()),
            None => false,
        }
    }

    /// 记录一次隐藏 pane 读取已发出。
    pub fn mark_hidden_read(&mut self, pane: &str, now: Instant) {
        if let Some(tracker) = self.panes.get_mut(pane) {
            tracker.last_read = Some(now);
        }
    }

    /// 记录一次隐藏 pane 读取失败：推高退避并返回连续失败次数。
    ///
    /// 返回 `1` 表示这是第一次失败，调用方只在这一次报错；后续重试静默。
    pub fn mark_hidden_read_failed(&mut self, pane: &str) -> u32 {
        match self.panes.get_mut(pane) {
            Some(tracker) => {
                tracker.read_failures = tracker.read_failures.saturating_add(1);
                tracker.read_failures
            }
            None => 1,
        }
    }

    /// 记录一次隐藏 pane 读取成功：退避归零。
    pub fn mark_hidden_read_ok(&mut self, pane: &str) {
        if let Some(tracker) = self.panes.get_mut(pane) {
            tracker.read_failures = 0;
        }
    }

    /// 该 pane 最近一次判定采用的 agent。
    pub fn agent(&self, pane: &str) -> Option<Agent> {
        self.panes.get(pane).and_then(|tracker| tracker.agent)
    }

    /// 该 pane 的 `working` 转 `idle` 确认是否在进行中；是则下一轮更早到来。
    pub fn pending_idle(&self, pane: &str) -> bool {
        self.panes
            .get(pane)
            .is_some_and(|tracker| tracker.arbiter.pending_idle_active())
    }

    /// 走一轮判定；有新发布时返回它。
    pub fn evaluate(
        &mut self,
        pane: &str,
        terminal: Option<&Terminal>,
        now: Instant,
    ) -> Option<Publish> {
        let tracker = self.panes.get_mut(pane)?;
        let agent = terminal.and_then(foreground_agent);
        let previous = tracker.agent;
        let agent_changed = previous != agent;
        if agent_changed {
            tracker.agent = agent;
            if let Some(osc) = tracker.osc.as_mut() {
                osc.clear();
            }
            tracker.text_generation = None;
        }
        let process_exited = previous.is_some() && agent.is_none();

        if let Some(state) = terminal.and_then(|t| self_report(t, tracker.last_screen_change_ms)) {
            return tracker.arbiter.adopt(state, now);
        }

        if process_exited {
            return tracker.arbiter.advance(
                Inputs {
                    agent,
                    screen: Some(AgentDetection {
                        state: AgentState::Idle,
                        skip_state_update: false,
                        visible_idle: true,
                        visible_blocker: false,
                        visible_working: false,
                    }),
                    agent_changed,
                    process_exited,
                },
                now,
            );
        }

        let (title, progress) = match tracker.osc.as_ref() {
            Some(osc) => (
                osc.title().unwrap_or_default().to_string(),
                osc.progress().unwrap_or_default().to_string(),
            ),
            None => (String::new(), String::new()),
        };
        let detection = detect_agent_with_osc(agent, &tracker.text, &title, &progress);
        let screen = (!detection.skip_state_update).then_some(detection);
        tracker.arbiter.advance(
            Inputs {
                agent,
                screen,
                agent_changed,
                process_exited,
            },
            now,
        )
    }

    /// 已发布的状态。
    pub fn published(&self, pane: &str) -> Option<Publish> {
        self.panes.get(pane).map(|tracker| tracker.arbiter.published())
    }

    /// 该 pane 的检测间隔：待确认空闲时更短。
    pub fn interval(&self) -> Duration {
        if self.panes.values().any(|t| t.arbiter.pending_idle_active()) {
            arbiter::PENDING_IDLE_RECHECK
        } else {
            arbiter::DETECTION_INTERVAL
        }
    }
}

impl Default for Detection {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(fields: serde_json::Value) -> Terminal {
        let mut base = serde_json::json!({
            "address": "t1",
            "labels": {},
            "argv": ["sh"],
            "cwd": "/work",
            "state": "live",
            "created_ms": 1,
            "screen": "exact",
            "cols": 80,
            "rows": 24,
        });
        for (key, value) in fields.as_object().expect("object") {
            base[key] = value.clone();
        }
        serde_json::from_value(base).expect("terminal")
    }

    fn claude_terminal() -> Terminal {
        terminal(serde_json::json!({
            "foreground": {"pid": 42, "name": "claude", "argv": ["claude"], "cwd": "/work"},
        }))
    }

    fn shell_terminal() -> Terminal {
        terminal(serde_json::json!({
            "foreground": {"pid": 42, "name": "bash", "argv": ["bash"], "cwd": "/work"},
        }))
    }

    #[test]
    fn foreground_job_carries_the_leader_only() {
        let detected = foreground_agent(&claude_terminal());
        assert_eq!(detected, Some(Agent::Claude));
        assert_eq!(foreground_agent(&shell_terminal()), None);
        assert_eq!(foreground_agent(&terminal(serde_json::json!({}))), None);
        let foreground = claude_terminal();
        let job = foreground_job(Some(ForegroundProcess::new(
            42,
            "claude",
            vec!["claude".to_string()],
            "/work",
        )))
        .expect("job");
        assert_eq!(job.processes.len(), 1);
        assert_eq!(job.process_group_id, foreground.foreground.expect("fg").pid as u32);
    }

    #[test]
    fn self_report_maps_every_word() {
        assert_eq!(self_report_state("working"), AgentState::Working);
        assert_eq!(self_report_state("blocked"), AgentState::Blocked);
        assert_eq!(self_report_state("error"), AgentState::Blocked);
        assert_eq!(self_report_state("idle"), AgentState::Idle);
        assert_eq!(self_report_state("done"), AgentState::Idle);
        assert_eq!(self_report_state("thinking"), AgentState::Unknown);
    }

    #[test]
    fn self_report_wins_while_its_word_is_current() {
        let record = terminal(serde_json::json!({
            "status": {"state": "blocked"},
            "status_ms": 200,
        }));
        assert_eq!(self_report(&record, 150), Some(AgentState::Blocked));
        assert_eq!(self_report(&record, 250), None);
        assert_eq!(self_report(&record, 200), Some(AgentState::Blocked));
        assert_eq!(self_report(&terminal(serde_json::json!({})), 0), None);
    }

    #[test]
    fn self_report_is_adopted_and_expiry_falls_back_to_the_screen() {
        let now = Instant::now();
        let mut detection = Detection::new();
        detection.sync(&["p1".to_string()]).expect("tracker");

        // 屏幕无 agent，自报 working 生效。
        detection.set_text("p1", "no agent here\n".to_string());
        let reported = terminal(serde_json::json!({
            "status": {"state": "working"},
            "status_ms": now_ms(),
        }));
        detection.observe_bytes("p1", b"x");
        let published = detection
            .evaluate("p1", Some(&reported), now)
            .expect("self report published");
        assert_eq!(published.state, AgentState::Working);

        // 自报早于最近一次屏幕文本变化后，回落到屏幕判定（未知 agent → 未知）。
        let stale = terminal(serde_json::json!({
            "status": {"state": "idle"},
            "status_ms": 1,
        }));
        detection.observe_bytes("p1", b"y");
        detection.set_text("p1", "new screen\n".to_string());
        let published = detection
            .evaluate("p1", Some(&stale), now + Duration::from_millis(300))
            .expect("screen published");
        assert_eq!(published.state, AgentState::Unknown);
    }

    #[test]
    fn error_maps_to_blocked_and_unknown_words_to_unknown() {
        let now = Instant::now();
        let mut detection = Detection::new();
        detection.sync(&["p1".to_string()]).expect("tracker");
        detection.set_text("p1", String::new());

        let error = terminal(serde_json::json!({
            "status": {"state": "error"},
            "status_ms": now_ms(),
        }));
        assert_eq!(
            detection.evaluate("p1", Some(&error), now).map(|p| p.state),
            Some(AgentState::Blocked)
        );

        let odd = terminal(serde_json::json!({
            "status": {"state": "thinking"},
            "status_ms": now_ms(),
        }));
        assert_eq!(
            detection
                .evaluate("p1", Some(&odd), now + Duration::from_millis(300))
                .map(|p| p.state),
            Some(AgentState::Unknown)
        );
    }

    #[test]
    fn text_is_rebuilt_only_for_new_bytes_sizes_or_sources() {
        let mut detection = Detection::new();
        detection.sync(&["p1".to_string()]).expect("tracker");
        assert!(detection.needs_text("p1"));
        detection.set_size("p1", 80, 24);
        detection.set_text("p1", "screen\n".to_string());
        assert!(!detection.needs_text("p1"), "无新字节时复用上次文本");
        detection.observe_bytes("p1", b"more");
        assert!(detection.needs_text("p1"));
        detection.set_text("p1", "screen more\n".to_string());
        assert!(!detection.needs_text("p1"));
        detection.set_size("p1", 100, 24);
        assert!(detection.needs_text("p1"));
    }

    #[test]
    fn one_pane_has_one_text_source_at_a_time() {
        let mut detection = Detection::new();
        detection.sync(&["p1".to_string()]).expect("tracker");
        detection.set_visible("p1", true);
        detection.set_text("p1", "local\n".to_string());
        assert_eq!(detection.source("p1"), Some(TextSource::Local));
        assert!(!detection.needs_text("p1"));

        detection.set_visible("p1", false);
        assert_eq!(detection.source("p1"), Some(TextSource::Core));
        assert!(detection.needs_text("p1"), "切换来源后丢弃旧来源的文本");
        detection.set_text("p1", "core\n".to_string());
        assert!(!detection.needs_text("p1"));

        detection.set_visible("p1", true);
        assert_eq!(detection.source("p1"), Some(TextSource::Local));
        assert!(detection.needs_text("p1"));
    }

    #[test]
    fn hidden_reads_are_due_once_per_second() {
        let now = Instant::now();
        let mut detection = Detection::new();
        detection.sync(&["p1".to_string()]).expect("tracker");
        detection.set_visible("p1", false);
        assert!(detection.hidden_read_due("p1", now));
        detection.mark_hidden_read("p1", now);
        assert!(!detection.hidden_read_due("p1", now + Duration::from_millis(500)));
        assert!(detection.hidden_read_due("p1", now + HIDDEN_READ_INTERVAL));
    }

    #[test]
    fn hidden_read_failures_back_off_up_to_the_cap() {
        let now = Instant::now();
        let mut detection = Detection::new();
        detection.sync(&["p1".to_string()]).expect("tracker");
        detection.set_visible("p1", false);
        detection.mark_hidden_read("p1", now);
        assert_eq!(detection.mark_hidden_read_failed("p1"), 1);
        assert!(
            !detection.hidden_read_due("p1", now + HIDDEN_READ_INTERVAL),
            "失败一次后不再按 1 秒重试"
        );
        assert!(detection.hidden_read_due("p1", now + HIDDEN_READ_INTERVAL * 2));

        for _ in 0..20 {
            detection.mark_hidden_read("p1", now);
            detection.mark_hidden_read_failed("p1");
        }
        assert!(
            !detection.hidden_read_due("p1", now + HIDDEN_READ_FAILED_INTERVAL - Duration::from_secs(1)),
            "退避到上限后不再更早重试"
        );
        assert!(detection.hidden_read_due("p1", now + HIDDEN_READ_FAILED_INTERVAL));
    }

    #[test]
    fn a_successful_hidden_read_clears_the_backoff() {
        let now = Instant::now();
        let mut detection = Detection::new();
        detection.sync(&["p1".to_string()]).expect("tracker");
        detection.set_visible("p1", false);
        detection.mark_hidden_read("p1", now);
        detection.mark_hidden_read_failed("p1");
        detection.mark_hidden_read_failed("p1");
        detection.mark_hidden_read_ok("p1");
        assert!(detection.hidden_read_due("p1", now + HIDDEN_READ_INTERVAL));
    }

    #[test]
    fn agent_leaving_the_foreground_publishes_idle() {
        let now = Instant::now();
        let mut detection = Detection::new();
        detection.sync(&["p1".to_string()]).expect("tracker");
        detection.set_text("p1", "prompt\n".to_string());
        assert!(detection.evaluate("p1", Some(&claude_terminal()), now).is_some());
        let published = detection
            .evaluate("p1", Some(&shell_terminal()), now + Duration::from_millis(300))
            .expect("shell return published");
        assert_eq!(published.state, AgentState::Idle);
        assert!(published.visible_idle);
        assert_eq!(detection.agent("p1"), None);
    }
}
