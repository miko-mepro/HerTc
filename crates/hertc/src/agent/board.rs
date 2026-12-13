//! 检测结果板：每个 pane 的 agent、状态与是否已被人看过。
//!
//! 已查看状态随当前终端和完成证据更新。绘制成功后才确认当次呈现的状态。

use std::collections::BTreeMap;
use std::time::Instant;

use hc_proto::terminal::{Status, Terminal};
use hertc_agent::{Agent, AgentState};

/// 注意力优先级：聚合取其中最高者。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Attention {
    /// 未知 agent。
    Unknown,
    /// 已查看的空闲。
    Idle,
    /// 正在处理。
    Working,
    /// 已完成但还没看过。
    Done,
    /// 在等人回答。
    Blocked,
}

impl Attention {
    /// 数值越大越需要人关注。
    pub fn rank(self) -> u8 {
        match self {
            Attention::Unknown => 0,
            Attention::Idle => 1,
            Attention::Working => 2,
            Attention::Done => 3,
            Attention::Blocked => 4,
        }
    }
}

/// 一个 pane 的检测结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneAgent {
    /// 识别出的 agent；`None` 为未知。
    pub agent: Option<Agent>,
    /// 已发布的判定状态。
    pub state: AgentState,
    /// 该 pane 当前是否可见（属于正在看的 tab）。
    pub visible: bool,
    /// 当前状态是否已经被人看过。
    pub seen: bool,
    /// 最近一次状态或 agent 变化的时刻。
    pub changed_at: Instant,
    observed_work: bool,
    completion: Option<RecordCompletion>,
}

impl PaneAgent {
    /// 该 pane 的注意力优先级。
    pub fn attention(&self) -> Attention {
        match self.state {
            AgentState::Blocked => Attention::Blocked,
            AgentState::Working => Attention::Working,
            AgentState::Idle if self.seen => Attention::Idle,
            AgentState::Idle => Attention::Done,
            AgentState::Unknown => Attention::Unknown,
        }
    }
}

// 完成 ordinal 与 turn 都只在各自的终端生命周期内比较。
#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordCompletion {
    created_ms: u64,
    activity: Option<(String, String, u64)>,
    current: BTreeMap<String, u64>,
    acknowledged: BTreeMap<String, u64>,
    seen_turn: Option<u64>,
    baseline_pending: bool,
}

fn completed(status: Option<&Status>) -> bool {
    status.is_some_and(|status| matches!(status.state.as_str(), "idle" | "done"))
}

impl RecordCompletion {
    fn new(terminal: &Terminal) -> Self {
        let (current, activity) = match &terminal.activity {
            Some(activity) => {
                let current = activity.records.iter().filter_map(|(id, clock)| {
                    let status = if id.is_empty() {
                        terminal.status.as_ref()
                    } else {
                        terminal.records.get(id)
                    };
                    completed(status).then_some((id.clone(), clock.completion_ordinal?))
                }).collect();
                let domain = (activity.core_id.clone(), activity.epoch.clone(), activity.scope);
                (current, Some(domain))
            }
            None => {
                let current = (completed(terminal.status.as_ref()) && terminal.turn > 0)
                    .then(|| (String::new(), terminal.turn))
                    .into_iter()
                    .collect();
                (current, None)
            }
        };
        let seen_turn = activity.is_none()
            .then(|| terminal.labels.get("herdr.seen")?.parse().ok())
            .flatten();
        Self {
            created_ms: terminal.created_ms,
            activity,
            acknowledged: BTreeMap::new(),
            current,
            seen_turn,
            baseline_pending: false,
        }
    }

    fn same_lifetime(&self, other: &Self) -> bool {
        self.created_ms == other.created_ms && self.activity == other.activity
    }

    fn observe(&mut self, previous: Option<&Self>, terminal: &Terminal) {
        if let Some(previous) =
            previous.filter(|previous| !previous.baseline_pending && self.same_lifetime(previous))
        {
            self.acknowledged.clone_from(&previous.acknowledged);
            self.acknowledged.retain(|id, _| {
                if id.is_empty() {
                    terminal.status.is_some()
                } else {
                    terminal.records.contains_key(id)
                }
            });
        } else {
            self.acknowledge();
            if self.activity.is_none() && terminal.status.is_some() {
                self.acknowledged.insert(String::new(), terminal.turn);
            }
        }
    }

    fn unread(&self) -> bool {
        self.current.iter().any(|(id, ordinal)| {
            self.acknowledged.get(id).is_none_or(|seen| seen < ordinal)
                && !(id.is_empty() && self.seen_turn.is_some_and(|seen| seen >= *ordinal))
        })
    }

    fn acknowledge(&mut self) {
        for (id, ordinal) in &self.current {
            let seen = self.acknowledged.entry(id.clone()).or_default();
            *seen = (*seen).max(*ordinal);
        }
    }
}

