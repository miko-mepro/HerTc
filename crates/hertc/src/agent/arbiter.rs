//! 状态仲裁：把屏幕判定与进程生命周期合成可发布的状态。
//!
//! 只在状态或可见证据发生变化时产出 [`Publish`]；`working` 转 `idle` 需要连续
//! 确认，agent 刚出现后有一段宽限期，稳定 blocker 信号按固定间隔刷新。
//! 本模块不持有 IO，也不读时钟：时间由调用方传入。

use std::time::{Duration, Instant};

use hertc_agent::{Agent, AgentDetection, AgentState};

/// `working` 转 `idle` 期间的检测间隔。
pub const PENDING_IDLE_RECHECK: Duration = Duration::from_millis(100);
/// `working` 转 `idle` 需要的连续确认次数。
const PENDING_IDLE_CONFIRMATIONS: u8 = 3;
/// 一次 `working` 转 `idle` 确认过程的总时长上限。
const PENDING_IDLE_CAP: Duration = Duration::from_millis(700);
/// 稳定 blocker 信号的重发间隔。
const STABLE_VISIBLE_SIGNAL_REFRESH: Duration = Duration::from_millis(800);
/// agent 出现后不发布屏幕判定的宽限期。
pub const STARTUP_GRACE_WINDOW: Duration = Duration::from_secs(3);
/// 常规检测间隔。
pub const DETECTION_INTERVAL: Duration = Duration::from_millis(300);

/// 一次发布的状态与可见证据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Publish {
    /// 判定出的状态。
    pub state: AgentState,
    /// 屏幕上可见空闲界面。
    pub visible_idle: bool,
    /// 屏幕上可见需要人工输入的界面。
    pub visible_blocker: bool,
    /// 屏幕上可见处理中的界面。
    pub visible_working: bool,
}

impl Publish {
    /// 未知状态，无可见证据。
    pub const fn unknown() -> Self {
        Self {
            state: AgentState::Unknown,
            visible_idle: false,
            visible_blocker: false,
            visible_working: false,
        }
    }

    /// 从屏幕判定取状态，可见证据只在与状态一致时成立。
    pub fn from_detection(detection: AgentDetection) -> Self {
        Self {
            state: detection.state,
            visible_idle: detection.visible_idle && detection.state == AgentState::Idle,
            visible_blocker: detection.visible_blocker && detection.state == AgentState::Blocked,
            visible_working: detection.visible_working && detection.state == AgentState::Working,
        }
    }
}

/// 一轮检测的输入。
#[derive(Debug, Clone, Copy)]
pub struct Inputs {
    /// 当前识别出的 agent。
    pub agent: Option<Agent>,
    /// 屏幕判定；`None` 表示当前屏幕是历史视图，不据此更新状态。
    pub screen: Option<AgentDetection>,
    /// 与本 pane 上一次检测相比 agent 是否变化。
    pub agent_changed: bool,
    /// 前台进程组已回到 shell。
    pub process_exited: bool,
}

/// 一个 pane 的仲裁状态。
#[derive(Debug)]
pub struct State {
    published: Publish,
    pending_idle: PendingIdle,
    grace_until: Option<Instant>,
    last_visible_signal_refresh: Option<Instant>,
}

impl State {
    /// 一个从未发布过的 pane。
    pub fn new() -> Self {
        Self {
            published: Publish::unknown(),
            pending_idle: PendingIdle::default(),
            grace_until: None,
            last_visible_signal_refresh: None,
        }
    }

    /// 最近一次发布的状态。
    pub fn published(&self) -> Publish {
        self.published
    }

    /// `working` 转 `idle` 的确认进行中；期间的检测间隔更短。
    pub fn pending_idle_active(&self) -> bool {
        self.pending_idle.active()
    }

    /// 直接采用程序自报的状态。
    ///
    /// 自报比屏幕判定精确，不经启动宽限与空闲确认；状态变化时才发布。
    pub fn adopt(&mut self, state: AgentState, now: Instant) -> Option<Publish> {
        self.pending_idle.clear();
        let next = Publish {
            state,
            visible_idle: false,
            visible_blocker: false,
            visible_working: false,
        };
        (next != self.published).then(|| self.publish(next, now))
    }

