//! 表面命中矩形：绘制阶段按同一份几何填出，输入阶段只读。
//!
//! 绘制、光标投影和 Kitty 裁剪共享本帧的 pane 内容区与覆盖范围。

use crate::endpoint::{ActivateEndpoint, ClientEndpointId, MachineTarget};
use crate::render::border::{self, PaneBorders};
use crate::render::layout::TabGeometry;
use crate::render::overlay::OverlayHits;
use crate::render::sidebar::AgentGroupKey;
use crate::runtime::PaneFrame;
use crate::workspace::model::{Dir, Node, Rect, Space};
use crate::workspace::ops::DropTarget;
use crate::worktree::model::WorktreeGroup;

/// 分割线命中容差：单元格。
pub const SPLITTER_TOLERANCE: u16 = 1;

/// 一条分割线的命中身份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitterHit {
    /// 从根开始的 a/b 方向。
    pub path: Vec<bool>,
    /// 切分方向。
    pub dir: Dir,
    /// 该分割线所属的 split 区域。
    pub area: Rect,
    /// 分割线所在的列（`Dir::H`）或行（`Dir::V`）。
    pub line: u16,
}

/// 一个 tab 的命中矩形。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabHit {
    /// tab bar 里该 tab 的矩形。
    pub rect: Rect,
    /// tab 标识。
    pub tab: String,
}

/// pane 边框的绘制参数；`build` 用它扣掉边框占用的行列。
#[derive(Debug, Clone, Copy)]
pub struct Borders<'a> {
    /// `ui.pane_borders` 的档位。
    pub mode: PaneBorders,
    /// `ui.pane_gaps`。
    pub gaps: bool,
    /// `ui.pane_outer_borders`。
    pub outer: bool,
    /// 聚焦 pane。
    pub focus: Option<&'a str>,
}

impl Default for Borders<'_> {
    fn default() -> Self {
        Self {
            mode: PaneBorders::Off,
            gaps: false,
            outer: true,
            focus: None,
        }
    }
}

/// 当前帧一个 sidebar 区段的正文与滚动条。
#[derive(Debug, Clone, Copy)]
pub struct SidebarViewport {
    pub body: Rect,
    pub metrics: crate::render::scrollbar::Metrics,
    pub scrollbar: Option<Rect>,
}

/// machine 行、折叠控件与诊断标记在当前帧的矩形。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineHit {
    pub rect: Rect,
    pub collapse_toggle: Option<Rect>,
    pub status_badge: Option<Rect>,
    pub target: MachineTarget,
}

/// popup 在当前帧的外框及终端内容区。
#[derive(Debug, Clone)]
pub struct PopupHit {
    pub pane: String,
    pub outer: Rect,
    pub inner: Rect,
}

impl PopupHit {
    pub fn contains(&self, x: u16, y: u16) -> bool {
        contains(self.inner, x, y)
    }
}

