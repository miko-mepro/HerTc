//! 将 Settings 中的 Integrations 请求和结果绑定到同一 endpoint 与 machine。

use std::collections::BTreeMap;
use std::time::Duration;

use hc_proto::client::Client;
use hertc::app::{self, App, IntegrationResult};
use hertc::endpoint::{ClientEndpointId, EndpointState};
use hertc::integration::{Status, Target};
use hertc::overlay::integration::Row;
use hertc::overlay::overlay::{IntegrationAction, Overlay};
use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;
use tokio::sync::mpsc;

type Rows = [Row; Target::ALL.len()];

/// `name` 用于路由，`id` 用于复核同名 machine 仍是用户看到的目标。
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Machine {
    name: String,
    id: String,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct IntegrationMachine {
    endpoint: ClientEndpointId,
    generation: u64,
    machine: Option<Machine>,
}

impl IntegrationMachine {
    fn focused(endpoint: &EndpointState, app: &App<'_>) -> Result<Self, String> {
        let terminal = app
            .focus()
            .and_then(|pane| app.terminal_of(&pane))
            .ok_or_else(|| "Integrations：没有聚焦的 terminal".to_owned())?;
        let machine = match terminal.split_once('/') {
            Some((name, _)) => {
                let machine = endpoint
                    .machines_current()
                    .then(|| endpoint.machine_for_terminal(&terminal))
                    .flatten()
                    .ok_or_else(|| format!("Integrations：{} · {name} 的 machine 信息不可用", endpoint.label))?;
                Some(Machine {
                    name: machine.name.clone(),
                    id: machine.id.clone(),
                })
            }
            None => None,
        };
        Ok(Self {
            endpoint: endpoint.id.clone(),
            generation: endpoint.generation(),
            machine,
        })
    }

    fn label(&self, endpoint: &EndpointState) -> String {
        match &self.machine {
            Some(machine) => format!("{} · {}", endpoint.label, machine.name),
            None => endpoint.label.clone(),
        }
    }

    fn client(&self, endpoint: &EndpointState) -> Result<Client, String> {
        if endpoint.id == self.endpoint
            && endpoint.generation() == self.generation
            && let Some(connection) = endpoint.connection()
            && !connection.client().is_closed()
        {
            return Ok(connection.client().clone());
        }
        Err("原 endpoint 的连接已失效".into())
    }

    async fn verify<'a>(&'a self, client: &Client) -> Result<Option<&'a str>, String> {
        if client.is_closed() {
            return Err("原 endpoint 的连接已断开".into());
        }
        let Some(machine) = &self.machine else {
            return Ok(None);
        };
        let result = tokio::time::timeout(Duration::from_secs(8), client.machine_list())
            .await
            .map_err(|_| "machine.list 超时".to_owned())?
            .map_err(|error| format!("machine.list：{error}"))?;
        let view = result
            .machines
            .iter()
            .find(|entry| entry.name == machine.name && entry.id == machine.id)
            .ok_or_else(|| format!("原 machine {} 已失效", machine.name))?;
        if view.state != "connected" {
            return Err(format!("原 machine {}：{}", machine.name, view.state));
        }
        Ok(Some(&machine.name))
    }
}

pub(super) enum Update {
    Rows {
        machine: IntegrationMachine,
        result: Result<Rows, String>,
    },
    Done {
        machine: IntegrationMachine,
        target: Target,
        result: IntegrationResult,
    },
}

#[derive(Default)]
struct Requests {
    rows: Option<Rows>,
    results: BTreeMap<Target, IntegrationResult>,
    loading: bool,
    pending: usize,
    uninstalling: bool,
}

impl Requests {
    fn progress(&self) -> Option<&'static str> {
        if self.pending == 0 {
            None
        } else if self.uninstalling {
            Some("uninstalling integration…")
        } else {
            Some("installing integrations…")
        }
    }
}

pub(super) struct IntegrationUi {
    selected: Option<IntegrationMachine>,
    requests: BTreeMap<IntegrationMachine, Requests>,
    tx: mpsc::UnboundedSender<Update>,
    pub(super) rx: mpsc::UnboundedReceiver<Update>,
}