/// 全部 pane 的检测结果。
#[derive(Debug, Default)]
pub struct AgentBoard {
    panes: BTreeMap<String, PaneAgent>,
}

impl AgentBoard {
    /// 空板。
    pub fn new() -> Self {
        Self::default()
    }

    /// 下次同步重建完成基线，保留断线前同一状态的变化时间。
    pub fn reset_completion_baseline(&mut self) {
        for entry in self.panes.values_mut() {
            if let Some(completion) = &mut entry.completion {
                completion.baseline_pending = true;
            }
            entry.observed_work = false;
        }
    }

    /// 写入使用本地检测证据的 pane 状态。
    /// 返回本轮是否发生了可见变化。
    pub fn update(
        &mut self,
        pane: &str,
        agent: Option<Agent>,
        state: AgentState,
        now: Instant,
    ) -> bool {
        self.update_state(pane, agent, state, None, now)
    }

    /// 用当前终端记录核对完成证据。
    pub fn update_from_record(
        &mut self,
        pane: &str,
        agent: Option<Agent>,
        state: AgentState,
        terminal: &Terminal,
        now: Instant,
    ) -> bool {
        self.update_state(pane, agent, state, Some(terminal), now)
    }

    fn update_state(
        &mut self,
        pane: &str,
        agent: Option<Agent>,
        state: AgentState,
        terminal: Option<&Terminal>,
        now: Instant,
    ) -> bool {
        let inserted = !self.panes.contains_key(pane);
        let entry = self.panes.entry(pane.to_owned()).or_insert_with(|| PaneAgent {
            agent: None,
            state: AgentState::Unknown,
            visible: false,
            seen: true,
            changed_at: now,
            observed_work: false,
            completion: None,
        });
        let mut completion = terminal.map(RecordCompletion::new);
        if let (Some(completion), Some(terminal)) = (&mut completion, terminal) {
            completion.observe(entry.completion.as_ref(), terminal);
        }
        let same_lifetime = match (&completion, &entry.completion) {
            (Some(current), Some(previous)) => current.same_lifetime(previous),
            (None, None) => true,
            _ => false,
        };
        let unchanged = same_lifetime && entry.agent == agent && entry.state == state;
        let observed_work = agent.is_some() && (state == AgentState::Working
            || same_lifetime && entry.agent == agent && entry.observed_work);
        let seen = match state {
            AgentState::Idle if terminal.is_some_and(|terminal| {
                terminal.status.is_some() || terminal.activity.is_some()
            }) => completion.as_ref().is_none_or(|completion| !completion.unread()),
            AgentState::Idle if unchanged => entry.seen,
            AgentState::Idle => !observed_work,
            AgentState::Unknown => true,
            _ => unchanged && entry.seen,
        };
        let new_completion = completion.as_ref().is_some_and(|current| {
            current.unread() && entry.completion.as_ref().is_none_or(|old| old.current != current.current)
        });
        let changed = inserted || !unchanged || entry.seen != seen || new_completion;
        entry.agent = agent;
        entry.state = state;
        entry.seen = seen;
        entry.observed_work = observed_work && matches!(state, AgentState::Working | AgentState::Blocked);
        entry.completion = completion;
        if changed {
            entry.changed_at = now;
        }
        changed
    }

    /// 标记一个 pane 的可见性。
    pub fn set_visible(&mut self, pane: &str, visible: bool) {
        if let Some(entry) = self.panes.get_mut(pane) {
            entry.visible = visible;
        }
    }

    /// 确认调用方已呈现的状态；返回标记是否变化。
    pub fn observe_focus(&mut self, pane: &str) -> bool {
        match self.panes.get_mut(pane) {
            Some(entry) if !entry.seen => {
                if let Some(completion) = &mut entry.completion {
                    completion.acknowledge();
                }
                entry.seen = true;
                true
            }
            _ => false,
        }
    }

    /// 仅确认与刚才的画面同属一份当前终端记录的完成。
    pub fn acknowledge_presented(&mut self, pane: &str, terminal: &Terminal) -> bool {
        let Some(entry) = self.panes.get(pane).filter(|entry| entry.attention() == Attention::Done) else {
            return false;
        };
        let current = RecordCompletion::new(terminal);
        if entry.completion.as_ref().is_none_or(|presented| {
            presented.baseline_pending
                || !presented.same_lifetime(&current)
                || presented.current != current.current
                || presented.seen_turn != current.seen_turn
                || current.current.is_empty() && terminal.status.is_some()
        }) {
            return false;
        }
        self.observe_focus(pane)
    }

    /// 一个 pane 的结果。
    pub fn get(&self, pane: &str) -> Option<&PaneAgent> {
        self.panes.get(pane)
    }

    /// 全部 pane 的结果。
    pub fn panes(&self) -> impl Iterator<Item = (&String, &PaneAgent)> {
        self.panes.iter()
    }