/// 本次绘制产出的各交互表面矩形。
#[derive(Debug, Clone, Default)]
pub struct Hits {
    /// 本帧的完整视口。
    pub area: Option<Rect>,
    /// 本帧的侧栏、tab bar 和状态行。
    pub sidebar: Option<Rect>,
    pub tab_bar: Option<Rect>,
    pub status: Option<Rect>,
    /// 侧栏 space 区的行组。
    pub sidebar_spaces: Vec<(Rect, String)>,
    /// 当前 endpoint 中按侧栏显示顺序排列的 worktree 分组，含折叠的 space。
    /// 每组记录父项数量，随后是父项和子项的 id。
    pub sidebar_space_groups: Vec<(usize, Vec<String>)>,
    pub sidebar_endpoint_spaces: Vec<(Rect, ClientEndpointId, String)>,
    pub sidebar_machines: Vec<MachineHit>,
    pub sidebar_worktree_groups: Vec<(Rect, Option<ClientEndpointId>, WorktreeGroup)>,
    /// 侧栏 agent 区的分组头与行组。
    pub sidebar_agent_groups: Vec<(Rect, AgentGroupKey)>,
    pub sidebar_agents: Vec<(Rect, String)>,
    pub sidebar_endpoint_agents: Vec<(Rect, ActivateEndpoint)>,
    pub agent_sort_toggle: Option<Rect>,
    /// 侧栏与内容区之间的分界列。
    pub sidebar_divider: Option<Rect>,
    /// space 区与 agent 区之间的分隔线。
    pub sidebar_splitter: Option<Rect>,
    /// sidebar 展开或收起按钮。
    pub sidebar_toggle: Option<Rect>,
    /// 当帧底行可见的扩展图标。
    pub sidebar_icons: Vec<crate::extensions::Icon>,
    /// 两区各自的正文和滚动条。
    pub sidebar_spaces_viewport: Option<SidebarViewport>,
    pub sidebar_agents_viewport: Option<SidebarViewport>,
    /// 侧栏 footer 的 `new` 按钮。
    pub sidebar_new: Option<Rect>,
    /// 侧栏 footer 的 `menu` 按钮。
    pub sidebar_menu: Option<Rect>,
    /// tab bar 里的每个 tab。
    pub tabs: Vec<TabHit>,
    /// 左侧 tab 条与完整顺序首尾的可见性。
    pub tab_strip: Option<Rect>,
    pub first_tab_visible: bool,
    pub last_tab_visible: bool,
    /// tab bar 末尾的新建 tab 按钮。
    pub new_tab: Option<Rect>,
    /// tab bar 左侧的滚动按钮 ` < `。
    pub tab_scroll_left: Option<Rect>,
    /// tab bar 右侧的滚动按钮 ` > `。
    pub tab_scroll_right: Option<Rect>,
    /// 滚动条那一列；`Rect` 是整列轨道。
    pub scrollbars: Vec<(Rect, String)>,
    /// 分割线；`Rect` 已含容差。
    pub splitters: Vec<(Rect, SplitterHit)>,
    /// pane 的内容区。
    pub panes: Vec<(Rect, String)>,
    /// 本帧聚焦 pane 的程序光标，使用宿主坐标。
    pub pane_cursor: Option<(u16, u16)>,
    /// pane 的完整矩形（含边框与 gutter）。
    pub pane_outers: Vec<(Rect, String)>,
    /// 单列布局的 header 与全屏 switcher。
    pub mobile_header: Option<Rect>,
    pub mobile_switcher: Option<Rect>,
    /// switcher 的条目视口。
    pub mobile_viewport: Option<Rect>,
    /// 单列布局 header 的 `switch` 按钮。
    pub mobile_switch: Option<Rect>,
    /// switcher 的关闭按钮。
    pub mobile_close: Option<Rect>,
    /// switcher 每个可见条目的矩形与目标。
    pub mobile_targets: Vec<(Rect, crate::input::navigate::NavEntry)>,
    /// switcher 条目区的滚动上限（行）。
    pub mobile_max_scroll: usize,
    /// 浮层；在场时它消费全部鼠标事件。
    pub overlay: Option<OverlayHits>,
    pub popup: Option<PopupHit>,
    /// 叠画在 pane 内容区上的表面。
    pub mode_bar: Option<Rect>,
    pub status_banner: Option<Rect>,
    pub endpoint_notice: Option<Rect>,
    pub notification_toast: Option<Rect>,
    pub notification_id: Option<u64>,
    pub copy_feedback: Option<Rect>,
    /// 链接下划线覆盖的格子。
    pub link_hover: Vec<Rect>,
}

