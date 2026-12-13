//! 每个 endpoint 的检测节拍与隐藏 pane 读取。

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use hc_proto::terminal::Terminal as TerminalRecord;
use hertc::agent::{AgentBoard, Attention, Detection, TextSource};
use hertc::app::App;
use hertc::endpoint::{ActivateEndpoint, ClientEndpointId, EndpointFocusTarget, EndpointRegistry, EndpointState};
use hertc::notification::{Focus, Observation};
use hertc::runtime::View;
use hertc::workspace::model::Rect;
use hertc_agent::AgentState;
use hertc_engine::terminal::Terminals;
use tokio::sync::mpsc;

use super::{AttachTarget, Attachments, UiEvent, notification_context};

const HIDDEN_READ_ROWS: u16 = 200;
const HIDDEN_READ_TIMEOUT: Duration = Duration::from_secs(5);

struct HiddenRead {
    target: AttachTarget,
    lines: u16,
}

#[derive(Default)]
struct EndpointDetection {
    generation: Option<u64>,
    detection: Detection,
    targets: BTreeMap<String, AttachTarget>,
    pending: BTreeMap<String, AttachTarget>,
    hidden: Option<mpsc::UnboundedSender<HiddenRead>>,
    last_tick: Option<Instant>,
    pending_presentation: BTreeSet<String>,
}

impl EndpointDetection {
    fn set_generation(&mut self, generation: u64, board: &mut AgentBoard) {
        if self.generation == Some(generation) {
            return;
        }
        self.generation = Some(generation);
        self.detection = Detection::new();
        self.pending.clear();
        self.pending_presentation.clear();
        self.hidden = None;
        self.last_tick = None;
        board.reset_completion_baseline();
    }

    /// 记录这一 pane 当前的目标；返回是否丢掉了旧代（调用方要重画）。
    ///
    /// 同一 terminal 的 `created_ms` 只从「未知」收敛到「已知」，已知一侧
    /// 不回退：`observe_bytes` 拿来的是 attach 目标（可能还没看到 record），
    /// `tick` 拿来的是 record 目标（已知）。两者必须收敛成同一个身份，
    /// 否则逐条输出会把检测与 agent 行反复移除重建。
    fn track(
        &mut self,
        target: &AttachTarget,
        board: &mut AgentBoard,
    ) -> Result<bool, hc_vt::Error> {
        let mut changed = false;
        let pane = target.pane.clone();
        let mut target = target.clone();
        if let Some(old) = self.targets.get(&pane) {
            if old.terminal != target.terminal || !old.lifetime_matches(target.created_ms) {
                // 真实换代：终端地址变了，或两侧身份都已知且不同。
                self.detection.remove(&pane);
                changed = board.remove(&pane);
            } else {
                target.created_ms = old.created_ms.or(target.created_ms);
            }
        }
        if self.targets.get(&pane) != Some(&target) {
            self.targets.insert(pane.clone(), target);
        }
        self.detection.track(&pane)?;
        Ok(changed)
    }
}

pub(super) struct Agents {
    pub(super) records: BTreeMap<String, TerminalRecord>,
    endpoints: BTreeMap<ClientEndpointId, EndpointDetection>,
    tx: mpsc::UnboundedSender<UiEvent>,
    pub(super) rx: mpsc::UnboundedReceiver<UiEvent>,
}

