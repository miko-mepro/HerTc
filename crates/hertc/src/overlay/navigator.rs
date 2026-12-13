//! Navigator 的搜索、筛选与稳定选择。

use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::agent::Attention;
use crate::endpoint::{ActivateEndpoint, EndpointFocusTarget, EndpointState, MachineTarget};
use crate::input::keys::Combo;
use crate::overlay::text_input::TextInput;
use crate::render::title::stripped_terminal_title;
use crate::workspace::model::{Space, Workspace};

/// Navigator 行中可重新解析的结构或 machine 目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Focus(ActivateEndpoint),
    Machine(MachineTarget),
}

impl Target {
    pub fn structure(&self) -> Option<&EndpointFocusTarget> {
        match self {
            Self::Focus(request) => request.target.as_ref(),
            Self::Machine(_) => None,
        }
    }
}

/// 一次投影所需的 terminal、Git 与 agent 事实。
pub struct PaneFacts<'a> {
    pub created_ms: Option<u64>,
    pub name: Option<&'a str>,
    pub title: Option<&'a str>,
    pub cwd: Option<&'a str>,
    pub start_cwd: Option<&'a str>,
    pub branch: Option<&'a str>,
    pub agent: Option<&'static str>,
    pub attention: Attention,
}

/// 一行的显示内容及其稳定目标。
pub struct Row {
    pub target: Target,
    pub depth: u8,
    pub label: String,
    pub meta: String,
    pub detail: String,
    pub status: Option<Attention>,
    pub agent: Option<&'static str>,
    pub current: bool,
    pub stale: bool,
}

pub enum KeyAction {
    Consumed,
    Close,
    Confirm(Target),
    Peek(ActivateEndpoint),
    Diagnose(MachineTarget),
}

/// 当前查询、结果行与选择。刷新时保留目标标识供确认时复核。
pub struct Navigator {
    query: TextInput,
    search_focused: bool,
    filter: Option<Attention>,
    selected: Option<Target>,
    rows: Vec<Row>,
    scroll: usize,
    diagnostic: Option<MachineTarget>,
}

impl Navigator {
    pub fn new(focus: Option<ActivateEndpoint>) -> Self {
        Self {
            query: TextInput::new(""),
            search_focused: false,
            filter: None,
            selected: focus.map(Target::Focus),
            rows: Vec::new(),
            scroll: 0,
            diagnostic: None,
        }
    }