/// 一次表面命中的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Surface {
    /// 命中某个 pane 的滚动条那一列。
    Scrollbar { pane: String, track: Rect },
    /// 命中一条分割线。
    Splitter(SplitterHit),
    /// 命中 pane 的内容区。
    Pane { pane: String, outer: Rect },
    /// 命中 pane 的边框。
    Border { pane: String, outer: Rect },
    /// 命中侧栏 space 区的一行。
    SidebarSpace(String),
    SidebarEndpointSpace {
        endpoint: ClientEndpointId,
        space: String,
    },
    SidebarWorktreeGroup {
        endpoint: Option<ClientEndpointId>,
        group: WorktreeGroup,
    },
    SidebarMachine {
        target: MachineTarget,
        toggle: bool,
        diagnostics: bool,
    },
    /// 命中侧栏 agent 区的分组头整行。
    SidebarAgentGroup(AgentGroupKey),
    /// 命中侧栏 agent 区的一行；值是那一行对应的 pane。
    SidebarAgent(String),
    SidebarEndpointAgent(ActivateEndpoint),
    AgentSortToggle,
    /// 命中侧栏与内容区之间的分界列。
    SidebarDivider,
    /// 命中 sidebar 两区之间的分隔线。
    SidebarSplitter,
    /// 命中 sidebar 展开或收起按钮。
    SidebarToggle,
    SidebarIcon(crate::extensions::Icon),
    /// 命中 sidebar 某区的滚动条。
    SidebarScrollbar(crate::render::sidebar::SidebarRegion),
    /// 命中侧栏 footer 的 `new` 按钮。
    SidebarNew,
    /// 命中侧栏 footer 的 `menu` 按钮。
    SidebarMenu,
    /// 命中 tab bar 里的一个 tab。
    Tab(String),
    /// 命中 tab bar 末尾的新建 tab 按钮。
    NewTab,
    /// 命中 tab bar 左侧的滚动按钮。
    TabScrollLeft,
    /// 命中 tab bar 右侧的滚动按钮。
    TabScrollRight,
    /// 命中单列布局 header 的 `switch` 按钮。
    MobileSwitch,
    /// 命中 switcher 的关闭按钮。
    MobileClose,
    /// 命中 switcher 的一个条目。
    MobileTarget(crate::input::navigate::NavEntry),
    /// 命中可见的通知卡片。
    Notification,
    /// 落在浮层矩形内。
    Overlay,
    /// 不在任何表面上。
    Empty,
}

impl Hits {
    /// 按当前帧求 tab 在完整顺序中的落位及图形标线。
    pub fn tab_drop_at(&self, x: u16, y: u16) -> Option<(DropTarget, Rect)> {
        let bar = self.tab_bar?;
        let strip = self.tab_strip?;
        if !contains(bar, x, y) || strip.w == 0 {
            return None;
        }
        let first = self.tabs.first()?;
        let last = self.tabs.last()?;
        let right = strip.x + strip.w - 1;
        let after = |rect: Rect| (rect.x + rect.w).min(right);
        let last_edge = if self.last_tab_visible {
            after(last.rect)
        } else {
            self.tab_scroll_right
                .map_or(right, |rect| rect.x.saturating_sub(1))
        };
        let (target, column) = if self.tab_scroll_left.is_some_and(|rect| contains(rect, x, y)) {
            (DropTarget::Start, first.rect.x)
        } else if self.tab_scroll_right.is_some_and(|rect| contains(rect, x, y)) {
            (DropTarget::End, last_edge)
        } else if let Some(hit) = self.tabs.iter().find(|hit| x < hit.rect.x + hit.rect.w) {
            if x < hit.rect.x + hit.rect.w / 2 {
                let column = if hit == first && self.first_tab_visible {
                    hit.rect.x
                } else {
                    hit.rect.x.saturating_sub(1).max(strip.x)
                };
                (DropTarget::Before(hit.tab.clone()), column)
            } else {
                let column = if hit == last {
                    last_edge
                } else {
                    after(hit.rect)
                };
                (DropTarget::After(hit.tab.clone()), column)
            }
        } else {
            (DropTarget::After(last.tab.clone()), last_edge)
        };
        Some((
            target,
            Rect {
                x: column,
                y,
                w: 1,
                h: 1,
            },
        ))
    }

