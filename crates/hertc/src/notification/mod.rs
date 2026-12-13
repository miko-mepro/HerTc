//! 通知：由 agent 状态迁移合成提示，按抑制规则与配置决定投递，并维护卡片队列。
//!
//! 时间一律由调用方传入，判定与队列因此能在没有终端与 core 的情况下验证。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use hertc_agent::{agent_label, Agent, AgentState};

use crate::config::{Sound, Toast, ToastDelivery};
use crate::endpoint::ActivateEndpoint;

/// 通知种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// agent 在等人工回答。
    NeedsAttention,
    /// agent 结束了一轮工作。
    Finished,
}

/// 外层终端的焦点事实。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// 收不到焦点事件。
    Unknown,
    /// 外层终端有焦点。
    Focused,
    /// 外层终端失焦。
    Unfocused,
}

/// 一个 pane 当前的状态与是否已被人看过。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneState {
    /// 已发布的判定状态。
    pub state: AgentState,
    /// 当前状态是否已经被人看过。
    pub seen: bool,
}

/// 通知正文需要的结构上下文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    /// space 的显示名。
    pub space_label: String,
    /// space 的序号，从 1 起。
    pub space_index: usize,
    /// tab 的显示名；space 只有一个 tab 时为 `None`。
    pub tab_label: Option<String>,
}

/// 一次 agent 状态迁移。
#[derive(Debug, Clone)]
pub struct Observation {
    /// 状态变化时的 endpoint、pane 和终端身份。
    pub target: ActivateEndpoint,
    /// 结构上下文。
    pub context: Context,
    /// 识别出的 agent。
    pub agent: Option<Agent>,
    /// 迁移前状态。
    pub previous: AgentState,
    /// 迁移后状态。
    pub current: AgentState,
    /// 该 pane 是否属于当前聚焦 tab。
    pub target_active: bool,
    /// 外层终端焦点事实。
    pub focus: Focus,
    /// 事件时刻。
    pub now: Instant,
}

/// 一张待显示的卡片。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// 本次通知的标识，用于匹配点击的画面与异步激活结果。
    pub id: u64,
    /// 种类。
    pub kind: Kind,
    /// 标题，如 `claude needs attention`。
    pub title: String,
    /// 正文，如 `core · 2 · dev`。
    pub body: Option<String>,
    /// 通知对应的原始目标。
    pub target: ActivateEndpoint,
}

/// 一次要做的投递。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// 画面需要重绘。
    Repaint,
    /// 写外层终端的通知序列。
    Terminal {
        /// 标题。
        title: String,
        /// 正文。
        body: Option<String>,
    },
    /// 调桌面通知。
    System {
        /// 标题。
        title: String,
        /// 正文。
        body: Option<String>,
    },
    /// 播放声音。
    Sound {
        /// 声音对应的种类。
        kind: Kind,
        /// 触发它的 agent。
        agent: Option<Agent>,
    },
}

/// 排队上限：可见卡片之后最多容纳的条数。
const MAX_QUEUED: usize = 8;
/// 完成证据的总等待上限。
const EVIDENCE_WINDOW: Duration = Duration::from_secs(1);
/// 完成证据的复查间隔。
const RECHECK_INTERVAL: Duration = Duration::from_millis(50);

/// 一张正在显示的卡片及其到期时刻。
#[derive(Debug)]
struct Shown {
    card: Card,
    deadline: Instant,
}

/// `finished` 的完成证据等待窗口。
#[derive(Debug, Clone, Copy)]
struct Evidence {
    expires_at: Instant,
}

/// 已产生、等待延迟或完成证据复查的通知。
#[derive(Debug)]
struct Pending {
    card: Card,
    agent: Option<Agent>,
    target_active: bool,
    focus: Focus,
    deadline: Instant,
    evidence: Option<Evidence>,
}

/// 通知的判定与队列；配置热重载通过 [`Policy::reconfigure`] 生效。
#[derive(Debug)]
pub struct Policy {
    toast: Toast,
    sound: Sound,
    shown: Option<Shown>,
    queued: VecDeque<Card>,
    pending: Vec<Pending>,
    next_id: u64,
    /// 最近一次由调用方传入的时刻；`retain`/`clear_pane` 提升排队卡片时沿用它。
    clock: Option<Instant>,
}

