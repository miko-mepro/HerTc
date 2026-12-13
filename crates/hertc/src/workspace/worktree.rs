//! 按 space 的身份 cwd 解析旧文档中的 checkout 归属。

pub mod remove;

use std::collections::{BTreeMap, BTreeSet};

use hc_proto::terminal::Terminal;
use hertc_engine::terminal::Terminals;

use crate::git::board::PanePlace;
use crate::git::probe::{self, ProbeError};
use crate::workspace::model::{Space, Workspace};
use crate::workspace::state::Error;
use crate::worktree::model::{RawEntry, Source, WorktreeEntry, WorktreeSpaceMembership};

/// 旧 space 的 cwd 来自创建记录，machine 来自该记录对应的终端地址。
pub fn identity_place<'a>(
    space: &Space,
    record: impl Fn(&str) -> Option<&'a Terminal>,
) -> Option<PanePlace> {
    let mut panes = Vec::new();
    for tab in &space.tabs {
        tab.tree.panes(&mut panes);
    }
    let machine_of = |address: &str| probe::machine_of(address).map(|(name, _)| name.to_owned());
    if let Some(cwd) = space.cwd.as_ref().filter(|cwd| !cwd.is_empty()) {
        let mut machines: BTreeSet<_> = panes
            .iter()
            .filter(|(_, terminal)| record(terminal).is_some_and(|entry| entry.cwd == *cwd))
            .map(|(_, terminal)| machine_of(terminal))
            .collect();
        if machines.is_empty() {
            machines.extend(panes.iter().map(|(_, terminal)| machine_of(terminal)));
        }
        if machines.len() == 1 {
            return Some(PanePlace {
                cwd: cwd.clone(),
                machine: machines.pop_first()?,
            });
        }
        return None;
    }
    let terminal = panes
        .into_iter()
        .filter_map(|(_, terminal)| record(terminal))
        .filter(|terminal| !terminal.cwd.is_empty())
        .min_by_key(|terminal| terminal.created_ms)?;
    Some(PanePlace {
        cwd: terminal.cwd.clone(),
        machine: machine_of(&terminal.address),
    })
}

pub async fn memberships(
    workspace: &Workspace,
    terminals: &Terminals<'_>,
    machine: Option<&str>,
) -> Result<BTreeMap<String, WorktreeSpaceMembership>, Error> {
    let places = legacy_places(workspace, terminals, machine.is_none()).await?;
    memberships_at(workspace, terminals, &places, machine).await
}

async fn legacy_places(
    workspace: &Workspace,
    terminals: &Terminals<'_>,
    local_only: bool,
) -> Result<BTreeMap<String, PanePlace>, Error> {
    if workspace.spaces.iter().all(|space| space.worktree.is_some()) {
        return Ok(BTreeMap::new());
    }
    let inventory = terminals.list(true).await.map_err(Error::Terminal)?.terminals;
    let records: BTreeMap<_, _> = inventory
        .iter()
        .map(|terminal| (terminal.address.as_str(), terminal))
        .collect();
    let places: BTreeMap<_, _> = workspace.spaces.iter().filter_map(|space| {
        if space.worktree.is_some() {
            return None;
        }
        identity_place(space, |terminal| records.get(terminal).copied())
            .map(|place| (space.id.clone(), place))
    }).collect();
    let machines = if !local_only && places.values().any(|place| place.machine.is_some()) {
        terminals.machines().await.map_err(Error::Terminal)?
    } else {
        Vec::new()
    };
    Ok(places.into_iter().filter_map(|(id, place)| {
        Some((id, place.resolve_machine(&machines)?))
    }).collect())
}

async fn memberships_at(
    workspace: &Workspace,
    terminals: &Terminals<'_>,
    places: &BTreeMap<String, PanePlace>,
    machine: Option<&str>,
) -> Result<BTreeMap<String, WorktreeSpaceMembership>, Error> {
    let mut discovered = BTreeMap::<_, Option<WorktreeSpaceMembership>>::new();
    let mut memberships = explicit_memberships(workspace);
    for space in &workspace.spaces {
        let Some(place) = places.get(&space.id).filter(|place| place.machine.as_deref() == machine) else {
            continue;
        };
        if !discovered.contains_key(place) {
            let membership = match probe::query(terminals, &place.cwd, machine).await {
                Ok(facts) => Some(WorktreeSpaceMembership::from_facts(
                    &facts,
                    place.machine.clone(),
                )),
                Err(ProbeError::NotRepository | ProbeError::NoGit) => None,
                Err(error) => {
                    return Err(Error::Worktree {
                        space: space.id.clone(),
                        reason: error.to_string(),
                    });
                }
            };
            discovered.insert(place.clone(), membership);
        }
        if let Some(membership) = &discovered[place] {
            memberships.insert(space.id.clone(), membership.clone());
        }
    }
    Ok(memberships)
}