impl Agents {
    pub(super) fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            records: BTreeMap::new(),
            endpoints: BTreeMap::new(),
            tx,
            rx,
        }
    }

    pub(super) fn set_records(&mut self, records: Vec<TerminalRecord>) {
        self.records = records
            .into_iter()
            .map(|record| (record.address.clone(), record))
            .collect();
    }

    pub(super) fn observe_bytes(
        &mut self,
        entry: &mut EndpointState,
        target: &AttachTarget,
        bytes: &[u8],
        repaint: bool,
    ) {
        let state = self.endpoints.entry(entry.id.clone()).or_default();
        state.set_generation(entry.generation(), &mut entry.agents);
        if state.track(target, &mut entry.agents).is_ok() {
            state.pending_presentation.insert(target.pane.clone());
            if repaint {
                state.detection.observe_repaint(&target.pane, bytes);
            } else {
                state.detection.observe_bytes(&target.pane, bytes);
            }
        }
    }

    pub(super) fn acknowledge_presented(
        &self,
        entry: &mut EndpointState,
        app: &App<'_>,
        view: &View,
        hits: &hertc::render::hits::Hits,
        attachments: &Attachments,
    ) -> bool {
        let Some(state) = self.endpoints.get(&entry.id) else {
            return false;
        };
        if state.generation != Some(entry.generation())
            || entry.connection().is_none_or(|connection| connection.client().is_closed())
        {
            return false;
        }
        let mut changed = false;
        for (_, pane) in &hits.panes {
            if entry.agents.attention(pane) != Attention::Done
                || state.pending_presentation.contains(pane)
                || view.offset_from_bottom(pane) != 0
                || !hits.pane_visible(pane)
            {
                continue;
            }
            let Some(target) = state.targets.get(pane) else { continue };
            let Some(record) = self.records.get(&target.terminal) else { continue };
            if target.space == app.space()
                && target.tab == app.tab()
                && target.is_current(app, &self.records)
                && record.state == "live"
                && target.lifetime_matches(Some(record.created_ms))
                && attachments.get(&target.terminal).is_some_and(|attach| {
                    attach.ready && attach.target.same_target(target)
                })
            {
                changed |= entry.agents.acknowledge_presented(pane, record);
            }
        }
        changed
    }

    pub(super) fn accept_hidden(
        &mut self,
        entry: &EndpointState,
        app: Option<&App<'_>>,
        target: &AttachTarget,
        generation: u64,
        result: &Result<String, (String, bool)>,
    ) -> bool {
        let Some(state) = self.endpoints.get_mut(&entry.id) else {
            return false;
        };
        if state.generation != Some(generation)
            || state
                .pending
                .get(&target.pane)
                .is_none_or(|pending| !pending.same_target(target))
        {
            return false;
        }
        state.pending.remove(&target.pane);
        if generation != entry.generation()
            || entry
                .connection()
                .is_none_or(|connection| connection.client().is_closed())
            || state
                .targets
                .get(&target.pane)
                .is_none_or(|stored| !stored.same_target(target))
            || state.detection.source(&target.pane) != Some(TextSource::Core)
        {
            return false;
        }
        let Some(snapshot) = &entry.snapshot else {
            return false;
        };
        let workspace = app.map(App::workspace).or(snapshot.workspace.as_ref());
        if workspace
            .and_then(|workspace| workspace.tab(&target.space, &target.tab))
            .and_then(|tab| tab.tree.terminal(&target.pane))
            != Some(target.terminal.as_str())
            || !snapshot.terminals.iter().any(|record| {
                record.address == target.terminal
                    && record.state == "live"
                    && target.lifetime_matches(Some(record.created_ms))
            })
        {
            return false;
        }
        match result {
            Ok(text) => {
                state.detection.mark_hidden_read_ok(&target.pane);
                state.detection.set_text(&target.pane, text.clone());
                true
            }
            Err(_) => state.detection.mark_hidden_read_failed(&target.pane) == 1,
        }
    }

    pub(super) fn tick(
        &mut self,
        endpoints: &mut EndpointRegistry,
        active: &ClientEndpointId,
        app: &App<'_>,
        view: &View,
        rects: &[(String, String, Rect)],
        outer_focus: Focus,
    ) -> (bool, Vec<String>, Vec<Observation>) {
        let now = Instant::now();
        let mut changed = false;
        let mut errors = Vec::new();
        let mut observations = Vec::new();
        for entry in endpoints.entries_mut() {
            let Some(client) = entry
                .connection()
                .map(|connection| connection.client())
                .filter(|client| !client.is_closed())
                .cloned()
            else {
                continue;
            };
            let state = self.endpoints.entry(entry.id.clone()).or_default();
            state.set_generation(entry.generation(), &mut entry.agents);
            if state
                .last_tick
                .is_some_and(|tick| now.duration_since(tick) < state.detection.interval())
            {
                continue;
            }
            state.last_tick = Some(now);
            let Some(snapshot) = &entry.snapshot else {
                continue;
            };
            let current = entry.id == *active;
            let workspace = if current {
                Some(app.workspace())
            } else {
                snapshot.workspace.as_ref()
            };
            let Some(workspace) = workspace else {
                changed |= entry.agents.retain(&[]);
                continue;
            };
            let records: BTreeMap<_, _> = if current {
                self.records
                    .iter()
                    .map(|(address, record)| (address.as_str(), record))
                    .collect()
            } else {
                snapshot
                    .terminals
                    .iter()
                    .map(|record| (record.address.as_str(), record))
                    .collect()
            };
            let hidden = state
                .hidden
                .get_or_insert_with(|| {
                    spawn_hidden_reader(
                        entry.id.clone(),
                        entry.generation(),
                        client,
                        self.tx.clone(),
                    )
                })
                .clone();
            let mut panes = Vec::new();
            for pane in workspace.ordered_panes() {
                let Some(record) = records
                    .get(pane.terminal)
                    .filter(|record| record.state == "live")
                else {
                    continue;
                };
                let target = AttachTarget {
                    space: pane.space.to_owned(),
                    tab: pane.tab.to_owned(),
                    pane: pane.pane.to_owned(),
                    terminal: pane.terminal.to_owned(),
                    created_ms: Some(record.created_ms),
                    popup: false,
                };
                match state.track(&target, &mut entry.agents) {
                    Ok(replaced) => changed |= replaced,
                    Err(error) => {
                        errors.push(format!("agent 检测：{error}"));
                        continue;
                    }
                }
                panes.push(target.pane.clone());
                let pane = pane.pane;
                let content = current
                    .then(|| {
                        rects
                            .iter()
                            .find(|(id, terminal, _)| id == pane && terminal == &target.terminal)
                    })
                    .flatten()
                    .map(|(_, _, rect)| rect);
                let visible = content.is_some();
                state.detection.set_visible(pane, visible);
                let (cols, rows) =
                    content.map_or((record.cols, record.rows), |rect| (rect.w, rect.h));
                state.detection.set_size(pane, cols, rows);
                if visible && state.detection.needs_text(pane) {
                    match view.screen_text(pane) {
                        Some(Ok(text)) => state.detection.set_text(pane, text),
                        Some(Err(error)) => {
                            errors.push(format!("{pane}：屏幕文本读取失败 {error}"))
                        }
                        None => {}
                    }
                }
                let publish = state.detection.evaluate(pane, Some(record), now);
                let agent = state.detection.agent(pane);
                if !visible
                    && (agent.is_some() || record.status.is_some())
                    && !state.pending.contains_key(pane)
                    && state.detection.hidden_read_due(pane, now)
                {
                    state.detection.mark_hidden_read(pane, now);
                    if hidden
                        .send(HiddenRead {
                            target: target.clone(),
                            lines: rows,
                        })
                        .is_ok()
                    {
                        state.pending.insert(target.pane.clone(), target.clone());
                    }
                }
                let previous = entry.agents.get(pane).map(|entry| entry.state);
                let status = publish
                    .map(|publish| publish.state)
                    .or(previous)
                    .unwrap_or(AgentState::Unknown);
                let updated = entry.agents.update_from_record(pane, agent, status, record, now);
                changed |= updated;
                changed |= state.pending_presentation.remove(pane)
                    && entry.agents.attention(pane) == Attention::Done;
                entry.agents.set_visible(pane, visible);
                if updated
                    && let Some(context) = notification_context(workspace, &target.space, &target.tab)
                {
                    observations.push(Observation {
                        target: ActivateEndpoint {
                            id: entry.id.clone(),
                            target: Some(EndpointFocusTarget::Pane {
                                space: target.space,
                                tab: target.tab,
                                pane: target.pane,
                                terminal: target.terminal,
                                created_ms: target.created_ms,
                            }),
                        },
                        context,
                        agent,
                        previous: previous.unwrap_or(status),
                        current: status,
                        target_active: visible,
                        focus: outer_focus,
                        now,
                    });
                }
            }
            state.targets.retain(|pane, _| panes.contains(pane));
            state.pending.retain(|pane, _| panes.contains(pane));
            state.pending_presentation.retain(|pane| panes.contains(pane));
            let _ = state.detection.sync(&panes);
            changed |= entry.agents.retain(&panes);
        }
        (changed, errors, observations)
    }
}

fn spawn_hidden_reader(
    endpoint: ClientEndpointId,
    generation: u64,
    client: hc_proto::client::Client,
    tx: mpsc::UnboundedSender<UiEvent>,
) -> mpsc::UnboundedSender<HiddenRead> {
    let (send, mut requests) = mpsc::unbounded_channel::<HiddenRead>();
    tokio::spawn(async move {
        let terminals = Terminals::new(&client);
        while let Some(request) = requests.recv().await {
            let lines = u64::from(request.lines.min(HIDDEN_READ_ROWS));
            let read = terminals.read(&request.target.terminal, lines);
            let result = match tokio::time::timeout(HIDDEN_READ_TIMEOUT, read).await {
                Ok(Ok(result)) => Ok(result.text),
                Ok(Err(error)) => Err((error.to_string(), error.is_not_found())),
                Err(_) => Err(("terminal.read 超时".into(), false)),
            };
            if tx
                .send(UiEvent::HiddenRead {
                    endpoint: endpoint.clone(),
                    generation,
                    target: request.target,
                    result,
                })
                .is_err()
            {
                return;
            }
        }
    });
    send
}
