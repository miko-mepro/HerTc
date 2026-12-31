use std::sync::Arc;
use std::time::Duration;

use hc_proto::doc::DocGetResult;
use hc_proto::endpoint::Endpoint;
use hc_proto::events::{EventParams, ServerNotification, event_kind};
use hc_proto::machine::MachineView;
use hc_proto::terminal::Terminal;
use hertc_engine::document::Documents;
use hertc_engine::events::Events;
use hertc_engine::reconnect::{Attempt, Reconnect};
use hertc_engine::session::{self, Connection};
use hertc_engine::terminal::Terminals;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinSet;

use super::{EndpointCatalog, ProfileId};
use crate::agent::view::{
    AgentViewClearParams, AgentViewSetParams, validate_agent_view, validate_agent_view_source,
};
use crate::agent::AgentBoard;
use crate::git::board::GitBoard;
use crate::popup::{self, PopupPane, PopupSnapshot};
use crate::workspace::model::Workspace;
use crate::workspace::state;

/// endpoint 在一次 TUI 运行中的身份。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClientEndpointId {
    Local,
    Ssh(ProfileId),
    Direct,
}

/// 同一 endpoint 的订阅快照与结构文档。
pub struct EndpointSnapshot {
    pub seq: u64,
    pub terminals: Vec<Terminal>,
    pub state_doc: DocGetResult,
    pub app_doc: DocGetResult,
    pub workspace: Option<Workspace>,
}

/// 某个登记项当前可用的连接与最近取得的快照。
pub struct EndpointState {
    pub id: ClientEndpointId,
    pub label: String,
    pub snapshot: Option<EndpointSnapshot>,
    pub error: Option<String>,
    pub connecting: bool,
    pub machines: Vec<MachineView>,
    pub machine_error: Option<String>,
    pub git: GitBoard,
    pub agents: AgentBoard,
    pub popup: PopupSnapshot,
    pub popup_error: Option<String>,
    agent_view: Option<AgentViewSetParams>,
    connection: Option<Connection>,
    generation: u64,
    machines_generation: Option<u64>,
    retry: Option<watch::Sender<u64>>,
    refresh_machines: Arc<Notify>,
}

impl EndpointState {
    /// 构造无活动连接的离线快照项，用于渲染与离线分组校验。
    pub fn disconnected(
        id: ClientEndpointId,
        label: impl Into<String>,
        workspace: Option<Workspace>,
        agents: AgentBoard,
    ) -> Self {
        let snapshot = workspace.map(|workspace| EndpointSnapshot {
            seq: 0,
            terminals: Vec::new(),
            state_doc: DocGetResult {
                value: serde_json::Value::Null,
                version: 0,
            },
            app_doc: DocGetResult {
                value: serde_json::Value::Null,
                version: 0,
            },
            workspace: Some(workspace),
        });
        Self {
            id,
            label: label.into(),
            snapshot,
            error: Some("disconnected".to_string()),
            connecting: false,
            machines: Vec::new(),
            machine_error: None,
            git: GitBoard::new(),
            agents,
            popup: PopupSnapshot::default(),
            popup_error: None,
            agent_view: None,
            connection: None,
            generation: 0,
            machines_generation: None,
            retry: None,
            refresh_machines: Arc::new(Notify::new()),
        }
    }

    pub fn observe_popup(&mut self, snapshot: PopupSnapshot) {
        if snapshot.version >= self.popup.version {
            self.popup = snapshot;
            self.popup_error = None;
        }
    }

    pub fn agent_view(&self) -> Option<&AgentViewSetParams> {
        self.agent_view.as_ref()
    }

    pub fn set_agent_view(&mut self, mut view: AgentViewSetParams) -> Result<(), String> {
        validate_agent_view(&mut view)?;
        self.agent_view = Some(view);
        Ok(())
    }

    pub fn clear_agent_view(&mut self, params: AgentViewClearParams) -> Result<(), String> {
        let source = params.source.as_deref().map(validate_agent_view_source).transpose()?;
        if source.as_ref().is_none_or(|source| {
            self.agent_view.as_ref().is_some_and(|view| &view.source == source)
        }) {
            self.agent_view = None;
        }
        Ok(())
    }