    /// 拖到行上时朝移动方向越过目标，拖到行间时保留该间隔。
    /// 同组按单个 space 排序，跨组则移动整个分组，避免子项留在原位把分组拉回。
    pub fn sidebar_space_drag_at(
        &self,
        source: &str,
        x: u16,
        y: u16,
        spaces: &[Space],
    ) -> Option<(Vec<String>, DropTarget, Rect)> {
        let (gap, mut marker) = self.sidebar_space_drop_at(x, y, spaces)?;
        let visible = &self.sidebar_spaces;
        let from = visible.iter().position(|(_, id)| id == source)?;
        let (anchor, after) = if let Some(to) = visible.iter().position(|(rect, _)| contains(*rect, x, y)) {
            if from == to {
                return None;
            }
            (&visible[to].1, to > from)
        } else if y >= visible.last()?.0.y + visible.last()?.0.h {
            (&visible.last()?.1, true)
        } else if let DropTarget::Before(id) = &gap {
            (id, false)
        } else {
            return None;
        };
        let group = |id: &str| self.sidebar_space_groups.iter()
            .find(|(_, ids)| ids.iter().any(|s| s == id));
        let source_group = group(source);
        let same_group = source_group.is_some_and(|(_, ids)| ids.contains(anchor));
        let target_group = group(anchor).filter(|_| !same_group).map(|(_, ids)| ids);
        let mut moving = vec![source.to_owned()];
        if let Some((parents, ids)) = source_group {
            if same_group {
                // 父项和子项的层级来自 Git 归属，只能在各自层级内换位。
                let is_parent = |id: &str| ids[..*parents].iter().any(|s| s == id);
                if is_parent(source) != is_parent(anchor) {
                    return None;
                }
            } else {
                moving.clone_from(ids);
            }
        }
        if source == anchor {
            return None;
        }
        // 分组在最早的成员处展开，保存顺序可能与显示顺序不同。
        let mut rows = visible.iter().filter(|(_, id)| target_group.map_or(id == anchor, |ids| ids.contains(id)));
        let edge = if after { rows.next_back()? } else { rows.next()? }.0;
        let body = self.sidebar_spaces_viewport?.body;
        marker.y = if after {
            (edge.y + edge.h).min(body.y + body.h - 1)
        } else {
            edge.y.saturating_sub(1)
        };
        let id = if let Some(ids) = target_group {
            // 旧顺序中可能夹着其他组。只跨过连续的目标成员，避免越过下一个分组。
            let mut items = spaces.iter().filter(|s| !moving.contains(&s.id));
            let first = items.find(|s| ids.contains(&s.id))?;
            let edge = if after {
                items.take_while(|s| ids.contains(&s.id)).last().unwrap_or(first)
            } else {
                first
            };
            &edge.id
        } else {
            anchor
        };
        let target = if after { DropTarget::After(id.clone()) } else { DropTarget::Before(id.clone()) };
        Some((moving, target, marker))
    }

    /// 按可见行组的间隔求 space 在完整顺序中的落位及标线。
    pub fn sidebar_space_drop_at(
        &self,
        x: u16,
        y: u16,
        spaces: &[Space],
    ) -> Option<(DropTarget, Rect)> {
        let body = self.sidebar_spaces_viewport?.body;
        let bottom = body.y + body.h;
        if x < body.x || x >= body.x + body.w || y < body.y.saturating_sub(1) || y >= bottom {
            return None;
        }
        if self.sidebar_machines.iter().any(|hit| contains(hit.rect, x, y))
            || self.sidebar_endpoint_spaces.iter().any(|(rect, _, _)| contains(*rect, x, y))
        {
            return None;
        }
        let (last, last_id) = self.sidebar_spaces.last()?;
        let before = self
            .sidebar_spaces
            .iter()
            .map(|(rect, id)| (rect.y.saturating_sub(1), id))
            .min_by_key(|(row, _)| y.abs_diff(*row))?;
        let after_last = last.y + last.h;
        let (target, row) = if after_last < bottom && y.abs_diff(after_last) < y.abs_diff(before.0) {
            let last_index = spaces.iter().position(|space| &space.id == last_id)?;
            let target = spaces.get(last_index + 1).map_or(DropTarget::End, |next| {
                DropTarget::Before(next.id.clone())
            });
            (target, after_last)
        } else {
            (DropTarget::Before(before.1.clone()), before.0)
        };
        Some((
            target,
            Rect {
                x: body.x,
                y: row,
                w: last.w,
                h: 1,
            },
        ))
    }

    /// 指定 sidebar 区段本帧的可见正文。
    pub fn sidebar_viewport(
        &self,
        region: crate::render::sidebar::SidebarRegion,
    ) -> Option<SidebarViewport> {
        use crate::render::sidebar::SidebarRegion;
        match region {
            SidebarRegion::Spaces => self.sidebar_spaces_viewport,
            SidebarRegion::Agents => self.sidebar_agents_viewport,
        }
    }

    /// 标出指针下方的 sidebar 正文区段，含行组间隔和滚动条。
    pub fn sidebar_region_at(
        &self,
        x: u16,
        y: u16,
    ) -> Option<crate::render::sidebar::SidebarRegion> {
        use crate::render::sidebar::SidebarRegion;
        [SidebarRegion::Spaces, SidebarRegion::Agents]
            .into_iter()
            .find(|region| {
                self.sidebar_viewport(*region)
                    .is_some_and(|viewport| contains(viewport.body, x, y))
            })
    }

