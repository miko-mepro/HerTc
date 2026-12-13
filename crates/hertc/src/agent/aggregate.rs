//! Agent 行的 endpoint 归属与排序，沿用 herdr 0.9.5 `aggregate_agent_rows`（Apache-2.0）。

use std::cmp::Reverse;

use hc_proto::terminal::Terminal;

use crate::agent::view::AgentViewSetParams;
use crate::agent::view_eval::{self, AgentViewContext};
use crate::agent::{AgentBoard, PaneAgent};
use crate::config::AgentPanelSort;
use crate::endpoint::{ActivateEndpoint, ClientEndpointId, EndpointFocusTarget, EndpointState};
use crate::workspace::model::{Space, Tab, Workspace};

/// 结构和检测结果来自同一个 endpoint。
pub struct AgentRow<'a> {
    pub endpoint: Option<&'a EndpointState>,
    pub current: bool,
    pub space: &'a Space,
    pub tab: &'a Tab,
    pub pane: &'a str,
    pub terminal: &'a str,
    pub agent: &'a PaneAgent,
    pub record: Option<&'a Terminal>,
    pub(super) workspace_order: u64,
}

impl AgentRow<'_> {
    pub fn tab_label(&self) -> Option<&str> {
        (self.tab.custom_label || self.space.tabs.len() > 1).then_some(self.tab.label.as_str())
    }

    pub fn stale(&self) -> bool {
        self.endpoint.is_some_and(|entry| {
            entry
                .connection()
                .is_none_or(|connection| connection.client().is_closed())
        })
    }

    pub fn target(&self) -> Option<ActivateEndpoint> {
        Some(ActivateEndpoint {
            id: self.endpoint?.id.clone(),
            target: Some(EndpointFocusTarget::Pane {
                space: self.space.id.clone(),
                tab: self.tab.id.clone(),
                pane: self.pane.to_owned(),
                terminal: self.terminal.to_owned(),
                created_ms: self.record.map(|record| record.created_ms),
            }),
        })
    }
}

pub fn active_agent_view<'a>(
    endpoints: Option<(&'a [EndpointState], &ClientEndpointId)>,
) -> Option<&'a AgentViewSetParams> {
    let (entries, active) = endpoints?;
    entries.iter().find(|entry| &entry.id == active)?.agent_view()
}

/// `spaces` 使用 endpoint 登记与结构顺序，`priority` 先排在线状态，再按状态与变化时间排序。
pub fn aggregate_agent_rows<'a>(
    workspace: &'a Workspace,
    board: &'a AgentBoard,
    sort: AgentPanelSort,
    endpoints: Option<(&'a [EndpointState], &ClientEndpointId)>,
    focus: Option<(&str, &str)>,
) -> Vec<AgentRow<'a>> {
    let mut rows = Vec::new();
    if let Some((entries, active)) = endpoints {
        for entry in entries {
            let current = &entry.id == active;
            let snapshot = entry.snapshot.as_ref();
            let structure = if current {
                Some(workspace)
            } else {
                snapshot.and_then(|snapshot| snapshot.workspace.as_ref())
            };
            if let Some(structure) = structure {
                append_rows(&mut rows, structure, &entry.agents, Some(entry), current);
            }
        }
    } else {
        append_rows(&mut rows, workspace, board, None, true);
    }
    if let Some((_, active)) = endpoints
        && let Some(view) = active_agent_view(endpoints)
    {
        if let Some(filter) = &view.filter {
            let context = AgentViewContext { endpoint: active, focus };
            rows.retain(|row| view_eval::matches_filter(&context, row, filter));
        }
        if !view.sort.is_empty() {
            rows.sort_by(|left, right| view_eval::compare_entries(left, right, &view.sort));
            return rows;
        }
    }
    if sort == AgentPanelSort::Priority {
        rows.sort_by_key(|row| {
            (
                row.stale(),
                Reverse(row.agent.attention()),
                Reverse(row.agent.changed_at),
            )
        });
    }
    rows
}

fn append_rows<'a>(
    rows: &mut Vec<AgentRow<'a>>,
    workspace: &'a Workspace,
    board: &'a AgentBoard,
    endpoint: Option<&'a EndpointState>,
    current: bool,
) {
    let mut spaces: Vec<_> = workspace.spaces.iter().collect();
    spaces.sort_by_key(|space| space.order);
    let space_orders: std::collections::BTreeMap<_, _> = spaces
        .into_iter()
        .enumerate()
        .map(|(index, space)| (space.id.as_str(), index as u64))
        .collect();
    rows.extend(workspace.ordered_panes().into_iter().filter_map(|entry| {
        let agent = board.get(entry.pane)?;
        agent.agent?;
        let space = workspace.space(entry.space)?;
        let tab = workspace.tab(entry.space, entry.tab)?;
        let record = endpoint
            .and_then(|entry| entry.snapshot.as_ref())
            .and_then(|snapshot| {
                snapshot
                    .terminals
                    .iter()
                    .find(|terminal| terminal.address == entry.terminal)
            });
        Some(AgentRow {
            endpoint,
            current,
            space,
            tab,
            pane: entry.pane,
            terminal: entry.terminal,
            agent,
            record,
            workspace_order: space_orders[entry.space],
        })
    }));
}