    pub fn connection(&self) -> Option<&Connection> {
        self.connection.as_ref()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn status(&self) -> &'static str {
        if self.connection.is_some() {
            "online"
        } else if self.connecting {
            "connecting"
        } else {
            "offline"
        }
    }

    pub fn machines_current(&self) -> bool {
        self.connection.is_some()
            && self.machine_error.is_none()
            && self.machines_generation == Some(self.generation)
    }

    pub fn machine(&self, id: &str) -> Option<&MachineView> {
        self.machines.iter().find(|machine| machine.id == id)
    }

    pub fn machine_for_terminal(&self, terminal: &str) -> Option<&MachineView> {
        let (name, _) = terminal.split_once('/')?;
        self.machines.iter().find(|machine| machine.name == name)
    }

    pub fn refresh_machines(&self) {
        if self.connection.is_some() {
            self.refresh_machines.notify_one();
        }
    }
}

/// 已归入对应 endpoint 的一项更新。
pub struct EndpointUpdate {
    pub id: ClientEndpointId,
    pub change: EndpointChange,
}

pub enum EndpointChange {
    Connecting,
    Ready,
    Machines,
    Popup,
    Updated {
        inventory: bool,
        state_doc: bool,
        app_doc: bool,
        ended: Option<EventParams>,
    },
    Disconnected(String),
}

/// 按登记顺序给每个 endpoint 建立独立的订阅与重连任务。
pub struct EndpointRegistry {
    entries: Vec<EndpointState>,
    updates: mpsc::Receiver<Update>,
    _tasks: JoinSet<()>,
}

impl EndpointRegistry {
    pub fn start(
        initial: Connection,
        catalog: Option<&EndpointCatalog>,
    ) -> (Self, ClientEndpointId) {
        let selected = catalog.and_then(EndpointCatalog::selected);
        let active = match (selected, initial.endpoint()) {
            (Some(profile), _) => ClientEndpointId::Ssh(profile.id.clone()),
            (None, Endpoint::Local(_)) => ClientEndpointId::Local,
            (None, Endpoint::Remote(_)) => ClientEndpointId::Direct,
        };
        let (send, updates) = mpsc::channel(128);
        let mut registry = Self {
            entries: Vec::new(),
            updates,
            _tasks: JoinSet::new(),
        };
        if active == ClientEndpointId::Direct {
            registry.add(
                active.clone(),
                initial.target(),
                Ok(initial.endpoint().clone()),
                Some(initial),
                &send,
            );
            return (registry, active);
        }
        let local = (active == ClientEndpointId::Local).then(|| initial.clone());
        let endpoint = local.as_ref().map_or_else(
            || session::resolve(None, None),
            |local| Ok(local.endpoint().clone()),
        );
        registry.add(
            ClientEndpointId::Local,
            "Local".into(),
            endpoint,
            local,
            &send,
        );
        for profile in catalog
            .into_iter()
            .flat_map(EndpointCatalog::profiles)
            .filter(|profile| profile.enabled)
        {
            let id = ClientEndpointId::Ssh(profile.id.clone());
            let connection = (id == active).then(|| initial.clone());
            let endpoint = connection.as_ref().map_or_else(
                || session::resolve(Some(&profile.session), Some(&profile.target)),
                |connection| Ok(connection.endpoint().clone()),
            );
            registry.add(id, profile.label.clone(), endpoint, connection, &send);
        }
        (registry, active)
    }

    fn add(
        &mut self,
        id: ClientEndpointId,
        label: String,
        endpoint: Result<Endpoint, session::Error>,
        connection: Option<Connection>,
        updates: &mpsc::Sender<Update>,
    ) {
        let refresh_machines = Arc::new(Notify::new());
        let (error, retry) = match endpoint {
            Ok(endpoint) => {
                let (retry, requests) = watch::channel(0);
                self._tasks.spawn(supervise(
                    id.clone(),
                    endpoint,
                    connection,
                    updates.clone(),
                    requests,
                    refresh_machines.clone(),
                ));
                (None, Some(retry))
            }
            Err(error) => (Some(error.to_string()), None),
        };
        self.entries.push(EndpointState {
            id,
            label,
            connecting: error.is_none(),
            error,
            machines: Vec::new(),
            machine_error: None,
            git: GitBoard::new(),
            agents: AgentBoard::new(),
            popup: PopupSnapshot::default(),
            popup_error: None,
            agent_view: None,
            snapshot: None,
            connection: None,
            generation: 0,
            machines_generation: None,
            retry,
            refresh_machines,
        });
    }