    /// 按 pane 标识读取本帧的内容区。
    pub fn pane_content(&self, pane: &str) -> Option<Rect> {
        if let Some(popup) = self.popup.as_ref().filter(|popup| popup.pane == pane) {
            return Some(popup.inner);
        }
        self.panes
            .iter()
            .find(|(rect, id)| id == pane && rect.w > 0 && rect.h > 0)
            .map(|(rect, _)| *rect)
    }

    /// 按表面优先级取命中的 pane 内容区。
    pub fn pane_content_at(&self, x: u16, y: u16) -> Option<(&str, Rect)> {
        let Surface::Pane { pane, .. } = self.surface_at(x, y) else {
            return None;
        };
        self.panes.iter().find_map(|(rect, id)| {
            (id == &pane && contains(*rect, x, y)).then_some((id.as_str(), *rect))
        })
    }

    /// 读取该 pane 在本帧的 gutter 轨道。
    pub fn scrollbar(&self, pane: &str) -> Option<Rect> {
        self.scrollbars
            .iter()
            .find(|(_, id)| id == pane)
            .map(|(rect, _)| *rect)
    }

    /// 按 split 树、内容区与 gutter 结论填出四个表面。
    ///
    /// 前置条件：`area` 与绘制使用的内容区一致，`gutter` 与视图的
    /// `ui.pane_scrollbars` 一致。
    pub fn build(tree: &Node, area: Rect, gutter: bool, overlay: Option<OverlayHits>) -> Self {
        Self::build_with(tree, area, gutter, overlay, Borders::default())
    }

    /// 与 [`Hits::build`] 相同，另外按边框参数扣掉边框占用的行列。
    pub fn build_with(
        tree: &Node,
        area: Rect,
        gutter: bool,
        overlay: Option<OverlayHits>,
        borders: Borders<'_>,
    ) -> Self {
        let geometry = crate::render::layout::tree_geometry(
            tree,
            area,
            borders.mode,
            borders.gaps,
            borders.outer,
            borders.focus,
        );
        Self::from_geometry(&geometry, gutter, overlay)
    }

    /// 从同一帧的可见几何填出表面。
    ///
    /// 前置条件：`geometry` 是本帧绘制所用的那份几何，`gutter` 与视图的
    /// `ui.pane_scrollbars` 一致。
    pub fn from_geometry(geometry: &TabGeometry, gutter: bool, overlay: Option<OverlayHits>) -> Self {
        let mut hits = Hits {
            overlay,
            ..Hits::default()
        };
        hits.set_tab_geometry(geometry, gutter);
        hits
    }

    /// 按当前 tab 的布局记录完整 pane、内容区、轨道与分割线。
    pub fn set_tab_geometry(&mut self, geometry: &TabGeometry, gutter: bool) {
        self.clear_panes();
        for (pane, rect) in &geometry.panes {
            let outline = geometry.outline(pane);
            let outer = outline.map_or(*rect, |outline| outline.rect);
            let frame_rect = match outline {
                Some(outline) => border::content_rect(outline.rect, outline.edges),
                None => *rect,
            };
            let frame = PaneFrame::new(frame_rect, gutter);
            if let Some(track) = frame.gutter {
                self.scrollbars.push((track, pane.clone()));
            }
            self.panes.push((frame.content, pane.clone()));
            self.pane_outers.push((outer, pane.clone()));
        }
        for border in &geometry.splitters {
            let start = border.pos.saturating_sub(SPLITTER_TOLERANCE);
            let end = border.pos.saturating_add(SPLITTER_TOLERANCE + 1);
            let area = border.area;
            let rect = match border.dir {
                Dir::H => {
                    let x = start.max(area.x);
                    let right = end.min(area.x.saturating_add(area.w));
                    Rect {
                        x,
                        w: right.saturating_sub(x),
                        ..area
                    }
                }
                Dir::V => {
                    let y = start.max(area.y);
                    let bottom = end.min(area.y.saturating_add(area.h));
                    Rect {
                        y,
                        h: bottom.saturating_sub(y),
                        ..area
                    }
                }
            };
            self.splitters.push((
                rect,
                SplitterHit {
                    path: border.path.clone(),
                    dir: border.dir,
                    area,
                    line: border.pos,
                },
            ));
        }
    }

