//! 侧栏底行的布局、绘制与鼠标状态。

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect as Area;
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthStr;

use crate::endpoint::ClientEndpointId;
use crate::render::hits::{Hits, Surface};
use crate::render::theme::Palette;
use crate::workspace::model::Rect;

use super::{FEATURES, Facts, Feature};

/// 当帧的可见图标：rect 是按钮点击区域，1×1 字形画在区域最下一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Icon {
    pub(crate) rect: Rect,
    feature: Feature,
}

impl Icon {
    fn contains(self, column: u16, row: u16) -> bool {
        column >= self.rect.x
            && column - self.rect.x < self.rect.w
            && row >= self.rect.y
            && row - self.rect.y < self.rect.h
    }
}

/// 只在展开的侧栏底两行分配按钮，图标左侧及折叠按钮之前各留一列。
pub(crate) fn layout(mut body: Area, toggle: Option<Area>) -> (Area, Vec<Icon>) {
    let mut icons = Vec::new();
    if let Some(toggle) = toggle.filter(|_| body.height >= 4) {
        let mut x = body.x.saturating_add(1);
        for &feature in FEATURES {
            if toggle.x.saturating_sub(x) < 3 {
                break;
            }
            icons.push(Icon {
                feature,
                rect: Rect {
                    x,
                    y: toggle.y.saturating_sub(1),
                    w: 2,
                    h: 2,
                },
            });
            x += 3;
        }
    }
    if !icons.is_empty() {
        body.height -= 2;
    }
    (body, icons)
}

struct Press {
    icon: Icon,
    sidebar: Option<Rect>,
    endpoint: ClientEndpointId,
    space: String,
    cancelled: bool,
}

#[derive(Default)]
pub struct State {
    interactive: bool,
    hover: Option<Icon>,
    press: Option<Press>,
    pub(super) jobs: super::Jobs,
}

impl State {
    /// 图标失效后仍消费原手势的释放，避免它落到新位置的 pane。
    pub fn cancel(&mut self) {
        if let Some(press) = &mut self.press {
            press.cancelled = true;
        }
        self.hover = None;
    }

    pub fn sync(
        &mut self,
        interactive: bool,
        endpoint: &ClientEndpointId,
        space: &str,
        hits: &Hits,
    ) -> bool {
        self.interactive = interactive;
        let stale = self.press.as_ref().is_some_and(|press| {
            &press.endpoint != endpoint
                || press.space != space
                || press.sidebar != hits.sidebar
                || !hits.sidebar_icons.contains(&press.icon)
        });
        if !interactive
            || stale
            || self
                .hover
                .is_some_and(|icon| !hits.sidebar_icons.contains(&icon))
        {
            let changed = self.hover.is_some();
            self.cancel();
            return changed;
        }
        false
    }

    /// 返回 Some 表示本次事件属于图标，值指示悬停是否变化。
    pub fn mouse(&mut self, event: MouseEvent, hits: &Hits, facts: Facts<'_>) -> Option<bool> {
        if matches!(event.kind, MouseEventKind::Down(MouseButton::Left)) {
            // 失焦或关闭鼠标捕获期间，宿主可能未发送上一次释放。
            self.press = None;
        }
        if !self.interactive {
            if self.press.is_some() && event.kind == MouseEventKind::Up(MouseButton::Left) {
                self.press = None;
                return Some(false);
            }
            return None;
        }
        if self.press.is_none()
            && self.hover.is_none()
            && !hits
                .sidebar_icons
                .iter()
                .any(|icon| icon.contains(event.column, event.row))
        {
            return None;
        }
        let icon = match hits.surface_at(event.column, event.row) {
            Surface::SidebarIcon(icon) => Some(icon),
            _ => None,
        };
        let changed = self.hover != icon;
        self.hover = icon;

        if let Some(press) = &mut self.press {
            press.cancelled |= icon != Some(press.icon);
            match event.kind {
                MouseEventKind::Up(MouseButton::Left) => {
                    if !press.cancelled
                        && press.endpoint == facts.endpoint.id
                        && press.space == facts.app.space()
                    {
                        press.icon.feature.dispatch(&facts, &mut self.jobs);
                    }
                    self.press = None;
                }
                MouseEventKind::Moved => {}
                _ => press.cancelled = true,
            }
            return Some(changed);
        }
        let icon = icon?;
        if event.kind == MouseEventKind::Down(MouseButton::Left) {
            self.press = Some(Press {
                icon,
                sidebar: hits.sidebar,
                endpoint: facts.endpoint.id.clone(),
                space: facts.app.space().to_owned(),
                cancelled: false,
            });
        }
        Some(changed)
    }

    pub fn draw(&self, frame: &mut Frame, icons: &[Icon], theme: &Palette, facts: Facts<'_>) {
        for &icon in icons {
            let ((normal, active), available) = icon.feature.appearance(&facts);
            let hovered = available && self.hover == Some(icon);
            let glyph = if hovered { active } else { normal };
            let glyph = if glyph.width() == 1 { glyph } else { "F" };
            let mut style = Style::default().fg(if hovered {
                theme.accent
            } else {
                theme.overlay0
            });
            if !available {
                style = style.add_modifier(Modifier::DIM);
            }
            frame.buffer_mut().set_stringn(
                icon.rect.x,
                icon.rect.y + icon.rect.h.saturating_sub(1),
                glyph,
                1,
                style,
            );
        }
    }
}