impl Policy {
    /// 以一份配置建策略。
    pub fn new(toast: &Toast, sound: &Sound) -> Self {
        Self {
            toast: toast.clone(),
            sound: sound.clone(),
            shown: None,
            queued: VecDeque::new(),
            pending: Vec::new(),
            next_id: 1,
            clock: None,
        }
    }

    /// 应用热重载后的配置。
    pub fn reconfigure(&mut self, toast: &Toast, sound: &Sound) {
        self.toast = toast.clone();
        self.sound = sound.clone();
    }

    /// 处理一次迁移。
    pub fn observe(&mut self, observation: Observation) -> Vec<Effect> {
        let Observation {
            target,
            context,
            agent,
            previous,
            current,
            target_active,
            focus,
            now,
        } = observation;
        let Some(agent) = agent else {
            return Vec::new();
        };
        let Some(kind) = transition_kind(previous, current) else {
            return Vec::new();
        };
        let title = format!(
            "{} {}",
            agent_label(agent),
            match kind {
                Kind::NeedsAttention => "needs attention",
                Kind::Finished => "finished",
            }
        );
        let card = Card {
            id: self.next_id,
            kind,
            title,
            body: Some(body(&context)),
            target,
        };
        self.next_id = self.next_id.wrapping_add(1);

        let mut repaint = self.expire(now);
        // 同一目标的新通知替换它的可见卡片、排队项与尚未投递的通知。
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.card.target == card.target)
        {
            self.shown = None;
            self.promote(now);
            repaint = true;
        }
        self.queued.retain(|queued| queued.target != card.target);
        self.pending.retain(|pending| pending.card.target != card.target);