    /// 推进一轮检测；状态或可见证据有变化时返回本次发布。
    pub fn advance(&mut self, inputs: Inputs, now: Instant) -> Option<Publish> {
        if inputs.agent_changed {
            self.pending_idle.clear();
            self.grace_until = inputs.agent.map(|_| now + STARTUP_GRACE_WINDOW);
            if inputs.agent.is_some() {
                return Some(self.publish(Publish::unknown(), now));
            }
            self.last_visible_signal_refresh = None;
        }

        if let Some(until) = self.grace_until {
            if inputs.process_exited {
                self.grace_until = None;
                self.pending_idle.clear();
            } else if now < until {
                self.pending_idle.clear();
                return None;
            } else {
                self.grace_until = None;
                self.pending_idle.clear();
                return None;
            }
        }

        let Some(detection) = inputs.screen else {
            self.pending_idle.clear();
            return None;
        };
        let next = Publish::from_detection(detection);

        if self.pending_idle.should_hold_working_to_idle(
            self.published,
            next,
            inputs.agent_changed,
            inputs.process_exited,
            now,
        ) {
            return None;
        }

        let refresh_due = self.stable_refresh_due(next, now);
        if next == self.published && !inputs.process_exited && !refresh_due {
            return None;
        }
        Some(self.publish(next, now))
    }

    fn publish(&mut self, next: Publish, now: Instant) -> Publish {
        self.published = next;
        self.last_visible_signal_refresh = Some(now);
        next
    }

