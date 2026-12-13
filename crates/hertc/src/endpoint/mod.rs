//! 已登记的 SSH endpoint 与它们的稳定身份。

mod catalog;
mod supervisor;

pub use catalog::{EndpointCatalog, ProfileId, SavedSshEndpoint};
pub use supervisor::{
    ClientEndpointId, EndpointChange, EndpointRegistry, EndpointSnapshot, EndpointState,
    EndpointUpdate,
};

pub use crate::workspace::ops::Target as EndpointFocusTarget;

/// 协议代 1 的 attach 首帧是 DATA 重绘，hello 不逐项报告程序的既存外观。
pub fn attach_diagnostic(connection: &hertc_engine::session::Connection) -> &'static str {
    if connection.supports_method("terminal.attach") || connection.supports_feature("attach") {
        "attach 首帧按 DATA 重绘。首帧未携带的光标形状、程序默认色与调色板、OSC 8 链接和 Kitty 图形，需要后续终端输出提供。"
    } else {
        "hello 未声明 terminal.attach 或 attach 特性，无法确认首帧能力。"
    }
}

/// machine 行所属的 endpoint 及 core 登记的永久标识。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineTarget {
    Endpoint(ClientEndpointId),
    Managed {
        endpoint: ClientEndpointId,
        id: String,
    },
}

impl MachineTarget {
    pub fn endpoint(&self) -> &ClientEndpointId {
        match self {
            Self::Endpoint(id) | Self::Managed { endpoint: id, .. } => id,
        }
    }
}

/// 对应连接报告的 machine 状态，可用于导航和诊断。
pub struct MachineRow<'a> {
    pub target: MachineTarget,
    pub label: String,
    pub status: &'a str,
    pub stale: bool,
    pub reason: Option<&'a str>,
}

impl EndpointState {
    pub fn machine_rows(&self, show_endpoint: bool) -> impl Iterator<Item = MachineRow<'_>> {
        let endpoint = (show_endpoint || self.machine_error.is_some()).then(|| MachineRow {
            target: MachineTarget::Endpoint(self.id.clone()),
            label: self.label.clone(),
            status: self.status(),
            stale: self.connection().is_none(),
            reason: self.error.as_deref().or(self.machine_error.as_deref()),
        });
        endpoint
            .into_iter()
            .chain(self.machines.iter().map(|machine| MachineRow {
                target: MachineTarget::Managed {
                    endpoint: self.id.clone(),
                    id: machine.id.clone(),
                },
                label: format!("{} / {}", self.label, machine.name),
                status: &machine.state,
                stale: !self.machines_current(),
                reason: machine.why.as_deref().or(self.machine_error.as_deref()),
            }))
    }
}

/// 一次 endpoint 激活；未指定结构目标时恢复该 endpoint 的导航位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivateEndpoint {
    pub id: ClientEndpointId,
    pub target: Option<EndpointFocusTarget>,
}