    pub fn entries(&self) -> &[EndpointState] {
        &self.entries
    }

    pub fn get(&self, id: &ClientEndpointId) -> Option<&EndpointState> {
        self.entries.iter().find(|entry| &entry.id == id)
    }

    pub fn entries_mut(&mut self) -> &mut [EndpointState] {
        &mut self.entries
    }

    pub fn get_mut(&mut self, id: &ClientEndpointId) -> Option<&mut EndpointState> {
        self.entries.iter_mut().find(|entry| &entry.id == id)
    }

    /// 将已登记 SSH endpoint 的下一次连接尝试提前。
    pub fn retry(&self, id: &ClientEndpointId) -> bool {
        let Some(entry) = self.get(id) else {
            return false;
        };
        matches!(id, ClientEndpointId::Ssh(_))
            && !entry.connecting
            && entry.connection.is_none()
            && entry
                .retry
                .as_ref()
                .is_some_and(|retry| retry.send(entry.generation).is_ok())
    }

    /// 接收并记录一项更新，快照始终属于消息给出的 endpoint 与连接。
    pub async fn recv(&mut self) -> Option<EndpointUpdate> {
        while let Some(update) = self.updates.recv().await {
            let entry = self
                .entries
                .iter_mut()
                .find(|entry| entry.id == update.id)?;
            let change = match update.kind {
                UpdateKind::Connecting if update.generation > entry.generation => {
                    entry.connecting = true;
                    EndpointChange::Connecting
                }
                UpdateKind::Ready {
                    connection,
                    snapshot,
                    popup,
                } if update.generation > entry.generation => {
                    entry.generation = update.generation;
                    entry.git = GitBoard::new();
                    entry.connection = Some(connection);
                    entry.snapshot = Some(snapshot);
                    entry.error = None;
                    entry.connecting = false;
                    match popup {
                        Ok(popup) => entry.observe_popup(popup),
                        Err(error) => entry.popup_error = Some(error),
                    }
                    EndpointChange::Ready
                }
                UpdateKind::Machines(result)
                    if update.generation == entry.generation && entry.connection.is_some() =>
                {
                    match result {
                        Ok(machines) => {
                            for previous in &entry.machines {
                                if machines.iter().find(|machine| machine.name == previous.name)
                                    .is_none_or(|machine| machine.id != previous.id
                                        || machine.session != previous.session
                                        || machine.state != previous.state
                                        || machine.since_ms != previous.since_ms)
                                {
                                    entry.git.invalidate_machine(&previous.id);
                                }
                            }
                            entry.machines = machines;
                            entry.machines_generation = Some(update.generation);
                            entry.machine_error = None;
                        }
                        Err(error) => entry.machine_error = Some(error),
                    }
                    EndpointChange::Machines
                }
                UpdateKind::Popup(result)
                    if update.generation == entry.generation && entry.connection.is_some() =>
                {
                    match result {
                        Ok(popup) => entry.observe_popup(popup),
                        Err(error) => entry.popup_error = Some(error),
                    }
                    EndpointChange::Popup
                }
                UpdateKind::Updated(patch)
                    if update.generation == entry.generation && entry.connection.is_some() =>
                {
                    let snapshot = entry.snapshot.as_mut().expect("已连接的 endpoint 有快照");
                    let inventory = patch.inventory.is_some();
                    let state_doc = patch.state_doc.is_some();
                    let app_doc = patch.app_doc.is_some();
                    snapshot.seq = patch.seq;
                    if let Some(terminals) = patch.inventory {
                        snapshot.terminals = terminals;
                    }
                    if let Some((doc, workspace)) = patch.state_doc {
                        snapshot.state_doc = doc;
                        snapshot.workspace = workspace;
                    }
                    if let Some(doc) = patch.app_doc {
                        snapshot.app_doc = doc;
                    }
                    EndpointChange::Updated {
                        inventory,
                        state_doc,
                        app_doc,
                        ended: patch.ended,
                    }
                }
                UpdateKind::Disconnected(reason) if update.generation >= entry.generation => {
                    entry.generation = update.generation;
                    entry.connection = None;
                    entry.git = GitBoard::new();
                    entry.popup = PopupSnapshot::default();
                    entry.popup_error = None;
                    entry.error = Some(reason.clone());
                    entry.connecting = false;
                    EndpointChange::Disconnected(reason)
                }
                _ => continue,
            };
            return Some(EndpointUpdate {
                id: update.id,
                change,
            });
        }
        None
    }
}