    /// switcher 铺满屏幕时，pane 让出命中与 Kitty 绘制范围。
    pub fn clear_panes(&mut self) {
        self.panes.clear();
        self.pane_cursor = None;
        self.pane_outers.clear();
        self.scrollbars.clear();
        self.splitters.clear();
        self.link_hover.clear();
    }

    fn covering_rects(&self) -> impl Iterator<Item = Rect> {
        [
            self.sidebar,
            self.tab_bar,
            self.status,
            self.mobile_header,
            self.mobile_switcher,
            self.mode_bar,
            self.status_banner,
            self.endpoint_notice,
            self.notification_toast,
            self.copy_feedback,
            self.popup.as_ref().map(|popup| popup.outer),
            self.overlay.as_ref().map(|overlay| overlay.popup),
        ]
        .into_iter()
        .flatten()
        .filter(|rect| rect.w > 0 && rect.h > 0)
    }

    /// Kitty 图像上方实际绘出的矩形。
    pub fn occluders(&self) -> impl Iterator<Item = Rect> {
        self.covering_rects().chain(self.link_hover.iter().copied())
    }

    /// popup 上方的表面。通知、复制反馈和 pane 在 popup 下方。
    pub fn popup_occluders(&self) -> impl Iterator<Item = Rect> {
        [self.mode_bar, self.overlay.as_ref().map(|overlay| overlay.popup)]
            .into_iter()
            .flatten()
            .filter(|rect| rect.w > 0 && rect.h > 0)
    }

    /// pane 仍有至少一个未遮挡的内容单元格。
    pub fn pane_visible(&self, pane: &str) -> bool {
        use crate::graphics::geometry::{cell_rect, subtract};

        let Some(rect) = self.pane_content(pane).filter(|rect| rect.w > 0 && rect.h > 0) else {
            return false;
        };
        let visible = self.covering_rects().fold(vec![cell_rect(rect)], |parts, cover| {
            parts.into_iter().flat_map(|part| subtract(part, cell_rect(cover))).collect()
        });
        !visible.is_empty()
    }

    /// 终端光标只在未被覆盖的 pane 内容区内显示。
    pub fn cursor_visible(&self, x: u16, y: u16) -> bool {
        self.overlay.is_none()
            && self.panes.iter().any(|(rect, _)| contains(*rect, x, y))
            && !self.covering_rects().any(|rect| contains(rect, x, y))
    }

    pub fn popup_cursor_visible(&self, x: u16, y: u16) -> bool {
        self.overlay.is_none()
            && self.popup.as_ref().is_some_and(|popup| popup.contains(x, y))
            && !self.popup_occluders().any(|rect| contains(rect, x, y))
    }