        let deadline = after(now, Duration::from_secs(self.toast.delay_seconds));
        let evidence = (kind == Kind::Finished).then(|| Evidence {
            expires_at: after(now, EVIDENCE_WINDOW),
        });
        let entry = Pending {
            card,
            agent: Some(agent),
            target_active,
            focus,
            deadline,
            evidence,
        };
        let mut effects = Vec::new();
        if deadline == now && evidence.is_none() {
            self.emit(entry, now, &mut repaint, &mut effects);
        } else {
            self.pending.push(entry);
        }
        if repaint {
            effects.push(Effect::Repaint);
        }
        effects
    }

    /// 下一次需要推进的时刻。
    pub fn next_deadline(&self) -> Option<Instant> {
        self.shown
            .as_ref()
            .map(|shown| shown.deadline)
            .into_iter()
            .chain(self.pending.iter().map(|pending| pending.deadline))
            .min()
    }

    /// 正在显示的卡片。
    pub fn visible(&self) -> Option<&Card> {
        self.shown.as_ref().map(|shown| &shown.card)
    }

    /// 显示目标后确认本次操作对应的卡片，让下一条上位。
    pub fn focus_target(&mut self, id: u64, now: Instant) -> Option<ActivateEndpoint> {
        if self.shown.as_ref()?.card.id != id {
            return None;
        }
        let shown = self.shown.take()?;
        self.clock = Some(now);
        self.promote(now);
        Some(shown.card.target)
    }

    /// 只保留这些目标的通知。
    pub fn retain(&mut self, targets: &[ActivateEndpoint]) {
        self.retain_targets(|target| targets.contains(target));
    }

    /// 丢弃指定目标的通知。
    pub fn clear_target(&mut self, target: &ActivateEndpoint) {
        self.retain_targets(|candidate| candidate != target);
    }

    fn retain_targets(&mut self, keep: impl Fn(&ActivateEndpoint) -> bool) {
        let keep = |card: &Card| keep(&card.target);
        self.pending.retain(|pending| keep(&pending.card));
        self.queued.retain(|card| keep(card));
        if self.shown.as_ref().is_some_and(|shown| !keep(&shown.card)) {
            self.shown = None;
            if let Some(now) = self.clock {
                self.promote(now);
            }
        }
    }

    fn expire(&mut self, now: Instant) -> bool {
        self.clock = Some(now);

        if self
            .shown
            .as_ref()
            .is_some_and(|shown| now >= shown.deadline)
        {
            self.shown = None;
            self.promote(now);
            return true;
        }
        false
    }

    /// 以目标当前的完成证据、显示状态和宿主焦点投递到期通知。
    pub fn tick(
        &mut self,
        state: &dyn Fn(&ActivateEndpoint) -> Option<PaneState>,
        presentation: &dyn Fn(&ActivateEndpoint) -> Option<(bool, Focus)>,
        now: Instant,
    ) -> Vec<Effect> {
        let mut repaint = self.expire(now);
        let mut effects = Vec::new();
        let pending = std::mem::take(&mut self.pending);
        let mut keep = Vec::new();
        for mut entry in pending {
            if entry.deadline > now {
                keep.push(entry);
                continue;
            }
            if let Some(evidence) = entry.evidence {
                match state(&entry.card.target) {
                    Some(PaneState {
                        state: AgentState::Idle,
                        seen: false,
                    }) => {}
                    Some(PaneState {
                        state: AgentState::Working,
                        ..
                    }) if now < evidence.expires_at => {
                        entry.deadline = after(now, RECHECK_INTERVAL).min(evidence.expires_at);
                        keep.push(entry);
                        continue;
                    }
                    _ => continue,
                }
            }
            if let Some((active, focus)) = presentation(&entry.card.target) {
                entry.target_active = active;
                entry.focus = focus;
            }
            self.emit(entry, now, &mut repaint, &mut effects);
        }
        self.pending = keep;
        if repaint {
            effects.push(Effect::Repaint);
        }
        effects
    }

    /// 按种类与抑制规则产出一条通知的全部投递。
    fn emit(
        &mut self,
        entry: Pending,
        now: Instant,
        repaint: &mut bool,
        effects: &mut Vec<Effect>,
    ) {
        let suppress_external = entry.target_active && entry.focus != Focus::Unfocused;
        if self.sound.allows(entry.agent) {
            let play = match entry.card.kind {
                Kind::NeedsAttention => true,
                Kind::Finished => !suppress_external,
            };
            if play {
                effects.push(Effect::Sound {
                    kind: entry.card.kind,
                    agent: entry.agent,
                });
            }
        }

        match self.toast.delivery {
            ToastDelivery::Off => {}
            ToastDelivery::Herdr => {
                if !entry.target_active && self.show_or_queue(entry.card, now) {
                    *repaint = true;
                }
            }
            ToastDelivery::Terminal => {
                if !suppress_external {
                    effects.push(Effect::Terminal {
                        title: entry.card.title,
                        body: entry.card.body,
                    });
                }
            }
            ToastDelivery::System => {
                if !suppress_external {
                    effects.push(Effect::System {
                        title: entry.card.title,
                        body: entry.card.body,
                    });
                }
            }
        }
    }

    /// 没有可见卡片就直接显示，否则排队；返回可见卡片是否发生变化。
    fn show_or_queue(&mut self, card: Card, now: Instant) -> bool {
        if self.shown.is_none() {
            let deadline = after(now, display_duration(card.kind));
            self.shown = Some(Shown { card, deadline });
            return true;
        }
        if self.queued.len() >= MAX_QUEUED {
            self.queued.pop_front();
        }
        self.queued.push_back(card);
        false
    }

    /// 让排队最久的一条上位。
    fn promote(&mut self, now: Instant) {
        let Some(card) = self.queued.pop_front() else {
            return;
        };
        let deadline = after(now, display_duration(card.kind));
        self.shown = Some(Shown { card, deadline });
    }
}

/// 状态迁移对应的通知种类；同值重复与其余迁移不产生通知。
fn transition_kind(previous: AgentState, current: AgentState) -> Option<Kind> {
    if previous == current {
        return None;
    }
    match current {
        AgentState::Blocked => Some(Kind::NeedsAttention),
        AgentState::Idle if previous == AgentState::Working => Some(Kind::Finished),
        _ => None,
    }
}

/// 通知正文：space 名、space 序号，多个 tab 时再追加 tab 名。
fn body(context: &Context) -> String {
    let mut body = format!("{} · {}", context.space_label, context.space_index);
    if let Some(tab) = &context.tab_label {
        body.push_str(" · ");
        body.push_str(tab);
    }
    body
}

/// 卡片的显示时长。
fn display_duration(kind: Kind) -> Duration {
    Duration::from_secs(match kind {
        Kind::NeedsAttention => 8,
        Kind::Finished => 5,
    })
}

/// 从 `now` 前进一段时长；超出可表示范围时停在 `now`。
fn after(now: Instant, duration: Duration) -> Instant {
    now.checked_add(duration).unwrap_or(now)
}