struct Update {
    id: ClientEndpointId,
    generation: u64,
    kind: UpdateKind,
}

enum UpdateKind {
    Connecting,
    Ready {
        connection: Connection,
        snapshot: EndpointSnapshot,
        popup: Result<PopupSnapshot, String>,
    },
    Machines(Result<Vec<MachineView>, String>),
    Popup(Result<PopupSnapshot, String>),
    Updated(SnapshotUpdate),
    Disconnected(String),
}

struct SnapshotUpdate {
    seq: u64,
    inventory: Option<Vec<Terminal>>,
    state_doc: Option<(DocGetResult, Option<Workspace>)>,
    app_doc: Option<DocGetResult>,
    ended: Option<EventParams>,
}

async fn supervise(
    id: ClientEndpointId,
    endpoint: Endpoint,
    mut initial: Option<Connection>,
    updates: mpsc::Sender<Update>,
    mut retry: watch::Receiver<u64>,
    refresh_machines: Arc<Notify>,
) {
    let mut reconnect = Reconnect::for_endpoint(endpoint);
    for generation in 1.. {
        let send = |kind| {
            updates.send(Update {
                id: id.clone(),
                generation,
                kind,
            })
        };
        if generation > 1 && send(UpdateKind::Connecting).await.is_err() {
            return;
        }
        let attempt = match initial.take() {
            Some(connection) => Attempt::Ready(connection),
            None => reconnect.attempt().await,
        };
        let (error, delay) = match attempt {
            Attempt::Ready(connection) => {
                let error =
                    observe(&connection, &updates, &id, generation, &refresh_machines).await;
                let Err(error) = error else { return };
                let _ = connection.client().clone().close().await;
                (error, reconnect.failed())
            }
            Attempt::Waiting { delay, error, .. } => (error.to_string(), delay),
        };
        if send(UpdateKind::Disconnected(error)).await.is_err() {
            return;
        }
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            result = retry.wait_for(|requested| *requested == generation) => {
                if result.is_err() {
                    return;
                }
            }
        }
    }
}

