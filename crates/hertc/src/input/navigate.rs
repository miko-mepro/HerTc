//! 导航模式的预览目标与确认时的有效性检查。

use crate::endpoint::{ActivateEndpoint, ClientEndpointId, MachineTarget};

/// 导航模式的一个条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavEntry {
    /// machine 在登记的 endpoint 中的稳定目标。
    Machine(MachineTarget),
    /// 新建 space。
    NewWorkspace,
    /// 新建 tab。
    NewTab,
    /// 切到一个 space。
    Space(String),
    /// 其他 endpoint 的 space。
    EndpointSpace {
        endpoint: ClientEndpointId,
        space: String,
    },
    /// 切到一个 tab。
    Tab {
        /// 所属 space。
        space: String,
        /// tab 标识。
        tab: String,
    },
    /// 聚焦一个 agent 所在的 pane。
    Agent {
        /// 所属 space。
        space: String,
        /// 所属 tab。
        tab: String,
        /// 目标 pane。
        pane: String,
    },
    /// agent 所在的 endpoint 与 pane 身份。
    EndpointAgent(ActivateEndpoint),
    /// 执行已绘制的菜单动作。
    Menu(crate::overlay::global_menu::GlobalMenuAction),
}

impl NavEntry {
    /// 条目所属的 space；新建项与菜单项不属于任何 space。
    pub fn space(&self) -> Option<&str> {
        match self {
            Self::Space(space) => Some(space),
            Self::Tab { space, .. } | Self::Agent { space, .. } => Some(space),
            Self::Machine(_)
            | Self::EndpointSpace { .. }
            | Self::EndpointAgent(_)
            | Self::NewWorkspace
            | Self::NewTab
            | Self::Menu(_) => None,
        }
    }
}

/// 导航模式的选中项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Navigate {
    selected: NavEntry,
    /// 单列 switcher 从条目区顶部滚过的行数。
    pub mobile_scroll: usize,
    /// 下一帧把键盘选中的 space 滚入视口。
    pub reveal_mobile_workspace: bool,
}

/// 确认结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirm {
    /// 选中项仍然有效，按该条目切换。
    Accept(NavEntry),
    /// 选中项已失效，不动结构。
    Stale,
}

impl Navigate {
    /// 从当前条目开始预览。
    pub fn enter(selected: NavEntry) -> Self {
        Self {
            selected,
            mobile_scroll: 0,
            reveal_mobile_workspace: false,
        }
    }

    /// 当前选中的条目。
    pub fn selected_entry(&self) -> &NavEntry {
        &self.selected
    }

    /// 当前选中条目所属的 space。
    pub fn selected(&self) -> Option<&str> {
        self.selected.space()
    }

    /// 按当前显示顺序预览相邻 space，可在首尾夹取或回绕。
    pub fn move_space(&mut self, spaces: &[String], forward: bool, clamped: bool) {
        let entries: Vec<_> = spaces.iter().cloned().map(NavEntry::Space).collect();
        self.move_entry(&entries, forward, clamped);
    }

    pub fn move_entry(&mut self, entries: &[NavEntry], forward: bool, clamped: bool) {
        if entries.is_empty() {
            return;
        }
        let current = entries.iter().position(|entry| *entry == self.selected).or_else(|| {
            let space = self.selected()?;
            entries.iter().position(|entry| entry.space() == Some(space))
        });
        let last = entries.len() - 1;
        let next = match current {
            Some(current) if forward && clamped => (current + 1).min(last),
            Some(current) if forward => (current + 1) % entries.len(),
            Some(current) if clamped => current.saturating_sub(1),
            Some(current) => (current + last) % entries.len(),
            None if forward => 0,
            None => last,
        };
        self.selected = entries[next].clone();
        self.reveal_mobile_workspace = true;
    }

    /// 确认当前仍存在的目标。
    pub fn confirm(&self, exists: impl FnOnce(&NavEntry) -> bool) -> Confirm {
        if exists(&self.selected) {
            Confirm::Accept(self.selected.clone())
        } else {
            Confirm::Stale
        }
    }
}