    /// 该点命中的表面。
    pub fn surface_at(&self, x: u16, y: u16) -> Surface {
        if let Some(overlay) = self.overlay.as_ref()
            && overlay.popup.w > 0
            && overlay.popup.h > 0
            && contains(overlay.popup, x, y)
        {
            return Surface::Overlay;
        }
        if self.popup.as_ref().is_some_and(|popup| contains(popup.outer, x, y)) {
            return Surface::Overlay;
        }
        if self.notification_toast.is_some_and(|rect| contains(rect, x, y)) {
            return Surface::Notification;
        }
        if [self.mode_bar, self.status_banner, self.endpoint_notice]
            .into_iter()
            .flatten()
            .any(|rect| contains(rect, x, y))
        {
            return Surface::Empty;
        }
        if let Some(close) = self.mobile_close
            && contains(close, x, y)
        {
            return Surface::MobileClose;
        }
        for (rect, target) in &self.mobile_targets {
            if contains(*rect, x, y) {
                return Surface::MobileTarget(target.clone());
            }
        }
        if self.mobile_switcher.is_some() {
            return Surface::Empty;
        }
        if let Some(button) = self.mobile_switch
            && contains(button, x, y)
        {
            return Surface::MobileSwitch;
        }
        if self.sidebar_toggle.is_some_and(|rect| contains(rect, x, y)) {
            return Surface::SidebarToggle;
        }
        if let Some(icon) = self.sidebar_icons.iter().find(|icon| contains(icon.rect, x, y)) {
            return Surface::SidebarIcon(*icon);
        }
        if self
            .sidebar_splitter
            .is_some_and(|rect| contains(rect, x, y))
        {
            return Surface::SidebarSplitter;
        }
        if let Some(region) = self.sidebar_region_at(x, y)
            && let Some(track) = self
                .sidebar_viewport(region)
                .and_then(|viewport| viewport.scrollbar)
            && contains(track, x, y)
        {
            return Surface::SidebarScrollbar(region);
        }
        for (rect, endpoint, group) in &self.sidebar_worktree_groups {
            if contains(*rect, x, y) {
                return Surface::SidebarWorktreeGroup {
                    endpoint: endpoint.clone(),
                    group: group.clone(),
                };
            }
        }
        for (rect, space) in &self.sidebar_spaces {
            if contains(*rect, x, y) {
                return Surface::SidebarSpace(space.clone());
            }
        }
        for (rect, endpoint, space) in &self.sidebar_endpoint_spaces {
            if contains(*rect, x, y) {
                return Surface::SidebarEndpointSpace {
                    endpoint: endpoint.clone(),
                    space: space.clone(),
                };
            }
        }
        for machine in &self.sidebar_machines {
            if contains(machine.rect, x, y) {
                return Surface::SidebarMachine {
                    target: machine.target.clone(),
                    toggle: machine
                        .collapse_toggle
                        .is_some_and(|rect| contains(rect, x, y)),
                    diagnostics: machine
                        .status_badge
                        .is_some_and(|rect| contains(rect, x, y)),
                };
            }
        }
        for (rect, group) in &self.sidebar_agent_groups {
            if contains(*rect, x, y) {
                return Surface::SidebarAgentGroup(group.clone());
            }
        }
        for (rect, pane) in &self.sidebar_agents {
            if contains(*rect, x, y) {
                return Surface::SidebarAgent(pane.clone());
            }
        }
        for (rect, target) in &self.sidebar_endpoint_agents {
            if contains(*rect, x, y) {
                return Surface::SidebarEndpointAgent(target.clone());
            }
        }
        if self.agent_sort_toggle.is_some_and(|rect| contains(rect, x, y)) {
            return Surface::AgentSortToggle;
        }
        if let Some(new) = self.sidebar_new
            && contains(new, x, y)
        {
            return Surface::SidebarNew;
        }
        if let Some(menu) = self.sidebar_menu
            && contains(menu, x, y)
        {
            return Surface::SidebarMenu;
        }
        if let Some(divider) = self.sidebar_divider
            && contains(divider, x, y)
        {
            return Surface::SidebarDivider;
        }
        for hit in &self.tabs {
            if contains(hit.rect, x, y) {
                return Surface::Tab(hit.tab.clone());
            }
        }
        if let Some(new_tab) = self.new_tab
            && contains(new_tab, x, y)
        {
            return Surface::NewTab;
        }
        if let Some(left) = self.tab_scroll_left
            && contains(left, x, y)
        {
            return Surface::TabScrollLeft;
        }
        if let Some(right) = self.tab_scroll_right
            && contains(right, x, y)
        {
            return Surface::TabScrollRight;
        }
        for (track, pane) in &self.scrollbars {
            if contains(*track, x, y) {
                return Surface::Scrollbar {
                    pane: pane.clone(),
                    track: *track,
                };
            }
        }
        for (rect, hit) in &self.splitters {
            if contains(*rect, x, y) {
                return Surface::Splitter(hit.clone());
            }
        }
        for (rect, pane) in &self.panes {
            if contains(*rect, x, y) {
                let outer = self
                    .pane_outers
                    .iter()
                    .find(|(_, id)| id == pane)
                    .map_or(*rect, |(rect, _)| *rect);
                return Surface::Pane {
                    pane: pane.clone(),
                    outer,
                };
            }
        }
        for (rect, pane) in &self.pane_outers {
            if contains(*rect, x, y) {
                return Surface::Border {
                    pane: pane.clone(),
                    outer: *rect,
                };
            }
        }
        Surface::Empty
    }

    /// 该点落在哪个 pane 的完整矩形里（含 gutter 与边框）。
    pub fn pane_outer_at(&self, x: u16, y: u16) -> Option<&str> {
        self.pane_outers
            .iter()
            .find(|(rect, _)| contains(*rect, x, y))
            .map(|(_, pane)| pane.as_str())
    }
}

/// 点是否落在矩形内；宽或高为 0 的矩形不含任何点。
fn contains(rect: Rect, x: u16, y: u16) -> bool {
    x >= rect.x && y >= rect.y && x - rect.x < rect.w && y - rect.y < rect.h
}
