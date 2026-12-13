//! 每个 endpoint 的 popup 槽位与终端生命周期。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hc_proto::client::CallError;
use hc_proto::events::{EventParams, event_kind};
use hc_proto::jsonrpc::error_kind;
use hc_proto::terminal::{RunParams, Terminal};
use hertc_engine::document::Documents;
use hertc_engine::terminal::Terminals;
use ratatui::layout::Rect;
use serde::{Deserialize, Serialize};

use crate::workspace::state;

const DOC: &str = "hertc.popup";
const REQUEST_LABEL: &str = "hertc.popup";
const RUN_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_ATTEMPTS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PopupSize {
    Cells(u16),
    Percent(u8),
}

impl PopupSize {
    pub fn parse(value: &str) -> Result<Self, String> {
        if let Some(percent) = value.strip_suffix('%') {
            return percent.parse::<u8>().ok().filter(|p| (1..=100).contains(p))
                .map(Self::Percent)
                .ok_or_else(|| "百分比必须在 1% 至 100% 之间".into());
        }
        value.parse::<u16>().map(Self::Cells)
            .map_err(|_| "必须是单元格数或 80% 形式的百分比".into())
    }

    fn resolve(self, available: u16) -> u16 {
        match self {
            Self::Cells(cells) => cells,
            Self::Percent(percent) => (u32::from(available) * u32::from(percent) / 100) as u16,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopupGeometry {
    pub width: Option<PopupSize>,
    pub height: Option<PopupSize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupResolvedGeometry {
    pub outer: Rect,
    pub inner: Rect,
}

/// 上游 `popup_size::resolve_popup_geometry` 的最小边框和 gutter 规则。
pub fn resolve_popup_geometry(size: PopupGeometry, area: Rect) -> Option<PopupResolvedGeometry> {
    if area.width < 6 || area.height < 4 {
        return None;
    }
    let width = size.width.map_or(area.width / 2, |size| size.resolve(area.width)).clamp(6, area.width);
    let height = size.height.map_or(area.height / 2, |size| size.resolve(area.height)).clamp(4, area.height);
    let x = area.x + (area.width - width) / 2;
    let y = area.y + (area.height - height) / 2;
    let pane_width = width - 2;
    let cols = pane_width - u16::from(pane_width > 4);
    Some(PopupResolvedGeometry {
        outer: Rect::new(x, y, width, height),
        inner: Rect::new(x + 1, y + 1, cols, height - 2),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopupTerminal {
    pub address: String,
    pub created_ms: u64,
}

impl From<&Terminal> for PopupTerminal {
    fn from(terminal: &Terminal) -> Self {
        Self { address: terminal.address.clone(), created_ms: terminal.created_ms }
    }
}

impl PopupTerminal {
    fn matches(&self, terminal: &Terminal) -> bool {
        self.address == terminal.address && self.created_ms == terminal.created_ms
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopupPane {
    pub owner_tab: String,
    pub title: String,
    pub geometry: PopupGeometry,
    pub terminal: Option<PopupTerminal>,
    request: u64,
    on: Option<String>,
    pending_until_ms: u64,
    closing: bool,
}

impl PopupPane {
    pub fn pane_id(&self) -> String {
        format!("{DOC}/{}", self.request)
    }

    pub fn active_terminal(&self) -> Option<&PopupTerminal> {
        if self.closing { None } else { self.terminal.as_ref() }
    }

    pub fn occupies(&self, tab: &str) -> bool {
        !self.closing && self.owner_tab == tab
    }

    pub fn needs_reconcile(&self) -> bool {
        self.closing || self.terminal.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PopupSnapshot {
    pub version: u64,
    pub pane: Option<PopupPane>,
}

pub fn is_popup_doc(event: &EventParams) -> bool {
    event.kind == event_kind::DOC && event.data.get("name").and_then(serde_json::Value::as_str) == Some(DOC)
}

pub fn is_popup_terminal(terminal: &Terminal) -> bool {
    request_id(terminal).is_some()
}

fn request_id(terminal: &Terminal) -> Option<u64> {
    terminal.labels.get(REQUEST_LABEL)?.parse().ok()
}

#[derive(Debug)]
pub enum Error {
    Busy,
    OwnerGone,
    Call(CallError),
    Document(String),
    Terminal(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => f.write_str("ui_busy：popup 槽位已占用"),
            Self::OwnerGone => f.write_str("popup 的 owner tab 已关闭"),
            Self::Call(error) => write!(f, "popup：{error}"),
            Self::Document(reason) => write!(f, "{DOC}：{reason}"),
            Self::Terminal(reason) => write!(f, "popup 终端：{reason}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<CallError> for Error {
    fn from(error: CallError) -> Self {
        Self::Call(error)
    }
}

async fn reserve(
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    owner_tab: &str,
    title: &str,
    geometry: PopupGeometry,
    on: Option<&str>,
) -> Result<u64, Error> {
    for _ in 0..MAX_ATTEMPTS {
        let slot = reconcile(docs, terminals).await?;
        if slot.pane.is_some() {
            return Err(Error::Busy);
        }
        if !owner_exists(docs, owner_tab).await? {
            return Err(Error::OwnerGone);
        }
        // CAS 版本在 endpoint 内单调递增，后续槽位不会重用这个创建身份。
        let request = slot.version.checked_add(1).ok_or_else(|| Error::Document("版本已耗尽".into()))?;
        let popup = PopupPane {
            owner_tab: owner_tab.to_owned(),
            title: title.to_owned(),
            geometry,
            terminal: None,
            request,
            on: on.map(str::to_owned),
            pending_until_ms: now_ms().saturating_add(RUN_TIMEOUT.as_millis() as u64),
            closing: false,
        };
        if write(docs, slot.version, Some(&popup)).await?.is_some() {
            return Ok(request);
        }
    }
    Err(Error::Busy)
}

/// 先占用槽位，再启动有同一创建身份的终端。
pub async fn open(
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    owner_tab: &str,
    title: &str,
    geometry: PopupGeometry,
    mut params: RunParams,
) -> Result<PopupSnapshot, Error> {
    let request = reserve(docs, terminals, owner_tab, title, geometry, params.on.as_deref()).await?;
    params.labels.insert(REQUEST_LABEL.into(), request.to_string());
    params.no_notify = true;
    params.no_parent = true;
    params.rm = true;
    params.keep = false;
    params.wait = false;
    match terminals.run(params).await {
        Ok(result) if request_id(&result.terminal) == Some(request) => {
            // 即使终端在下一次 list 前已经退出，也有明确的创建结果。
            update_request(docs, request, |popup| {
                popup.terminal = Some(PopupTerminal::from(&result.terminal));
                popup.pending_until_ms = 0;
            }).await?;
            reconcile(docs, terminals).await
        }
        Ok(_) => Err(Error::Terminal("terminal.run 未返回创建身份".into())),
        Err(error) => {
            if matches!(error, CallError::Unsupported { .. } | CallError::TooLarge { .. } | CallError::Full)
                || error.is_kind(error_kind::INVALID_PARAMS)
                || error.is_kind("spawn_failed")
            {
                update_request(docs, request, |popup| {
                    popup.closing = true;
                    popup.pending_until_ms = 0;
                }).await?;
                reconcile(docs, terminals).await?;
            }
            Err(error.into())
        }
    }
}

/// 只关闭调用方捕获的 popup。另一个实例后来打开的 popup 仍保持原状。
pub async fn close(docs: &Documents<'_>, terminals: &Terminals<'_>, request: u64) -> Result<(), Error> {
    update_request(docs, request, |popup| popup.closing = true).await?;
    reconcile(docs, terminals).await?;
    Ok(())
}

async fn update_request(
    docs: &Documents<'_>,
    request: u64,
    update: impl Fn(&mut PopupPane),
) -> Result<(), Error> {
    for _ in 0..MAX_ATTEMPTS {
        let (version, current) = read(docs).await?;
        let Some(mut popup) = current.filter(|popup| popup.request == request) else { return Ok(()) };
        update(&mut popup);
        if write(docs, version, Some(&popup)).await?.is_some() {
            return Ok(());
        }
    }
    Err(Error::Busy)
}

/// 恢复晚到的创建，释放已退出的终端，清理早于当前 CAS 版本的游离终端。
pub async fn reconcile(docs: &Documents<'_>, terminals: &Terminals<'_>) -> Result<PopupSnapshot, Error> {
    for _ in 0..MAX_ATTEMPTS {
        let (version, current) = read(docs).await?;
        if version == 0 {
            return Ok(PopupSnapshot::default());
        }
        let inventory = terminals.list(false).await?;
        let request = current.as_ref().map(|popup| popup.request);
        for terminal in inventory.terminals.iter().filter(|terminal| terminal.state == "live") {
            if let Some(id) = request_id(terminal).filter(|id| *id <= version && Some(*id) != request) {
                terminate(terminals, &terminal.into(), id).await?;
            }
        }
        let Some(mut popup) = current else { return Ok(PopupSnapshot { version, pane: None }) };
        let owner = owner_exists(docs, &popup.owner_tab).await?;
        if !owner && !popup.closing {
            popup.closing = true;
            write(docs, version, Some(&popup)).await?;
            continue;
        }
        let live = inventory.terminals.iter().find(|terminal| {
            terminal.state == "live" && request_id(terminal) == Some(popup.request)
        });
        let online = popup.on.as_ref().is_none_or(|on| inventory.machines.iter().any(|machine| {
            (machine.name == *on || machine.id == *on) && machine.state == "connected"
        }));
        if let Some(terminal) = &popup.terminal {
            if !online && live.is_none() {
                return Ok(PopupSnapshot { version, pane: Some(popup) });
            }
            if popup.closing {
                terminate(terminals, terminal, popup.request).await?;
            } else if live.is_some_and(|record| terminal.matches(record))
                || get_live(terminals, terminal, popup.request).await?.is_some()
            {
                return Ok(PopupSnapshot { version, pane: Some(popup) });
            }
        } else if let Some(live) = live {
            let terminal = PopupTerminal::from(live);
            if popup.closing {
                terminate(terminals, &terminal, popup.request).await?;
            } else {
                popup.terminal = Some(terminal);
                if let Some(version) = write(docs, version, Some(&popup)).await? {
                    return Ok(PopupSnapshot { version, pane: Some(popup) });
                }
                continue;
            }
        } else {
            if popup.pending_until_ms != 0 && (now_ms() < popup.pending_until_ms || !online) {
                return Ok(PopupSnapshot { version, pane: Some(popup) });
            }
        }
        if let Some(version) = write(docs, version, None).await? {
            return Ok(PopupSnapshot { version, pane: None });
        }
    }
    Err(Error::Busy)
}

async fn get_live(terminals: &Terminals<'_>, target: &PopupTerminal, request: u64) -> Result<Option<Terminal>, Error> {
    match terminals.get(&target.address).await {
        Ok(record) => Ok((target.matches(&record) && request_id(&record) == Some(request)
            && record.state == "live").then_some(record)),
        Err(error) if error.is_not_found() => Ok(None),
        Err(error) => Err(error.into()),
    }
}

async fn terminate(terminals: &Terminals<'_>, target: &PopupTerminal, request: u64) -> Result<(), Error> {
    if get_live(terminals, target, request).await?.is_none() {
        return Ok(());
    }
    match terminals.kill(&target.address).await {
        Ok(terminal) if target.matches(&terminal) && terminal.state == "finished" => Ok(()),
        Err(error) if error.is_not_found() => Ok(()),
        result => {
            if get_live(terminals, target, request).await?.is_none() {
                return Ok(());
            }
            Err(result.err().map_or_else(|| Error::Terminal(format!("{} 仍在运行", target.address)), Error::Call))
        }
    }
}

async fn owner_exists(docs: &Documents<'_>, owner_tab: &str) -> Result<bool, Error> {
    let doc = docs.read(state::DOC).await?;
    let workspace = state::workspace_from_doc(&doc).map_err(|error| Error::Document(error.to_string()))?;
    Ok(workspace.is_some_and(|workspace| workspace.spaces.iter().any(|space| {
        space.tabs.iter().any(|tab| tab.id == owner_tab)
    })))
}

async fn read(docs: &Documents<'_>) -> Result<(u64, Option<PopupPane>), Error> {
    let doc = docs.read(DOC).await?;
    let popup = serde_json::from_value(doc.value).map_err(|error| Error::Document(error.to_string()))?;
    Ok((doc.version, popup))
}

async fn write(docs: &Documents<'_>, version: u64, value: Option<&PopupPane>) -> Result<Option<u64>, Error> {
    let value = serde_json::to_value(value).map_err(|error| Error::Document(error.to_string()))?;
    match docs.write(DOC, value, version).await {
        Ok(result) => Ok(Some(result.version)),
        Err(error) if error.is_kind(error_kind::CONFLICT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis().min(u128::from(u64::MAX)) as u64
}