pub(crate) fn explicit_memberships(workspace: &Workspace) -> BTreeMap<String, WorktreeSpaceMembership> {
    workspace.spaces.iter().filter_map(|space| {
        Some((space.id.clone(), space.worktree.clone()?))
    }).collect()
}

/// 关闭主 checkout 前，取该 machine 上所有可确定的归属。
pub(crate) async fn close_memberships(
    workspace: &Workspace,
    terminals: &Terminals<'_>,
    id: &str,
) -> Result<BTreeMap<String, WorktreeSpaceMembership>, Error> {
    let space = workspace.space(id).ok_or_else(|| crate::workspace::ops::OpError::SpaceNotFound(id.to_owned()))?;
    if workspace.spaces.len() < 2
        || space.worktree.as_ref().is_some_and(|member| member.is_linked_worktree)
        || terminals.exec_unavailable().is_some()
    {
        return Ok(explicit_memberships(workspace));
    }
    if let Some(member) = &space.worktree {
        return memberships(workspace, terminals, member.machine.as_deref()).await;
    }
    let places = legacy_places(workspace, terminals, false).await?;
    let Some(place) = places.get(id) else {
        return Ok(explicit_memberships(workspace));
    };
    memberships_at(workspace, terminals, &places, place.machine.as_deref()).await
}

/// 只在主 checkout 唯一时，它的关闭范围包含同组的所有 linked checkout。
pub(crate) fn close_group(
    id: &str,
    memberships: &BTreeMap<String, WorktreeSpaceMembership>,
) -> BTreeMap<String, WorktreeSpaceMembership> {
    let Some(parent) = memberships.get(id).filter(|member| !member.is_linked_worktree) else {
        return BTreeMap::new();
    };
    let group = parent.group();
    let mut members = BTreeMap::new();
    for (space, member) in memberships.iter().filter(|(_, member)| member.group() == group) {
        if space != id && !member.is_linked_worktree {
            return BTreeMap::new();
        }
        members.insert(space.clone(), member.clone());
    }
    if members.len() < 2 {
        members.clear();
    }
    members
}

pub(crate) async fn bind_checkout(
    workspace: &mut Workspace,
    terminals: &Terminals<'_>,
    checkout: &WorktreeSpaceMembership,
) -> Result<Option<String>, Error> {
    if workspace.pending_worktree_remove.iter().any(|removal| removal.matches(checkout)) {
        return Err(Error::Worktree {
            space: checkout.checkout_path.clone(),
            reason: "checkout 正在删除或恢复终端".to_string(),
        });
    }
    if let Some(space) = workspace.spaces.iter().find(|space| {
        space
            .worktree
            .as_ref()
            .is_some_and(|membership| membership.same_checkout(checkout))
    }) {
        return Ok(Some(space.id.clone()));
    }
    let memberships = memberships(workspace, terminals, checkout.machine.as_deref()).await?;
    let Some(space) = workspace.spaces.iter_mut().find(|space| {
        memberships
            .get(&space.id)
            .is_some_and(|membership| membership.same_checkout(checkout))
    }) else {
        return Ok(None);
    };
    space.worktree = Some(checkout.clone());
    Ok(Some(space.id.clone()))
}

/// 将查询得到的列表与当前 endpoint 的 space 归属关联。
pub fn entries(
    workspace: &Workspace,
    memberships: &BTreeMap<String, WorktreeSpaceMembership>,
    source: &Source,
    raw: Vec<RawEntry>,
) -> Vec<WorktreeEntry> {
    raw.into_iter()
        .enumerate()
        .map(|(index, entry)| WorktreeEntry {
            branch: entry.branch.as_deref().map(|branch| {
                branch
                    .strip_prefix("refs/heads/")
                    .unwrap_or(branch)
                    .to_string()
            }),
            is_bare: entry.is_bare,
            is_detached: entry.is_detached,
            is_prunable: entry.is_prunable,
            is_locked: entry.is_locked,
            is_linked: index > 0,
            open_space: workspace
                .spaces
                .iter()
                .find(|space| {
                    memberships.get(&space.id).is_some_and(|membership| {
                        membership.key == source.repo_key
                            && entry.checkout_path.as_ref() == Some(&membership.checkout_path)
                            && membership.machine == source.machine
                    })
                })
                .map(|space| space.id.clone()),
            path: entry.path,
            checkout_path: entry.checkout_path,
        })
        .collect()
}