    /// 一个 pane 的注意力优先级；未知 pane 视为未知。
    pub fn attention(&self, pane: &str) -> Attention {
        self.panes
            .get(pane)
            .map(PaneAgent::attention)
            .unwrap_or(Attention::Unknown)
    }

    /// 一组 pane 的聚合：取注意力优先级最高者；空集合为未知。
    pub fn aggregate<'a>(&self, panes: impl IntoIterator<Item = &'a str>) -> Attention {
        panes
            .into_iter()
            .map(|pane| self.attention(pane))
            .max()
            .unwrap_or(Attention::Unknown)
    }

    /// 只保留给定 pane 的结果。
    pub fn retain(&mut self, panes: &[String]) -> bool {
        let before = self.panes.len();
        self.panes.retain(|pane, _| panes.contains(pane));
        self.panes.len() != before
    }

    pub fn remove(&mut self, pane: &str) -> bool {
        self.panes.remove(pane).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board_with(entries: &[(&str, Option<Agent>, AgentState, bool)]) -> AgentBoard {
        let now = Instant::now();
        let mut board = AgentBoard::new();
        for (pane, agent, state, seen) in entries {
            board.update(pane, *agent, *state, now);
            if *seen {
                board.observe_focus(pane);
            } else if !matches!(state, AgentState::Working | AgentState::Blocked) {
                // 让"完成未查看"来自一次真实的状态变化。
                board.update(pane, *agent, AgentState::Working, now);
                board.update(pane, *agent, *state, now);
            }
        }
        board
    }

    #[test]
    fn focus_marks_seen_and_state_change_clears_it() {
        let now = Instant::now();
        let mut board = AgentBoard::new();
        assert!(board.update("p1", Some(Agent::Claude), AgentState::Working, now));
        assert!(!board.get("p1").expect("pane").seen);
        board.observe_focus("p1");
        assert!(board.get("p1").expect("pane").seen);
        assert_eq!(board.attention("p1"), Attention::Working);

        assert!(board.update("p1", Some(Agent::Claude), AgentState::Idle, now));
        assert!(!board.get("p1").expect("pane").seen);
        assert_eq!(board.attention("p1"), Attention::Done);

        board.observe_focus("p1");
        assert_eq!(board.attention("p1"), Attention::Idle);
    }

    #[test]
    fn unchanged_state_keeps_the_seen_mark() {
        let now = Instant::now();
        let mut board = AgentBoard::new();
        board.update("p1", Some(Agent::Claude), AgentState::Idle, now);
        board.observe_focus("p1");
        assert!(!board.update("p1", Some(Agent::Claude), AgentState::Idle, now));
        assert!(board.get("p1").expect("pane").seen);
    }

    #[test]
    fn aggregate_prefers_the_highest_attention() {
        let board = board_with(&[
            ("a", Some(Agent::Claude), AgentState::Idle, true),
            ("b", None, AgentState::Unknown, false),
            ("c", Some(Agent::Codex), AgentState::Blocked, false),
        ]);
        assert_eq!(board.aggregate(["a", "b", "c"]), Attention::Blocked);
    }

    #[test]
    fn unknown_does_not_cover_a_known_idle() {
        let board = board_with(&[
            ("shell", None, AgentState::Unknown, false),
            ("agent", Some(Agent::Claude), AgentState::Idle, true),
        ]);
        assert_eq!(board.aggregate(["shell", "agent"]), Attention::Idle);
    }

    #[test]
    fn aggregate_falls_back_after_the_pane_is_seen() {
        let board = board_with(&[
            ("done", Some(Agent::Claude), AgentState::Idle, false),
            ("shell", None, AgentState::Unknown, false),
        ]);
        assert_eq!(board.aggregate(["done", "shell"]), Attention::Done);
        let seen = board_with(&[("done", Some(Agent::Claude), AgentState::Idle, true)]);
        assert_eq!(seen.aggregate(["done"]), Attention::Idle);
    }

    #[test]
    fn empty_aggregate_is_unknown() {
        let board = AgentBoard::new();
        assert_eq!(board.aggregate(std::iter::empty()), Attention::Unknown);
    }

    #[test]
    fn visible_and_retain_track_the_workspace() {
        let now = Instant::now();
        let mut board = AgentBoard::new();
        board.update("p1", Some(Agent::Claude), AgentState::Idle, now);
        board.update("p2", None, AgentState::Unknown, now);
        board.set_visible("p1", true);
        assert!(board.get("p1").expect("pane").visible);
        assert!(!board.get("p2").expect("pane").visible);
        board.retain(&["p1".to_string()]);
        assert!(board.get("p2").is_none());
    }

    #[test]
    fn attention_ranks_follow_the_spec_order() {
        assert!(Attention::Blocked.rank() > Attention::Done.rank());
        assert!(Attention::Done.rank() > Attention::Working.rank());
        assert!(Attention::Working.rank() > Attention::Idle.rank());
        assert!(Attention::Idle.rank() > Attention::Unknown.rank());
    }
}