async fn observe(
    connection: &Connection,
    updates: &mpsc::Sender<Update>,
    id: &ClientEndpointId,
    generation: u64,
    refresh_machines: &Notify,
) -> Result<(), String> {
    let send = |kind| {
        updates.send(Update {
            id: id.clone(),
            generation,
            kind,
        })
    };
    let mut events = Events::open(connection.endpoint(), Default::default())
        .await
        .map_err(|error| format!("事件订阅失败：{error}"))?;
    let docs = Documents::new(connection.client());
    let terminals = Terminals::new(connection.client());
    let reconcile_popup = || async {
        match tokio::time::timeout(Duration::from_secs(8), popup::reconcile(&docs, &terminals)).await {
            Ok(result) => result.map_err(|error| error.to_string()),
            Err(_) => Err("同步 popup 超时".into()),
        }
    };
    let (structure, popup) = tokio::join!(
        async { tokio::try_join!(read_state(&docs), read(&docs, state::APP_DOC)) },
        reconcile_popup(),
    );
    let ((state_doc, workspace), app_doc) = structure?;
    let mut seq = events.seq();
    let snapshot = EndpointSnapshot {
        seq,
        terminals: events.terminals(),
        state_doc,
        app_doc,
        workspace,
    };
    if send(UpdateKind::Ready {
        connection: connection.clone(),
        snapshot,
        popup: popup.clone(),
    })
    .await
    .is_err()
    {
        return Ok(());
    }
    let machines = async {
        loop {
            let result = match tokio::time::timeout(
                Duration::from_secs(8),
                connection.client().machine_list(),
            )
            .await
            {
                Ok(result) => result
                    .map(|list| list.machines)
                    .map_err(|error| format!("machine.list：{error}")),
                Err(_) => Err("machine.list 超时".into()),
            };
            if send(UpdateKind::Machines(result)).await.is_err() {
                return;
            }
            refresh_machines.notified().await;
        }
    };
    tokio::pin!(machines);
    let refresh_popup = Notify::new();
    let popups = async {
        let mut previous = popup;
        loop {
            let retry = match &previous {
                Ok(popup) => popup.pane.as_ref().is_some_and(PopupPane::needs_reconcile),
                Err(_) => true,
            };
            tokio::select! {
                _ = refresh_popup.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(1)), if retry => {}
            }
            let result = reconcile_popup().await;
            if previous != result {
                previous = result.clone();
                if send(UpdateKind::Popup(result)).await.is_err() {
                    return;
                }
            }
        }
    };
    tokio::pin!(popups);
    loop {
        let notification = tokio::select! {
            _ = connection.client().closed() => return Err("core 连接已断开".into()),
            _ = &mut machines => return Ok(()),
            _ = &mut popups => return Ok(()),
            notification = events.next() => notification.map_err(|error| format!("事件订阅已断开：{error}"))?,
        };
        if events.last_effect().resync {
            return Err("事件序号或内容异常，重新同步快照".into());
        }
        if matches!(&notification, ServerNotification::Missed(_))
            || matches!(&notification, ServerNotification::Event(event) if event.machine.is_some())
        {
            refresh_machines.notify_one();
        }
        if matches!(&notification, ServerNotification::Missed(_))
            || matches!(&notification, ServerNotification::Event(event) if popup::is_popup_doc(event)
                || state::is_state_doc(event) || event.machine.is_some()
                || matches!(event.kind.as_str(), event_kind::CREATED | event_kind::FINISHED | event_kind::REMOVED))
        {
            refresh_popup.notify_one();
        }
        let (refresh_state, refresh_app, ended) = match notification {
            ServerNotification::Missed(_) => (true, true, None),
            ServerNotification::Event(event) => (
                state::is_state_doc(&event),
                state::is_app_doc(&event),
                (event.terminal.is_some()
                    && matches!(
                        event.kind.as_str(),
                        event_kind::FINISHED | event_kind::REMOVED
                    ))
                .then_some(event),
            ),
            ServerNotification::Heartbeat(_) => (false, false, None),
        };
        let inventory_changed = !events.last_effect().is_empty();
        if seq == events.seq()
            && !inventory_changed
            && !refresh_state
            && !refresh_app
            && ended.is_none()
        {
            continue;
        }
        seq = events.seq();
        let state_doc = if refresh_state {
            Some(read_state(&docs).await?)
        } else {
            None
        };
        let app_doc = if refresh_app {
            Some(read(&docs, state::APP_DOC).await?)
        } else {
            None
        };
        let patch = SnapshotUpdate {
            seq,
            inventory: inventory_changed.then(|| events.terminals()),
            state_doc,
            app_doc,
            ended,
        };
        if send(UpdateKind::Updated(patch)).await.is_err() {
            return Ok(());
        }
    }
}

async fn read_state(docs: &Documents<'_>) -> Result<(DocGetResult, Option<Workspace>), String> {
    let doc = read(docs, state::DOC).await?;
    let workspace =
        state::workspace_from_doc(&doc).map_err(|error| format!("{}：{error}", state::DOC))?;
    Ok((doc, workspace))
}

async fn read(docs: &Documents<'_>, name: &str) -> Result<DocGetResult, String> {
    const DOC_TIMEOUT: Duration = Duration::from_secs(8);
    tokio::time::timeout(DOC_TIMEOUT, docs.read(name))
        .await
        .map_err(|_| format!("读取 {name} 超时"))?
        .map_err(|error| format!("读取 {name} 失败：{error}"))
}
