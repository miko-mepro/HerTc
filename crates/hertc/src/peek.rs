//! Navigator 中目标 pane 的只读 attach 与画面。

use std::future::Future;
use std::pin::Pin;

use hertc::render::vt::PaneVt;
use hertc_engine::session::Connection;
use ratatui::buffer::Buffer;
use ratatui::widgets::{Block, Clear, Widget};

use super::*;

pub(super) struct Peek {
    pub request: ActivateEndpoint,
    generation: u64,
    stream: Stream,
    size: (u16, u16),
    repaint: bool,
    vt: Option<PaneVt>,
    deadline: Option<Instant>,
}

enum Stream {
    Opening(Pin<Box<dyn Future<Output = Result<Attached, String>>>>),
    Observing(Attached),
}

pub(super) enum Update {
    Opened(Attached),
    Frame(StreamEvent),
}

impl Peek {
    pub fn open(request: ActivateEndpoint, entry: &EndpointState) -> Result<Self, String> {
        let Some(target @ EndpointFocusTarget::Pane { .. }) = request.target.clone() else {
            return Err("请选择一个 pane".into());
        };
        let connection = entry
            .connection()
            .filter(|connection| !connection.client().is_closed())
            .ok_or_else(|| entry.error.clone().unwrap_or_else(|| "连接中".into()))?;
        Ok(Self {
            request,
            generation: entry.generation(),
            stream: Stream::Opening(Box::pin(open_observer(connection.clone(), target))),
            size: (0, 0),
            repaint: false,
            vt: None,
            deadline: Some(Instant::now() + Duration::from_secs(8)),
        })
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub fn validate(&self, entry: &EndpointState, workspace: &Workspace) -> Result<(), String> {
        if entry.generation() != self.generation
            || entry
                .connection()
                .is_none_or(|connection| connection.client().is_closed())
        {
            return Err(entry
                .error
                .clone()
                .unwrap_or_else(|| "core 连接已变化".into()));
        }
        let target = self.request.target.as_ref().expect("Peek 有 pane 目标");
        target
            .validate(workspace)
            .map_err(|error| error.to_string())?;
        if let EndpointFocusTarget::Pane {
            terminal,
            created_ms,
            ..
        } = target
            && !entry.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.terminals.iter().any(|record| {
                    record.address == *terminal
                        && record.state == "live"
                        && created_ms.is_none_or(|created| created == record.created_ms)
                })
            })
        {
            if let Some(machine) = entry.machine_for_terminal(terminal)
                && machine.state != "connected"
            {
                let why = machine.why.as_deref().unwrap_or(&machine.state);
                return Err(format!("{} / {}：{why}", entry.label, machine.name));
            }
            return Err(format!("终端 {terminal} 已退出或身份已变化"));
        }
        Ok(())
    }

    pub async fn next(&mut self) -> Result<Update, String> {
        match &mut self.stream {
            Stream::Opening(opening) => opening.await.map(Update::Opened),
            Stream::Observing(stream) => stream
                .next()
                .await
                .map_err(|error| error.to_string())?
                .map(Update::Frame)
                .ok_or_else(|| "观察流已结束".into()),
        }
    }

    pub fn update(&mut self, update: Update, host_theme: &host::HostTheme) -> Result<(), String> {
        match update {
            Update::Opened(stream) => {
                let record = stream.terminal();
                self.size = (record.cols, record.rows);
                self.stream = Stream::Observing(stream);
            }
            Update::Frame(StreamEvent::Resize { cols, rows }) => {
                self.size = (cols, rows);
                self.repaint = true;
            }
            Update::Frame(StreamEvent::Repaint(bytes) | StreamEvent::Output(bytes)) => {
                let repaint = std::mem::take(&mut self.repaint);
                if self.vt.is_none() || repaint {
                    let (cols, rows) = self.size;
                    if cols == 0 || rows == 0 {
                        return Err("core 未提供终端尺寸".into());
                    }
                    self.vt = Some(PaneVt::new(cols, rows, 0));
                }
                let vt = self.vt.as_mut().expect("收到终端画面后已有 VT");
                vt.set_host_theme(host_theme)
                    .map_err(|error| error.to_string())?;
                vt.feed(&bytes);
                self.deadline = None;
            }
            Update::Frame(StreamEvent::Closed(reason)) => {
                return Err(PaneEnd::from_close(&reason).text());
            }
            Update::Frame(StreamEvent::Control { .. }) => {}
        }
        Ok(())
    }

    pub fn draw(
        &mut self,
        buf: &mut Buffer,
        area: Rect,
        theme: &Palette,
        host_theme: &host::HostTheme,
    ) -> overlay_render::OverlayHits {
        let popup = overlay_render::centered(
            area,
            area.w.saturating_mul(4) / 5,
            area.h.saturating_mul(4) / 5,
        );
        let rect = ratatui::layout::Rect::new(popup.x, popup.y, popup.w, popup.h);
        let style = Style::default().fg(theme.text).bg(theme.panel_bg);
        let Some(EndpointFocusTarget::Pane { terminal, .. }) = self.request.target.as_ref() else {
            unreachable!("Peek 有 pane 目标");
        };
        let block = Block::bordered()
            .title(format!(" Peek {terminal} · esc back "))
            .style(style)
            .border_style(style.fg(theme.accent));
        let inner = block.inner(rect);
        Clear.render(rect, buf);
        block.render(rect, buf);
        if !inner.is_empty() {
            if let Some(vt) = self.vt.as_mut() {
                let frame = vt.set_host_theme(host_theme).and_then(|()| vt.frame());
                match frame {
                    Ok(frame) => pane::draw(buf, inner, &frame, vt.initial_colors(), None),
                    Err(error) => {
                        buf.set_stringn(
                            inner.x,
                            inner.y,
                            error.to_string(),
                            usize::from(inner.width),
                            style,
                        );
                    }
                }
            } else {
                buf.set_stringn(
                    inner.x,
                    inner.y,
                    "等待观察画面",
                    usize::from(inner.width),
                    style,
                );
            }
            if let Stream::Observing(stream) = &self.stream
                && !stream.resize_notifications()
            {
                buf.set_stringn(
                    inner.x,
                    inner.bottom() - 1,
                    "core 未提供尺寸变化通知",
                    usize::from(inner.width),
                    style,
                );
            }
        }
        let mut hits = overlay_render::OverlayHits::empty();
        hits.popup = popup;
        hits
    }
}

