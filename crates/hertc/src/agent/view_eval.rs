// SPDX-License-Identifier: Apache-2.0
//! Agent view 求值，改编自 herdr 0.9.5 的 `agent_view_eval.rs`。

use std::cmp::Ordering;

use hertc_agent::agent_label;

use super::Attention;
use super::aggregate::AgentRow;
use super::view::{
    AgentViewBuiltinField, AgentViewBuiltinSortField, AgentViewContext as ContextValue,
    AgentViewField, AgentViewFilter, AgentViewSort, AgentViewSortField, AgentViewSortOrder,
    AgentViewValue,
};
use crate::endpoint::ClientEndpointId;

pub(super) struct AgentViewContext<'a> {
    pub(super) endpoint: &'a ClientEndpointId,
    pub(super) focus: Option<(&'a str, &'a str)>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum EvalValue<'a> {
    String(&'a str),
    ScopedId {
        endpoint: &'a ClientEndpointId,
        value: &'a str,
    },
    Bool(bool),
    Number(u64),
}

pub(super) fn matches_filter(
    context: &AgentViewContext<'_>,
    row: &AgentRow<'_>,
    filter: &AgentViewFilter,
) -> bool {
    match filter {
        AgentViewFilter::All { filters } => filters.iter().all(|f| matches_filter(context, row, f)),
        AgentViewFilter::Any { filters } => filters.iter().any(|f| matches_filter(context, row, f)),
        AgentViewFilter::Not { filter } => !matches_filter(context, row, filter),
        AgentViewFilter::Eq { field, value } => {
            field_value(row, field) == operand_value(context, field, value)
        }
        AgentViewFilter::In { field, values } => {
            let actual = field_value(row, field);
            values
                .iter()
                .any(|value| actual == operand_value(context, field, value))
        }
        AgentViewFilter::Exists { field } => field_value(row, field).is_some(),
    }
}

pub(super) fn compare_entries(
    left: &AgentRow<'_>,
    right: &AgentRow<'_>,
    sorts: &[AgentViewSort],
) -> Ordering {
    for sort in sorts {
        let ordering = match (
            sort_value(left, &sort.field),
            sort_value(right, &sort.field),
        ) {
            (Some(left), Some(right)) => match sort.order {
                AgentViewSortOrder::Asc => left.cmp(&right),
                AgentViewSortOrder::Desc => right.cmp(&left),
            },
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

fn field_value<'a>(row: &'a AgentRow<'_>, field: &AgentViewField) -> Option<EvalValue<'a>> {
    use AgentViewBuiltinField::*;

    match field {
        AgentViewField::Builtin(Status) => Some(EvalValue::String(status(row))),
        AgentViewField::Builtin(WorkspaceId) => scoped_id(row, &row.space.id),
        AgentViewField::Builtin(TabId) => scoped_id(row, &row.tab.id),
        AgentViewField::Builtin(PaneId) => scoped_id(row, row.pane),
        AgentViewField::Builtin(Agent) => row.agent.agent.map(agent_label).map(EvalValue::String),
        AgentViewField::Builtin(Seen) => Some(EvalValue::Bool(row.agent.seen)),
        // core 的 terminal 记录没有 herdr 的 state_change_seq。
        AgentViewField::Builtin(StateChangeSeq) => None,
        AgentViewField::Token { token } => token_value(row, token),
    }
}

fn operand_value<'a>(
    context: &'a AgentViewContext<'_>,
    field: &AgentViewField,
    value: &'a AgentViewValue,
) -> Option<EvalValue<'a>> {
    use AgentViewBuiltinField::{PaneId, TabId, WorkspaceId};

    Some(match value {
        AgentViewValue::String(value)
            if matches!(field, AgentViewField::Builtin(WorkspaceId | TabId | PaneId)) =>
        {
            EvalValue::ScopedId {
                endpoint: context.endpoint,
                value,
            }
        }
        AgentViewValue::String(value) => EvalValue::String(value),
        AgentViewValue::Bool(value) => EvalValue::Bool(*value),
        AgentViewValue::Number(value) => EvalValue::Number(*value),
        AgentViewValue::Context { context: value } => {
            let (space, tab) = context.focus?;
            EvalValue::ScopedId {
                endpoint: context.endpoint,
                value: match value {
                    ContextValue::CurrentWorkspaceId => space,
                    ContextValue::CurrentTabId => tab,
                },
            }
        }
    })
}

fn sort_value<'a>(row: &'a AgentRow<'_>, field: &AgentViewSortField) -> Option<EvalValue<'a>> {
    use AgentViewBuiltinSortField::*;

    match field {
        AgentViewSortField::Builtin(WorkspaceOrder) => {
            Some(EvalValue::Number(row.workspace_order))
        }
        // 上游的排序键是稳定的 public tab/pane number。hertc.state 只有 id 和布局顺序。
        AgentViewSortField::Builtin(TabOrder | PaneOrder) => None,
        AgentViewSortField::Builtin(Attention) => {
            Some(EvalValue::Number(row.agent.attention().rank().into()))
        }
        AgentViewSortField::Builtin(Status) => Some(EvalValue::String(status(row))),
        AgentViewSortField::Builtin(Agent) => {
            row.agent.agent.map(agent_label).map(EvalValue::String)
        }
        AgentViewSortField::Builtin(Seen) => Some(EvalValue::Bool(row.agent.seen)),
        AgentViewSortField::Builtin(StateChangeSeq) => None,
        AgentViewSortField::Token { token } => token_value(row, token),
    }
}

fn scoped_id<'a>(row: &'a AgentRow<'_>, value: &'a str) -> Option<EvalValue<'a>> {
    Some(EvalValue::ScopedId {
        endpoint: &row.endpoint?.id,
        value,
    })
}

fn token_value<'a>(row: &'a AgentRow<'_>, token: &str) -> Option<EvalValue<'a>> {
    row.record?
        .labels
        .get(token)
        .map(|value| EvalValue::String(value))
}

fn status(row: &AgentRow<'_>) -> &'static str {
    match row.agent.attention() {
        Attention::Unknown => "unknown",
        Attention::Idle => "idle",
        Attention::Working => "working",
        Attention::Done => "done",
        Attention::Blocked => "blocked",
    }
}
