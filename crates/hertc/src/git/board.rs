//! 每条 endpoint 连接的 Git 事实、位置和探针调度。

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use hc_proto::machine::MachineView;

use super::probe::{ProbeError, RepoFacts};
use crate::workspace::model::Space;

/// pane 输出的尾沿去抖时间。
pub const OUTPUT_DEBOUNCE: Duration = Duration::from_millis(800);

/// 目标机器上的一个工作目录。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PanePlace {
    pub cwd: String,
    /// core 登记的 machine ID。本 endpoint 自身为 `None`。
    pub machine: Option<String>,
}

impl PanePlace {
    /// 由终端地址中的 machine 名解析稳定的路由身份。
    pub fn resolve_machine(mut self, machines: &[MachineView]) -> Option<Self> {
        if let Some(name) = &self.machine {
            let machine = machines
                .iter()
                .find(|machine| machine.name == *name || machine.id == *name)?;
            self.machine = Some(machine.id.clone());
        }
        Some(self)
    }
}

/// 已确认的仓库与 checkout，只在所属连接及 machine 内比较。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Checkout {
    machine: Option<String>,
    common_dir: String,
    root: String,
}

impl Checkout {
    fn new(place: &PanePlace, facts: &RepoFacts) -> Self {
        Self {
            machine: place.machine.clone(),
            common_dir: facts.common_dir.clone(),
            root: facts.repo_root.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeRequest {
    pub place: PanePlace,
    serial: u64,
}

pub struct Finished {
    /// 显示是否变化。
    pub changed: bool,
    /// 此连接第一次遇到的失败原因。
    pub failure: Option<String>,
    /// 此结果同时满足的 worktree 位置查询。
    pub requested: BTreeSet<PanePlace>,
}

#[derive(Debug, Clone)]
struct Pending {
    due: Instant,
    by_output: bool,
}

#[derive(Debug)]
struct Inflight {
    request: ProbeRequest,
    covered: BTreeMap<PanePlace, Pending>,
}

#[derive(Debug, Default)]
pub struct GitBoard {
    places: BTreeMap<String, PanePlace>,
    worktree_places: BTreeMap<String, PanePlace>,
    visible: BTreeSet<String>,
    checkouts: BTreeMap<PanePlace, Checkout>,
    facts: BTreeMap<Checkout, RepoFacts>,
    /// 探针已确认不在仓库内的位置；其余失败不在此列，名字保持上一值。
    no_repo: BTreeSet<PanePlace>,
    failures: BTreeSet<String>,
    queue: BTreeMap<PanePlace, Pending>,
    requested: BTreeSet<PanePlace>,
    inflight: Option<Inflight>,
    serial: u64,
}

impl GitBoard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_place(&mut self, pane: &str, place: Option<PanePlace>) -> bool {
        if self.places.get(pane) == place.as_ref() {
            return false;
        }
        let previous = match place {
            Some(place) => self.places.insert(pane.to_string(), place),
            None => self.places.remove(pane),
        };
        if let Some(place) = previous {
            self.forget_unused(&place);
        }
        true
    }

    pub fn retain(&mut self, panes: &BTreeSet<String>) -> bool {
        let before = self.places.len();
        self.places.retain(|pane, _| panes.contains(pane));
        if before == self.places.len() {
            return false;
        }
        self.checkouts.retain(|place, _| {
            self.requested.contains(place) || self.places.values().any(|value| value == place)
                || self.worktree_places.values().any(|value| value == place)
        });
        self.no_repo.retain(|place| {
            self.requested.contains(place) || self.places.values().any(|value| value == place)
                || self.worktree_places.values().any(|value| value == place)
        });
        self.prune_facts();
        true
    }

    /// 结构、焦点或可见表面变化时请求所需位置。
    pub fn show(&mut self, panes: BTreeSet<String>, refresh: bool, now: Instant) {
        for pane in &panes {
            if refresh || !self.visible.contains(pane) {
                self.request_now(pane, now);
            }
        }
        self.visible = panes;
    }

    pub fn hide(&mut self) {
        self.visible.clear();
        self.queue.retain(|place, _| {
            self.requested.contains(place) || self.worktree_places.values().any(|value| value == place)
        });
    }

    /// 旧 space 的身份 cwd 与 pane 当前 cwd 共用 checkout 查询。
    pub fn show_worktrees(&mut self, places: BTreeMap<String, PanePlace>, now: Instant) -> bool {
        if places == self.worktree_places {
            return false;
        }
        let prior = std::mem::replace(&mut self.worktree_places, places);
        for place in prior.values() {
            self.forget_unused(place);
        }
        let needed: BTreeSet<_> = self.worktree_places.values().filter(|place| {
            !prior.values().any(|previous| previous == *place) && self.facts_at(place).is_none()
        }).cloned().collect();
        for place in needed {
            self.request(place, now);
        }
        true
    }

    pub fn worktree_facts(&self, space: &str) -> Option<(&PanePlace, &RepoFacts)> {
        let place = self.worktree_places.get(space)?;
        Some((place, self.facts_at(place)?))
    }

    pub fn request_now(&mut self, pane: &str, now: Instant) {
        if let Some(place) = self.places.get(pane).cloned() {
            self.request(place, now);
        }
    }

    /// worktree 查询独立于 `[ui] git`，并与同 checkout 的显示查询共享在途结果。
    pub fn request_place(&mut self, place: PanePlace, now: Instant) {
        self.requested.insert(place.clone());
        self.request(place, now);
    }

    fn request(&mut self, place: PanePlace, now: Instant) {
        if let Some(inflight) = &mut self.inflight {
            if inflight.request.place == place {
                return;
            }
            if same_checkout(&self.checkouts, &inflight.request.place, &place) {
                inflight.covered.entry(place).or_insert(Pending {
                    due: now,
                    by_output: false,
                });
                return;
            }
        }
        self.enqueue(place, now, false);
    }

    pub fn note_output(&mut self, pane: &str, now: Instant) {
        if let Some(place) = self.places.get(pane).cloned() {
            self.enqueue(place, now + OUTPUT_DEBOUNCE, true);
        }
    }

    pub fn next(&mut self, now: Instant) -> Option<ProbeRequest> {
        if self.inflight.is_some() {
            return None;
        }
        self.queue.retain(|place, _| {
            self.requested.contains(place) || self.places.values().any(|value| value == place)
                || self.worktree_places.values().any(|value| value == place)
        });
        let place = self
            .queue
            .iter()
            .filter(|(_, pending)| pending.due <= now)
            .min_by_key(|(_, pending)| pending.due)
            .map(|(place, _)| place.clone())?;
        self.queue.remove(&place);
        let mut covered = BTreeMap::new();
        self.queue.retain(|other, pending| {
            if pending.due <= now && same_checkout(&self.checkouts, &place, other) {
                covered.insert(other.clone(), pending.clone());
                return false;
            }
            true
        });
        self.serial += 1;
        let request = ProbeRequest {
            place,
            serial: self.serial,
        };
        self.inflight = Some(Inflight {
            request: request.clone(),
            covered,
        });
        Some(request)
    }

    /// 结果只更新仍属于此连接和位置的查询，输出触发的后续请求继续去抖。
    pub fn finish(
        &mut self,
        request: &ProbeRequest,
        result: Result<RepoFacts, ProbeError>,
    ) -> Option<Finished> {
        if self
            .inflight
            .as_ref()
            .is_none_or(|item| item.request != *request)
        {
            return None;
        }
        let inflight = self.inflight.take().expect("已验证在途请求");
        let place = &request.place;
        let before = self.facts_at(place).cloned();
        let known = self.checkouts.get(place).cloned();
        let mut requested = BTreeSet::new();
        let mut failure = None;
        let mut covered = false;
        if self.is_used(place) {
            match result {
                Ok(facts) => {
                    let checkout = Checkout::new(place, &facts);
                    covered = known.as_ref() == Some(&checkout);
                    self.checkouts.insert(place.clone(), checkout.clone());
                    self.facts.insert(checkout, facts);
                    self.no_repo.remove(place);
                }
                Err(error) => {
                    if error.missing_repository() {
                        self.no_repo.insert(place.clone());
                    }
                    let reason = error.to_string();
                    self.checkouts.remove(place);
                    if self.failures.insert(reason.clone()) {
                        failure = Some(reason);
                    }
                }
            }
            if self.requested.remove(place) {
                requested.insert(place.clone());
            }
        }
        for (place, pending) in inflight.covered {
            if covered {
                if self.requested.remove(&place) {
                    requested.insert(place);
                }
            } else if self.is_used(&place) {
                self.enqueue(place, pending.due, pending.by_output);
            }
        }
        self.prune_facts();
        Some(Finished {
            changed: before.as_ref() != self.facts_at(place),
            failure,
            requested,
        })
    }

    pub fn facts(&self, pane: &str) -> Option<&RepoFacts> {
        self.facts_at(self.places.get(pane)?)
    }

    /// pane 当前所在位置是否已由探针确认不在仓库内。
    pub fn no_repo(&self, pane: &str) -> bool {
        self.places.get(pane).is_some_and(|place| self.no_repo.contains(place))
    }

    pub fn facts_at(&self, place: &PanePlace) -> Option<&RepoFacts> {
        self.facts.get(self.checkouts.get(place)?)
    }

    pub fn shared_facts(&self, panes: &[&str]) -> Option<&RepoFacts> {
        let mut checkouts = panes
            .iter()
            .map(|pane| self.checkouts.get(self.places.get(*pane)?));
        let first = checkouts.next()??;
        if !checkouts.all(|checkout| checkout == Some(first)) {
            return None;
        }
        self.facts.get(first)
    }

    /// 所有 pane 指向同一个 checkout 时，路径和 machine 一起取自该 checkout。
    pub fn space_place(&self, space: &Space) -> Option<PanePlace> {
        let facts = self.space_facts(space)?;
        let (pane, _) = space.first_pane()?;
        Some(PanePlace {
            cwd: facts.repo_root.clone(),
            machine: self.places.get(pane)?.machine.clone(),
        })
    }

    /// 只修正已经确认不在仓库内的旧 cwd。
    pub fn space_root(&self, space: &Space) -> Option<String> {
        let identity = self.worktree_places.get(&space.id)?;
        if space.worktree.is_some() || space.cwd.as_ref() != Some(&identity.cwd)
            || !self.no_repo.contains(identity)
        {
            return None;
        }
        let place = self.space_place(space)?;
        (place.machine == identity.machine && place.cwd != identity.cwd).then_some(place.cwd)
    }

    pub fn space_facts(&self, space: &Space) -> Option<&RepoFacts> {
        let mut panes = Vec::new();
        for tab in &space.tabs {
            tab.tree.panes(&mut panes);
        }
        let ids: Vec<_> = panes.into_iter().map(|(pane, _)| pane).collect();
        self.shared_facts(&ids)
    }

    /// 丢弃 machine 状态变化前的归属与在途结果。
    pub fn invalidate_machine(&mut self, machine: &str) {
        let matches = |place: &PanePlace| place.machine.as_deref() == Some(machine);
        self.visible
            .retain(|pane| self.places.get(pane).is_none_or(|place| !matches(place)));
        self.worktree_places.retain(|_, place| !matches(place));
        self.checkouts.retain(|place, _| !matches(place));
        self.no_repo.retain(|place| !matches(place));
        self.queue.retain(|place, _| !matches(place));
        if self
            .inflight
            .as_ref()
            .is_some_and(|item| matches(&item.request.place))
        {
            self.inflight = None;
        }
        self.prune_facts();
    }

    fn enqueue(&mut self, place: PanePlace, due: Instant, by_output: bool) {
        if by_output {
            for (other, pending) in &mut self.queue {
                if pending.by_output && same_checkout(&self.checkouts, &place, other) {
                    pending.due = pending.due.max(due);
                }
            }
        }
        self.queue
            .entry(place)
            .and_modify(|pending| {
                if !by_output {
                    pending.due = pending.due.min(due);
                    pending.by_output = false;
                } else if pending.by_output {
                    pending.due = pending.due.max(due);
                }
            })
            .or_insert(Pending { due, by_output });
    }

    fn is_used(&self, place: &PanePlace) -> bool {
        self.requested.contains(place)
            || self.places.values().any(|value| value == place)
            || self.worktree_places.values().any(|value| value == place)
    }

    fn forget_unused(&mut self, place: &PanePlace) {
        if !self.is_used(place) {
            self.checkouts.remove(place);
            self.no_repo.remove(place);
            self.queue.remove(place);
            if let Some(inflight) = &mut self.inflight {
                inflight.covered.remove(place);
            }
            self.prune_facts();
        }
    }

    fn prune_facts(&mut self) {
        self.facts
            .retain(|checkout, _| self.checkouts.values().any(|value| value == checkout));
    }
}

fn same_checkout(checkouts: &BTreeMap<PanePlace, Checkout>, a: &PanePlace, b: &PanePlace) -> bool {
    checkouts
        .get(a)
        .is_some_and(|checkout| checkouts.get(b) == Some(checkout))
}