    /// 按结构顺序投影，machine 与 space 行随匹配的 pane 保留。
    pub fn project<'a>(
        &self,
        entry: &EndpointState,
        federated: bool,
        workspace: Option<&Workspace>,
        focus: Option<&str>,
        space_branch: impl Fn(&Space) -> Option<&'a str>,
        pane_facts: impl Fn(&str, &str) -> PaneFacts<'a>,
    ) -> Vec<Row> {
        let query = self.query.value().trim().to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        let matches = |text: &str| {
            if words.is_empty() {
                return true;
            }
            let text = text.to_lowercase();
            words.iter().all(|word| text.contains(*word))
        };
        let mut rows = Vec::new();
        let endpoint_matches = !words.is_empty() && matches(&entry.label);
        let stale = entry.connection().is_none();
        let depth = u8::from(federated);
        for space in workspace.into_iter().flat_map(|ws| &ws.spaces) {
            let start = rows.len();
            let branch = space_branch(space);
            let space_matches =
                matches(&space.label) || branch.is_some_and(matches) || endpoint_matches;
            let multiple_tabs = space.tabs.len() > 1;
            for tab in &space.tabs {
                let mut panes = Vec::new();
                tab.tree.panes(&mut panes);
                let multiple_panes = panes.len() > 1;
                let tab_name = (tab.custom_label || tab.label.parse::<usize>().is_err())
                    .then_some(tab.label.as_str());
                let tab_matches = space_matches || matches(&tab.label);
                for (index, (pane, terminal)) in panes.into_iter().enumerate() {
                    let facts = pane_facts(pane, terminal);
                    if self.filter.is_some_and(|filter| filter != facts.attention) {
                        continue;
                    }
                    let name = tab.tree.pane_label(pane).or(facts.name);
                    let title = facts.title.and_then(stripped_terminal_title);
                    let title = title.as_deref();
                    let label = if multiple_panes {
                        let label = name.or(title).or(facts.agent).unwrap_or("terminal");
                        match tab_name.filter(|tab_name| *tab_name != label) {
                            Some(tab_name) => format!("{tab_name} · {label} · {}", index + 1),
                            None => format!("{label} · {}", index + 1),
                        }
                    } else {
                        match name.or(tab_name).or(title) {
                            Some(label) => label.to_owned(),
                            None if multiple_tabs => {
                                format!("{} · {}", facts.agent.unwrap_or("terminal"), tab.label)
                            }
                            None => space.label.clone(),
                        }
                    };
                    let cwd = facts.cwd.unwrap_or_default();
                    if !(tab_matches
                        || matches(&label)
                        || matches(cwd)
                        || matches(pane)
                        || [facts.start_cwd, facts.branch, facts.agent, title]
                            .into_iter()
                            .flatten()
                            .any(matches))
                    {
                        continue;
                    }
                    rows.push(Row {
                        target: Target::Focus(ActivateEndpoint {
                            id: entry.id.clone(),
                            target: Some(EndpointFocusTarget::Pane {
                                space: space.id.clone(),
                                tab: tab.id.clone(),
                                pane: pane.to_owned(),
                                terminal: terminal.to_owned(),
                                created_ms: facts.created_ms,
                            }),
                        }),
                        depth: depth + 1,
                        label,
                        meta: cwd.to_owned(),
                        detail: format!("{} / {} / {pane}", space.label, tab.label),
                        status: Some(facts.attention),
                        agent: facts.agent,
                        current: focus == Some(pane),
                        stale,
                    });
                }
            }
            if rows.len() > start || (self.filter.is_none() && space_matches) {
                rows.insert(
                    start,
                    Row {
                        target: Target::Focus(ActivateEndpoint {
                            id: entry.id.clone(),
                            target: Some(EndpointFocusTarget::Space(space.id.clone())),
                        }),
                        depth,
                        label: space.label.clone(),
                        meta: branch.unwrap_or_default().to_owned(),
                        detail: space.cwd.clone().unwrap_or_default(),
                        status: None,
                        agent: None,
                        current: false,
                        stale,
                    },
                );
            }
        }
        let machines: Vec<_> = entry
            .machine_rows(federated)
            .filter_map(|machine| {
                let endpoint = matches!(machine.target, MachineTarget::Endpoint(_));
                let diagnosing = self.diagnostic.as_ref() == Some(&machine.target);
                let show = diagnosing
                    || self.filter.is_none() && (words.is_empty() || matches(&machine.label))
                    || endpoint && !rows.is_empty();
                let mut meta = machine.status.to_owned();
                if !endpoint && machine.stale {
                    meta = format!("cached · {meta}");
                }
                if !show {
                    return None;
                }
                let mut detail = machine_detail(&machine.label, &meta, machine.reason);
                if diagnosing && endpoint && let Some(connection) = entry.connection() {
                    detail.push('\n');
                    detail.push_str(crate::endpoint::attach_diagnostic(connection));
                }
                Some(Row {
                    target: Target::Machine(machine.target),
                    depth: if endpoint { 0 } else { depth },
                    detail,
                    label: machine.label,
                    meta,
                    status: None,
                    agent: None,
                    current: false,
                    stale: machine.stale,
                })
            })
            .collect();
        machines.into_iter().chain(rows).collect()
    }

    pub fn refresh(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        if self.selected.is_none() {
            let index = self
                .rows
                .iter()
                .position(|row| {
                    matches!(
                        row.target.structure(),
                        Some(EndpointFocusTarget::Pane { .. })
                    )
                })
                .unwrap_or(0);
            self.select_index(index);
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| Some(&row.target) == self.selected.as_ref())
    }

    pub fn contains(&self, target: &Target) -> bool {
        self.rows.iter().any(|row| row.target == *target)
    }

    pub fn select(&mut self, target: Target) {
        self.selected = Some(target);
    }

    pub fn open_diagnostic(&mut self, target: MachineTarget) {
        self.diagnostic = Some(target);
    }

    pub fn diagnostic(&self) -> Option<&MachineTarget> {
        self.diagnostic.as_ref()
    }

    pub fn diagnostic_detail(&self) -> Option<&str> {
        let target = self.diagnostic.as_ref()?;
        Some(
            self.rows
                .iter()
                .find_map(|row| match &row.target {
                    Target::Machine(machine) if machine == target => Some(row.detail.as_str()),
                    _ => None,
                })
                .unwrap_or("machine 已变化"),
        )
    }

    pub fn close_diagnostic(&mut self) {
        self.diagnostic = None;
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
        self.scroll = 0;
    }

    pub fn focus_search(&mut self) {
        self.search_focused = true;
        if self.filter.take().is_some() {
            self.clear_selection();
        }
    }

    pub fn search_focused(&self) -> bool {
        self.search_focused
    }

    pub fn query(&self) -> &TextInput {
        &self.query
    }

    pub fn filter_label(&self) -> Option<&'static str> {
        self.filter.map(status_label)
    }

    pub fn paste_target_active(&self) -> bool {
        self.diagnostic.is_none() && self.search_focused
    }

    pub(super) fn paste(&mut self, text: &str) {
        if self.paste_target_active() && self.query.insert(text) {
            self.clear_selection();
        }
    }

    pub fn visible(&mut self, height: usize) -> Range<usize> {
        let mut scroll = self.scroll.min(self.rows.len().saturating_sub(height));
        if let Some(index) = self.selected_index() {
            scroll = scroll
                .max(index.saturating_sub(height.saturating_sub(1)))
                .min(index);
        }
        self.scroll = scroll;
        scroll..(scroll + height).min(self.rows.len())
    }

    pub fn scroll_to(&mut self, top: usize, height: usize) {
        if height == 0 || self.rows.is_empty() {
            return;
        }
        self.scroll = top.min(self.rows.len().saturating_sub(height));
        let index = self.selected_index().unwrap_or(self.scroll);
        self.select_index(index.clamp(self.scroll, self.scroll + height - 1));
    }

    pub fn move_selection(&mut self, delta: isize) {
        let index = self.selected_index().map_or(0, |index| {
            index
                .saturating_add_signed(delta)
                .min(self.rows.len().saturating_sub(1))
        });
        self.select_index(index);
    }

    pub fn key(&mut self, key: KeyEvent) -> KeyAction {
        let combo = Combo::from_key(key.code, key.modifiers);
        let plain = combo.mods.is_empty();
        let ctrl = combo.mods == KeyModifiers::CONTROL;
        if self.diagnostic.is_some() {
            if combo.code == KeyCode::Esc {
                self.close_diagnostic();
            } else if combo.code == KeyCode::Enter
                && let Some(target @ MachineTarget::Endpoint(_)) = &self.diagnostic
            {
                return KeyAction::Confirm(Target::Machine(target.clone()));
            }
            return KeyAction::Consumed;
        }
        match combo.code {
            KeyCode::Esc if self.search_focused => self.search_focused = false,
            KeyCode::Esc => return KeyAction::Close,
            KeyCode::Enter => {
                return self
                    .selected
                    .clone()
                    .map_or(KeyAction::Consumed, KeyAction::Confirm);
            }
            _ if self.search_focused => {
                let previous = self.query.value().to_owned();
                let edited = self.query.key(key).is_some();
                if edited && self.query.value() != previous {
                    self.clear_selection();
                } else if !edited {
                    match combo.code {
                        KeyCode::Up if plain => self.move_selection(-1),
                        KeyCode::Down if plain => self.move_selection(1),
                        KeyCode::Char('p') if ctrl => self.move_selection(-1),
                        KeyCode::Char('n') if ctrl => self.move_selection(1),
                        _ => {}
                    }
                }
            }
            KeyCode::Up | KeyCode::Char('k') if plain => self.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') if plain => self.move_selection(1),
            KeyCode::Left | KeyCode::Right if plain => {
                self.move_space(combo.code == KeyCode::Right)
            }
            KeyCode::Char('u') if ctrl => self.move_selection(-8),
            KeyCode::Char('d') if ctrl => self.move_selection(8),
            KeyCode::Home if plain => self.clear_selection(),
            KeyCode::End if plain => self.select_index(self.rows.len().saturating_sub(1)),
            KeyCode::Char('G') if combo.mods.difference(KeyModifiers::SHIFT).is_empty() => {
                self.select_index(self.rows.len().saturating_sub(1));
            }
            KeyCode::Char('/') if combo.mods.difference(KeyModifiers::SHIFT).is_empty() => {
                self.focus_search();
            }
            KeyCode::Char('p') if plain => {
                if let Some(Target::Focus(request)) = &self.selected
                    && matches!(request.target, Some(EndpointFocusTarget::Pane { .. }))
                {
                    return KeyAction::Peek(request.clone());
                }
            }
            KeyCode::Char('r') if plain => {
                if let Some(Target::Machine(target)) = &self.selected {
                    return KeyAction::Diagnose(target.clone());
                }
            }
            KeyCode::Backspace if plain && self.filter.is_some() => self.set_filter(None),
            KeyCode::Char('a') if plain => self.set_filter(None),
            KeyCode::Char('b') if plain => self.set_filter(Some(Attention::Blocked)),
            KeyCode::Char('w') if plain => self.set_filter(Some(Attention::Working)),
            KeyCode::Char('i') if plain => self.set_filter(Some(Attention::Idle)),
            KeyCode::Char('d') if plain => self.set_filter(Some(Attention::Done)),
            _ => {}
        }
        KeyAction::Consumed
    }

    fn select_index(&mut self, index: usize) {
        if let Some(row) = self.rows.get(index) {
            self.selected = Some(row.target.clone());
        }
    }

    fn set_filter(&mut self, filter: Option<Attention>) {
        self.query.clear();
        self.filter = filter;
        self.clear_selection();
    }

    fn move_space(&mut self, forward: bool) {
        let Some(selected) = self.selected_index() else {
            self.select_index(0);
            return;
        };
        let space_index = self.rows[..=selected]
            .iter()
            .rposition(|row| {
                !matches!(
                    row.target.structure(),
                    Some(EndpointFocusTarget::Pane { .. })
                )
            })
            .unwrap_or(selected);
        let mut spaces = self.rows.windows(2).enumerate().filter(|(index, pair)| {
            matches!(
                pair[0].target.structure(),
                Some(EndpointFocusTarget::Space(_))
            ) && matches!(
                pair[1].target.structure(),
                Some(EndpointFocusTarget::Pane { .. })
            ) && if forward {
                *index > space_index
            } else {
                *index < space_index
            }
        });
        let next = if forward {
            spaces.next()
        } else {
            spaces.next_back()
        };
        if let Some((index, _)) = next {
            self.select_index(index + 1);
        }
    }
}

fn machine_detail(label: &str, status: &str, reason: Option<&str>) -> String {
    let mut detail = format!("{label} · {status}");
    if let Some(reason) = reason {
        detail.push('\n');
        detail.extend(
            reason
                .chars()
                .filter(|c| *c == '\n' || !c.is_control())
                .take(4096),
        );
    }
    detail
}

/// Navigator 状态筛选与行状态共用的显示名。
pub fn status_label(status: Attention) -> &'static str {
    match status {
        Attention::Blocked => "blocked",
        Attention::Working => "working",
        Attention::Idle => "idle",
        Attention::Done => "done",
        Attention::Unknown => "unknown",
    }
}