    /// 持续为真的 blocker 信号需要周期性重发，避免下游把它当作过期。
    fn stable_refresh_due(&self, next: Publish, now: Instant) -> bool {
        let stable_visible_signal = next.visible_blocker && self.published.visible_blocker;
        stable_visible_signal
            && self.last_visible_signal_refresh.is_none_or(|last| {
                now.duration_since(last) >= STABLE_VISIBLE_SIGNAL_REFRESH
            })
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

/// `working` 转 `idle` 的连续确认。
#[derive(Debug, Default)]
struct PendingIdle {
    started_at: Option<Instant>,
    confirmations: u8,
}

impl PendingIdle {
    fn active(&self) -> bool {
        self.started_at.is_some()
    }

    fn clear(&mut self) {
        self.started_at = None;
        self.confirmations = 0;
    }

    fn should_hold_working_to_idle(
        &mut self,
        previous: Publish,
        next: Publish,
        agent_changed: bool,
        process_exited: bool,
        now: Instant,
    ) -> bool {
        let plain_idle = previous.state == AgentState::Working
            && next.state == AgentState::Idle
            && !next.visible_idle
            && !next.visible_blocker
            && !agent_changed
            && !process_exited;

        if !plain_idle {
            self.clear();
            return false;
        }

        let Some(started_at) = self.started_at else {
            self.started_at = Some(now);
            self.confirmations = 0;
            return true;
        };

        if now.duration_since(started_at) >= PENDING_IDLE_CAP {
            self.clear();
            return false;
        }

        self.confirmations = self.confirmations.saturating_add(1);
        if self.confirmations >= PENDING_IDLE_CONFIRMATIONS {
            self.clear();
            return false;
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn working() -> AgentDetection {
        AgentDetection {
            state: AgentState::Working,
            skip_state_update: false,
            visible_idle: false,
            visible_blocker: false,
            visible_working: true,
        }
    }

    fn plain_idle() -> AgentDetection {
        AgentDetection {
            state: AgentState::Idle,
            skip_state_update: false,
            visible_idle: false,
            visible_blocker: false,
            visible_working: false,
        }
    }

    fn visible_idle() -> AgentDetection {
        AgentDetection {
            visible_idle: true,
            ..plain_idle()
        }
    }

    fn blocked() -> AgentDetection {
        AgentDetection {
            state: AgentState::Blocked,
            skip_state_update: false,
            visible_idle: false,
            visible_blocker: true,
            visible_working: false,
        }
    }

    fn inputs(agent: Option<Agent>, screen: Option<AgentDetection>) -> Inputs {
        Inputs {
            agent,
            screen,
            agent_changed: false,
            process_exited: false,
        }
    }

    #[test]
    fn processing_prompt_glimpse_does_not_jitter() {
        let now = Instant::now();
        let mut state = State::new();
        assert_eq!(
            state.advance(inputs(Some(Agent::Claude), Some(working())), now),
            Some(Publish {
                state: AgentState::Working,
                visible_idle: false,
                visible_blocker: false,
                visible_working: true,
            })
        );
        // 形似提示符的一行只是滚屏文本，没有可见空闲界面。
        assert_eq!(
            state.advance(inputs(Some(Agent::Claude), Some(plain_idle())), now),
            None
        );
        assert!(state.pending_idle_active());
        for step in 1..=2 {
            assert_eq!(
                state.advance(
                    inputs(Some(Agent::Claude), Some(plain_idle())),
                    now + PENDING_IDLE_RECHECK * step
                ),
                None
            );
        }
        // 第三次确认才发布空闲。
        assert_eq!(
            state.advance(
                inputs(Some(Agent::Claude), Some(plain_idle())),
                now + PENDING_IDLE_RECHECK * 3
            ),
            Some(Publish {
                state: AgentState::Idle,
                visible_idle: false,
                visible_blocker: false,
                visible_working: false,
            })
        );
    }

    #[test]
    fn continued_output_cancels_the_pending_idle() {
        let now = Instant::now();
        let mut state = State::new();
        state.advance(inputs(Some(Agent::Claude), Some(working())), now);
        state.advance(
            inputs(Some(Agent::Claude), Some(plain_idle())),
            now + PENDING_IDLE_RECHECK,
        );
        assert_eq!(
            state.advance(
                inputs(Some(Agent::Claude), Some(working())),
                now + PENDING_IDLE_RECHECK * 2
            ),
            None,
            "状态未变时不再发布"
        );
        assert!(!state.pending_idle_active());
        assert_eq!(state.published().state, AgentState::Working);
    }

    #[test]
    fn visible_idle_bypasses_the_hold() {
        let now = Instant::now();
        let mut state = State::new();
        state.advance(inputs(Some(Agent::Claude), Some(working())), now);
        assert_eq!(
            state.advance(
                inputs(Some(Agent::Claude), Some(visible_idle())),
                now + PENDING_IDLE_RECHECK
            ),
            Some(Publish {
                state: AgentState::Idle,
                visible_idle: true,
                visible_blocker: false,
                visible_working: false,
            })
        );
    }

    #[test]
    fn startup_grace_withholds_screen_idle() {
        let now = Instant::now();
        let mut state = State::new();
        let mut appeared = inputs(Some(Agent::Codex), Some(plain_idle()));
        appeared.agent_changed = true;
        assert_eq!(
            state.advance(appeared, now),
            Some(Publish::unknown()),
            "agent 出现时先发布未知"
        );
        assert_eq!(
            state.advance(
                inputs(Some(Agent::Codex), Some(visible_idle())),
                now + STARTUP_GRACE_WINDOW - Duration::from_millis(1)
            ),
            None,
            "宽限期内不发布屏幕空闲"
        );
        assert_eq!(
            state.advance(
                inputs(Some(Agent::Codex), Some(visible_idle())),
                now + STARTUP_GRACE_WINDOW
            ),
            None,
            "宽限期结束的当轮只清掉宽限"
        );
        assert_eq!(
            state.advance(
                inputs(Some(Agent::Codex), Some(visible_idle())),
                now + STARTUP_GRACE_WINDOW + DETECTION_INTERVAL
            ),
            Some(Publish {
                state: AgentState::Idle,
                visible_idle: true,
                visible_blocker: false,
                visible_working: false,
            })
        );
    }

    #[test]
    fn stable_blocker_republishes_every_800ms() {
        let now = Instant::now();
        let mut state = State::new();
        assert!(state.advance(inputs(Some(Agent::Claude), Some(blocked())), now).is_some());
        assert_eq!(
            state.advance(
                inputs(Some(Agent::Claude), Some(blocked())),
                now + DETECTION_INTERVAL
            ),
            None
        );
        assert!(
            state
                .advance(
                    inputs(Some(Agent::Claude), Some(blocked())),
                    now + Duration::from_millis(800)
                )
                .is_some(),
            "持续为真的 blocker 每 800ms 重发"
        );
    }

    #[test]
    fn skipped_screen_publishes_nothing() {
        let now = Instant::now();
        let mut state = State::new();
        state.advance(inputs(Some(Agent::Claude), Some(working())), now);
        assert_eq!(
            state.advance(inputs(Some(Agent::Claude), None), now + DETECTION_INTERVAL),
            None
        );
        assert_eq!(state.published().state, AgentState::Working);
    }

    #[test]
    fn unknown_state_carries_no_visible_evidence() {
        let now = Instant::now();
        let mut state = State::new();
        state.advance(inputs(Some(Agent::Claude), Some(working())), now);
        let odd = AgentDetection {
            state: AgentState::Unknown,
            skip_state_update: false,
            visible_idle: true,
            visible_blocker: true,
            visible_working: true,
        };
        assert_eq!(
            state.advance(
                inputs(Some(Agent::Claude), Some(odd)),
                now + DETECTION_INTERVAL
            ),
            Some(Publish::unknown())
        );
    }
}