async fn open_observer(
    connection: Connection,
    target: EndpointFocusTarget,
) -> Result<Attached, String> {
    let EndpointFocusTarget::Pane {
        terminal,
        created_ms,
        ..
    } = &target
    else {
        return Err("请选择一个 pane".into());
    };
    let client = connection.client();
    let docs = Documents::owned(client.clone());
    let doc = docs
        .read(state::DOC)
        .await
        .map_err(|error| error.to_string())?;
    let app = App::from_document(Terminals::owned(client.clone()), docs, &doc)
        .map_err(|error| error.to_string())?;
    target
        .validate(app.workspace())
        .map_err(|error| error.to_string())?;
    let record = Terminals::new(client)
        .get(terminal)
        .await
        .map_err(|error| error.to_string())?;
    if record.state != "live" || created_ms.is_some_and(|created| created != record.created_ms) {
        return Err(format!("终端 {terminal} 已退出或身份已变化"));
    }
    let stream = Attached::open(
        connection.endpoint(),
        AttachParams {
            terminal: terminal.clone(),
            observe: true,
            resize_notifications: true,
            quiet_human_release: false,
            history: 0,
            cols: record.cols,
            rows: record.rows,
            display: None,
            resumed: false,
            caller: None,
        },
    )
    .await
    .map_err(|error| error.to_string())?;
    if stream.terminal().address != *terminal || stream.terminal().created_ms != record.created_ms {
        return Err(format!("终端 {terminal} 的身份已变化"));
    }
    Ok(stream)
}
