//! 准备目标结构与可见终端流，再交回主循环切换画面和输入。

use std::future::Future;
use std::pin::Pin;

use hertc_engine::session::Connection;
use ratatui::layout::Rect as ScreenRect;
use tokio::task::JoinSet;

use super::*;

const ACTIVATE_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct Activation {
    pub request: ActivateEndpoint,
    pub opening: Option<Opening>,
    pub deadline: Instant,
    pub navigator: bool,
    pub switcher: bool,
    pub notification: Option<u64>,
}

pub(super) struct Opening {
    pub generation: u64,
    pub layout: ActivationLayout,
    pub prepared: Pin<Box<dyn Future<Output = Result<PreparedEndpoint, String>>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ActivationLayout {
    screen: ScreenRect,
    chrome: chrome::LayoutOptions,
    borders: config::PaneBorders,
    gaps: bool,
    outer: bool,
    gutter: bool,
}

pub(super) struct PreparedEndpoint {
    pub app: App<'static>,
    pub records: Vec<TerminalRecord>,
    pub panes: Vec<PreparedPane>,
}

pub(super) struct PreparedPane {
    pub target: Arc<AttachTarget>,
    pub content: Rect,
    pub attached: Attached,
    pub first_frame: Vec<u8>,
}

impl Activation {
    pub fn new(request: ActivateEndpoint, navigator: bool, switcher: bool) -> Self {
        Self {
            request,
            opening: None,
            deadline: Instant::now() + ACTIVATE_TIMEOUT,
            navigator,
            switcher,
            notification: None,
        }
    }

    pub fn open(&mut self, connection: Connection, generation: u64, layout: ActivationLayout) {
        let target = self.request.target.clone();
        self.opening = Some(Opening {
            generation,
            layout,
            prepared: Box::pin(prepare(connection, target, layout)),
        });
    }
}

impl ActivationLayout {
    pub fn new(size: ratatui::layout::Size, sidebar: &Sidebar, ui: &config::Ui) -> Self {
        Self {
            screen: ScreenRect::new(0, 0, size.width, size.height),
            chrome: sidebar.layout_options(0),
            borders: ui.pane_borders,
            gaps: ui.pane_gaps,
            outer: ui.pane_outer_borders,
            gutter: ui.pane_scrollbars,
        }
    }

    fn visible(self, app: &App<'_>) -> Result<Vec<(String, String, Rect)>, app::Error> {
        let tab = app
            .workspace()
            .tab(app.space(), app.tab())
            .ok_or(app::Error::Empty)?;
        if tab.tree.terminal(&tab.focus).is_none() {
            return Err(app::Error::Workspace(OpError::PaneNotFound(
                tab.focus.clone(),
            )));
        }
        let chrome = chrome::layout(
            self.screen,
            chrome::LayoutOptions {
                tab_count: app.tab_count(),
                ..self.chrome
            },
        );
        let geometry = layout::tab_geometry(
            tab,
            layout::from_ratatui(chrome.content),
            self.borders,
            self.gaps,
            self.outer,
        );
        let hits = hits::Hits::from_geometry(&geometry, self.gutter, None);
        Ok(attach_rects(&hits, tab))
    }
}

async fn prepare(
    connection: Connection,
    target: Option<EndpointFocusTarget>,
    layout: ActivationLayout,
) -> Result<PreparedEndpoint, String> {
    let client = connection.client();
    let docs = Documents::owned(client.clone());
    let doc = docs
        .read(state::DOC)
        .await
        .map_err(|error| error.to_string())?;
    let mut app = App::from_document(Terminals::owned(client.clone()), docs, &doc)
        .map_err(|error| error.to_string())?;
    if let Some(target) = &target {
        app.select_target(target, true)
            .await
            .map_err(|error| error.to_string())?;
    }
    let records = Terminals::new(client)
        .list(false)
        .await
        .map_err(|error| error.to_string())?
        .terminals;
    if let Some(EndpointFocusTarget::Pane {
        terminal,
        created_ms,
        ..
    }) = &target
        && !records.iter().any(|record| {
            record.address == *terminal
                && created_ms.is_none_or(|created| created == record.created_ms)
        })
    {
        return Err(format!("终端 {terminal} 的身份已变化"));
    }
    let mut opening = JoinSet::new();
    for (pane, terminal, content) in layout.visible(&app).map_err(|error| error.to_string())? {
        if terminal.is_empty() {
            continue;
        }
        let created = records
            .iter()
            .find(|record| record.address == terminal)
            .ok_or_else(|| format!("终端 {terminal} 不在 inventory"))?
            .created_ms;
        let target = Arc::new(AttachTarget {
            space: app.space().to_owned(),
            tab: app.tab().to_owned(),
            pane,
            terminal,
            created_ms: Some(created),
            popup: false,
        });
        opening.spawn(first_frame(connection.endpoint().clone(), target, content));
    }
    let mut panes = Vec::new();
    while let Some(pane) = opening.join_next().await {
        panes.push(pane.map_err(|error| error.to_string())??);
    }
    let docs = Documents::new(client);
    let terminals = Terminals::new(client);
    let latest = docs
        .read(state::DOC)
        .await
        .map_err(|error| error.to_string())?;
    if latest.version != app.doc_version() {
        return Err("准备画面期间结构已变化".into());
    }
    let records = terminals
        .list(false)
        .await
        .map_err(|error| error.to_string())?
        .terminals;
    for pane in &panes {
        if !records.iter().any(|record| {
            record.address == pane.target.terminal
                && Some(record.created_ms) == pane.target.created_ms
        }) {
            return Err(format!("终端 {} 的身份已变化", pane.target.terminal));
        }
    }
    Ok(PreparedEndpoint {
        app,
        records,
        panes,
    })
}

async fn first_frame(
    endpoint: Endpoint,
    target: Arc<AttachTarget>,
    content: Rect,
) -> Result<PreparedPane, String> {
    let mut attached = open_pane(&endpoint, &target, content.w, content.h)
        .await
        .map_err(|error| format!("{}：{}", target.terminal, error.text()))?;
    loop {
        match attached
            .next()
            .await
            .map_err(|error| format!("{}：{error}", target.terminal))?
        {
            Some(StreamEvent::Repaint(first_frame)) => {
                return Ok(PreparedPane {
                    target,
                    content,
                    attached,
                    first_frame,
                });
            }
            Some(StreamEvent::Closed(reason)) => {
                return Err(format!(
                    "{}：{}",
                    target.terminal,
                    PaneEnd::from_close(&reason).text()
                ));
            }
            Some(StreamEvent::Resize { .. } | StreamEvent::Control { .. }) => {}
            Some(StreamEvent::Output(_)) | None => {
                return Err(format!("{} 的 attach 首帧不可用", target.terminal));
            }
        }
    }
}