impl IntegrationUi {
    pub(super) fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self { selected: None, requests: BTreeMap::new(), tx, rx }
    }

    pub(super) fn close(&mut self) {
        self.selected = None;
    }

    pub(super) fn installing_integrations(&self) -> bool {
        self.selected
            .as_ref()
            .and_then(|machine| self.requests.get(machine))
            .is_some_and(|requests| requests.pending > 0 && !requests.uninstalling)
    }

    pub(super) fn load(
        &mut self,
        endpoint: &EndpointState,
        app: &App<'_>,
        overlay: &mut Overlay,
    ) -> Result<(), String> {
        self.close();
        overlay.clear_integration_rows();
        let machine = IntegrationMachine::focused(endpoint, app)?;
        overlay.set_integration_target(machine.label(endpoint));
        let client = machine.client(endpoint)?;
        let requests = self.requests.entry(machine.clone()).or_default();
        self.selected = Some(machine.clone());
        if requests.pending > 0 {
            if let Some(rows) = requests.rows {
                overlay.set_integration_rows(rows);
                overlay.set_integration_progress(requests.progress());
                show_results(requests, overlay);
            }
            return Ok(());
        }
        overlay.set_integration_progress(Some("loading integrations…"));
        if !requests.loading {
            requests.loading = true;
            let tx = self.tx.clone();
            tokio::spawn(async move {
                let result = match machine.verify(&client).await {
                    Ok(on) => app::integration_rows(&File::new(&client), &Terminals::new(&client), on, BTreeMap::new()).await,
                    Err(reason) => Err(reason),
                };
                let _ = tx.send(Update::Rows { machine, result });
            });
        }
        Ok(())
    }

    pub(super) fn start(
        &mut self,
        endpoint: &EndpointState,
        overlay: &mut Overlay,
        action: IntegrationAction,
    ) -> Result<(), String> {
        let Some(machine) = self.selected.as_ref() else { return Ok(()) };
        let label = machine.label(endpoint);
        let client = machine.client(endpoint).map_err(|reason| format!("{label}：{reason}"))?;
        let requests = self.requests.get_mut(machine).expect("Settings 持有已登记的目标");
        let Some(state) = overlay.integration_state() else { return Ok(()) };
        if requests.loading || requests.pending > 0 {
            return Ok(());
        }
        let (targets, uninstall) = match action {
            IntegrationAction::InstallRecommended => (state.recommended(), false),
            IntegrationAction::Uninstall(target) => (vec![target], true),
        };
        if targets.is_empty() {
            return Ok(());
        }
        overlay.set_error(None);
        requests.pending = targets.len();
        requests.uninstalling = uninstall;
        overlay.set_integration_progress(requests.progress());
        let tx = self.tx.clone();
        let machine = machine.clone();
        tokio::spawn(async move {
            let file = File::new(&client);
            let terminals = Terminals::new(&client);
            for target in targets {
                let result = match machine.verify(&client).await {
                    Ok(on) if uninstall => app::uninstall_integration(&file, &terminals, on, target, BTreeMap::new()).await,
                    Ok(on) => app::install_integration(&file, &terminals, on, target, BTreeMap::new()).await,
                    Err(reason) => IntegrationResult::Failed { message: format!("{label}：{reason}") },
                };
                let _ = tx.send(Update::Done { machine: machine.clone(), target, result });
            }
        });
        Ok(())
    }

    pub(super) fn update(&mut self, update: Update, overlay: Option<&mut Overlay>) -> Option<String> {
        match update {
            Update::Rows { machine, result } => {
                let requests = self.requests.get_mut(&machine)?;
                requests.loading = false;
                let overlay = overlay.filter(|_| self.selected.as_ref() == Some(&machine));
                match result {
                    Ok(rows) => {
                        requests.rows = Some(rows);
                        if let Some(overlay) = overlay {
                            overlay.set_integration_rows(rows);
                            overlay.set_integration_progress(None);
                            show_results(requests, overlay);
                        }
                    }
                    Err(reason) => {
                        requests.rows = None;
                        if let Some(overlay) = overlay {
                            overlay.set_integration_progress(None);
                            overlay.set_error(Some(reason.clone()));
                            return Some(reason);
                        }
                    }
                }
                None
            }
            Update::Done { machine, target, result } => {
                let requests = self.requests.get_mut(&machine)?;
                requests.pending = requests.pending.saturating_sub(1);
                if let Some(status) = result.status()
                    && let Some(row) = requests.rows.as_mut().and_then(|rows| rows.iter_mut().find(|row| row.target == target))
                {
                    row.status = status;
                }
                let message = result.message().to_owned();
                let status = result.status();
                requests.results.insert(target, result);
                let overlay = overlay.filter(|_| self.selected.as_ref() == Some(&machine))?;
                if let Some(status) = status {
                    overlay.set_integration_status(target, status);
                }
                overlay.set_integration_progress(requests.progress());
                overlay.set_integration_result(target, message.clone());
                Some(message)
            }
        }
    }
}

fn show_results(requests: &Requests, overlay: &mut Overlay) {
    for (&target, result) in &requests.results {
        overlay.set_integration_result(target, result.message().into());
    }
}

/// 侧栏 menu 的更新提示由创建本次连接的 endpoint 求值。
pub(super) async fn status(client: Client) -> bool {
    app::integration_rows(&File::new(&client), &Terminals::new(&client), None, BTreeMap::new())
        .await
        .is_ok_and(|rows| rows.iter().any(|row| row.status == Status::Outdated))
}
