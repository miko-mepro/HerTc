//! 鼠标命中测试、分割线拖拽与选区手势。

use crossterm::event::KeyModifiers;
use hc_vt::ScreenTextCell;
use crate::render::sidebar::SidebarRegion;
use crate::selection::word::word_at;
use crate::selection::{Point, Selection};
use crate::workspace::model::{Dir, Node, Rect};

/// 鼠标上报的开关序列：`ui.mouse_capture` 决定启动、热重载与交出终端后写哪一串。
///
/// 字节取自 crossterm 的开启/撤回命令，与实际写往外层的序列是同一份。
pub fn capture_sequence(enabled: bool) -> Vec<u8> {
    use crossterm::Command as _;
    let mut out = String::new();
    let written = if enabled {
        crossterm::event::EnableMouseCapture.write_ansi(&mut out)
    } else {
        crossterm::event::DisableMouseCapture.write_ansi(&mut out)
    };
    written.expect("写入 String 不会失败");
    out.into_bytes()
}

/// 分割线命中容差：单元格。
pub const SPLITTER_TOLERANCE: u16 = crate::render::hits::SPLITTER_TOLERANCE;

/// 一次鼠标命中的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    /// 命中一个 pane。
    Pane(String),
    /// 命中一个 pane 的滚动条那一列：`track` 是整列。
    Scrollbar { pane: String, track: Rect },
    /// 命中一条分割线：`path` 是从根开始的 a/b 方向。
    Splitter {
        path: Vec<bool>,
        dir: Dir,
        line: u16,
    },
    /// 命中侧栏 space 区的一行。
    SidebarSpace(String),
    /// 命中侧栏 agent 区的一行；值是那一行对应的 pane。
    SidebarAgent(String),
    /// 命中侧栏与内容区之间的分界列。
    SidebarDivider,
    /// 命中 sidebar 两区之间的分隔线。
    SidebarSplitter,
    /// 命中 sidebar 展开或收起按钮。
    SidebarToggle,
    SidebarIcon(crate::extensions::Icon),
    /// 命中 sidebar 某区的滚动条。
    SidebarScrollbar(SidebarRegion),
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
    /// 不在任何可交互表面上。
    Empty,
}

/// 先测滚动条列，再测分割线，最后测 pane。
///
/// 几何由 [`crate::render::hits::Hits`] 按绘制时的同一份结果给出；这里是
/// 它在鼠标动作层面的适配。
pub fn hit(tree: &Node, area: Rect, x: u16, y: u16, gutter: bool) -> Hit {
    let surface = crate::render::hits::Hits::build(tree, area, gutter, None).surface_at(x, y);
    match surface {
        crate::render::hits::Surface::Scrollbar { pane, track } => Hit::Scrollbar { pane, track },
        crate::render::hits::Surface::Splitter(hit) => Hit::Splitter {
            path: hit.path,
            dir: hit.dir,
            line: hit.line,
        },
        crate::render::hits::Surface::Pane { pane, .. }
        | crate::render::hits::Surface::Border { pane, .. } => Hit::Pane(pane),
        crate::render::hits::Surface::SidebarSpace(space) => Hit::SidebarSpace(space),
        crate::render::hits::Surface::SidebarAgent(pane) => Hit::SidebarAgent(pane),
        crate::render::hits::Surface::SidebarDivider => Hit::SidebarDivider,
        crate::render::hits::Surface::SidebarSplitter => Hit::SidebarSplitter,
        crate::render::hits::Surface::SidebarToggle => Hit::SidebarToggle,
        crate::render::hits::Surface::SidebarIcon(icon) => Hit::SidebarIcon(icon),
        crate::render::hits::Surface::SidebarScrollbar(region) => Hit::SidebarScrollbar(region),
        crate::render::hits::Surface::SidebarNew => Hit::SidebarNew,
        crate::render::hits::Surface::SidebarMenu => Hit::SidebarMenu,
        crate::render::hits::Surface::Tab(tab) => Hit::Tab(tab),
        crate::render::hits::Surface::NewTab => Hit::NewTab,
        crate::render::hits::Surface::TabScrollLeft => Hit::TabScrollLeft,
        crate::render::hits::Surface::TabScrollRight => Hit::TabScrollRight,
        crate::render::hits::Surface::MobileSwitch => Hit::MobileSwitch,
        crate::render::hits::Surface::MobileClose => Hit::MobileClose,
        crate::render::hits::Surface::MobileTarget(target) => Hit::MobileTarget(target),
        crate::render::hits::Surface::SidebarMachine { .. }
        | crate::render::hits::Surface::SidebarEndpointSpace { .. }
        | crate::render::hits::Surface::SidebarAgentGroup(_)
        | crate::render::hits::Surface::SidebarEndpointAgent(_)
        | crate::render::hits::Surface::AgentSortToggle
        | crate::render::hits::Surface::SidebarWorktreeGroup { .. }
        | crate::render::hits::Surface::Notification
        | crate::render::hits::Surface::Overlay
        | crate::render::hits::Surface::Empty => Hit::Empty,
    }
}

/// 拖拽后的新比例：按指针在父区域中的位置换算，并限制在 0.1..0.9。
pub fn drag_ratio(area: Rect, dir: Dir, pointer: u16) -> f32 {
    let ratio = match dir {
        Dir::H => (pointer.saturating_sub(area.x)) as f32 / area.w.max(1) as f32,
        Dir::V => (pointer.saturating_sub(area.y)) as f32 / area.h.max(1) as f32,
    };
    ratio.clamp(0.1, 0.9)
}

/// 选区手势的三个阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionPhase {
    /// 已按下、还没移动：此时还不算选区。
    Anchored,
    /// 正在拖拽。
    Dragging,
    /// 已松手，选区保留。
    Done,
}

/// 一次鼠标选区手势。
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionGesture {
    /// 选区所属 pane。
    pub pane: String,
    /// 选区本身，端点随移动更新。
    pub selection: Selection,
    /// 当前阶段。
    pub phase: SelectionPhase,
    /// 是否按词扩展（双击之后）。
    pub wordwise: bool,
}

impl SelectionGesture {
    /// 左键按下：锚定该格，阶段为 `Anchored`。
    pub fn press(pane: impl Into<String>, point: Point) -> Self {
        let pane = pane.into();
        Self {
            selection: Selection::character(pane.clone(), point),
            pane,
            phase: SelectionPhase::Anchored,
            wordwise: false,
        }
    }

    /// 双击选词：`cells` 是命中那一行的单元格；落在空白上没有词，返回 `None`。
    pub fn word(
        pane: impl Into<String>,
        row: usize,
        cells: &[ScreenTextCell],
        col: u16,
    ) -> Option<Self> {
        let (start, end) = word_at(cells, col)?;
        let pane = pane.into();
        let mut selection = Selection::character(pane.clone(), Point::new(row, start));
        selection.extend(Point::new(row, end));
        Some(Self {
            pane,
            selection,
            phase: SelectionPhase::Dragging,
            wordwise: true,
        })
    }

    /// 拖动到新位置：阶段变 `Dragging`，端点随指针更新。
    ///
    /// 按词扩展时调用方先用 `word_at` 把指针位置换算到词边界，再传进来。
    pub fn drag(&mut self, point: Point) {
        self.selection.extend(point);
        self.phase = SelectionPhase::Dragging;
    }

    /// 松手：返回是否形成选区。仍在 `Anchored` 说明没移动，返回 `false`
    /// 并且不保留选区。
    pub fn release(&mut self) -> bool {
        if self.phase == SelectionPhase::Dragging {
            self.phase = SelectionPhase::Done;
            true
        } else {
            false
        }
    }

    /// 是否正在拖拽（用于判断要不要继续自动滚动）。
    pub fn is_dragging(&self) -> bool {
        self.phase == SelectionPhase::Dragging
    }

    /// 选区文本产出后被调用方取走前的不变量：`false` 表示只是点击。
    pub fn has_selection(&self) -> bool {
        self.phase != SelectionPhase::Anchored
    }
}

/// 指针越出 pane 内容上下边缘 `distance` 行时立即滚动的行数：
/// `distance * 3`，夹在 3..=15。
pub fn edge_scroll_lines(distance: u16) -> usize {
    usize::from(distance).saturating_mul(3).clamp(3, 15)
}

/// 指针在行号 `row` 时是否需要自动滚动，以及方向与立即滚动的行数。
/// `distance_rows` 是指针相对 pane 内容上下边缘的行位移：负数在视口上方，
/// 正数在视口下方，`0` 表示贴着边缘行——由调用方用固定步长重复滚动。
pub fn autoscroll(distance_rows: isize) -> Option<(isize, usize)> {
    match distance_rows.signum() {
        -1 => {
            let distance = u16::try_from(distance_rows.unsigned_abs()).unwrap_or(u16::MAX);
            Some((-1, edge_scroll_lines(distance)))
        }
        1 => {
            let distance = u16::try_from(distance_rows).unwrap_or(u16::MAX);
            Some((1, edge_scroll_lines(distance)))
        }
        _ => None,
    }
}

/// 拖拽侧栏与内容区之间的分界后，侧栏的新宽度。
///
/// `area` 是侧栏与内容区共处的区域，`area.x` 是侧栏左缘；分界落在指针列
/// 上，宽度按指针列相对左缘的偏移加一列换算，并夹取在 `min..=max`。
/// 前置条件：`min <= max`。
pub fn sidebar_drag_width(area: Rect, pointer: u16, min: u16, max: u16) -> u16 {
    pointer
        .saturating_sub(area.x)
        .saturating_add(1)
        .clamp(min, max)
}

/// 右键落点所属的表面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightClickSurface<'a> {
    /// pane 的内容区。
    PaneContent(&'a str),
    /// pane 的边框。
    PaneBorder(&'a str),
    /// tab bar 里的一个 tab。
    Tab(&'a str),
    /// 侧栏 space 区的一行。
    SidebarSpace(&'a str),
    /// 侧栏 agent 区的一行，值是该行对应的 pane。
    SidebarAgent(&'a str),
    /// 没有右键目标的表面：滚动条、分割线、浮层与空白。
    Other,
}

/// 右键菜单的目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextTarget<'a> {
    /// 一个 space。
    Space(&'a str),
    /// 一个 tab。
    Tab(&'a str),
    /// 一个 pane。
    Pane(&'a str),
}

/// 右键的结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightClickAction<'a> {
    /// 打开菜单，值是被右键的目标。
    OpenMenu(ContextTarget<'a>),
    /// 转发给 pane 里的程序。
    Forward,
    /// 不动作。
    Ignore,
}

/// 透传时返回要剥离的修饰键，条件取按下时的 pane 设置和上报模式。
pub fn right_click_passthrough(
    mouse_reporting: bool,
    enabled: bool,
    configured: Option<KeyModifiers>,
    modifiers: KeyModifiers,
) -> Option<KeyModifiers> {
    if !mouse_reporting {
        return None;
    }
    if enabled && modifiers.is_empty() {
        return Some(KeyModifiers::NONE);
    }
    configured.filter(|configured| *configured == modifiers)
}

/// 按右键落点与透传修饰键给出结论。
///
/// 前置条件：`passthrough` 只在 pane 上报鼠标时按修饰键命中传入。pane 内容区
/// 命中透传时转发，其余可右键的目标打开菜单，没有目标的表面不动作。
pub fn right_click(surface: RightClickSurface<'_>, passthrough: bool) -> RightClickAction<'_> {
    match surface {
        RightClickSurface::PaneContent(_) if passthrough => RightClickAction::Forward,
        RightClickSurface::PaneContent(pane) => {
            RightClickAction::OpenMenu(ContextTarget::Pane(pane))
        }
        RightClickSurface::PaneBorder(pane) => {
            RightClickAction::OpenMenu(ContextTarget::Pane(pane))
        }
        RightClickSurface::Tab(tab) => RightClickAction::OpenMenu(ContextTarget::Tab(tab)),
        RightClickSurface::SidebarSpace(space) => {
            RightClickAction::OpenMenu(ContextTarget::Space(space))
        }
        RightClickSurface::SidebarAgent(pane) => {
            RightClickAction::OpenMenu(ContextTarget::Pane(pane))
        }
        RightClickSurface::Other => RightClickAction::Ignore,
    }
}

impl<'a> From<&'a crate::render::hits::Surface> for RightClickSurface<'a> {
    fn from(surface: &'a crate::render::hits::Surface) -> Self {
        match surface {
            crate::render::hits::Surface::Pane { pane, .. } => Self::PaneContent(pane),
            crate::render::hits::Surface::Border { pane, .. } => Self::PaneBorder(pane),
            crate::render::hits::Surface::Tab(tab) => Self::Tab(tab),
            crate::render::hits::Surface::SidebarSpace(space) => Self::SidebarSpace(space),
            crate::render::hits::Surface::SidebarAgent(pane) => Self::SidebarAgent(pane),
            crate::render::hits::Surface::Scrollbar { .. }
            | crate::render::hits::Surface::Splitter(_)
            | crate::render::hits::Surface::SidebarMachine { .. }
            | crate::render::hits::Surface::SidebarEndpointSpace { .. }
            | crate::render::hits::Surface::SidebarAgentGroup(_)
            | crate::render::hits::Surface::SidebarEndpointAgent(_)
            | crate::render::hits::Surface::AgentSortToggle
            | crate::render::hits::Surface::SidebarWorktreeGroup { .. }
            | crate::render::hits::Surface::SidebarDivider
            | crate::render::hits::Surface::SidebarSplitter
            | crate::render::hits::Surface::SidebarToggle
            | crate::render::hits::Surface::SidebarIcon(_)
            | crate::render::hits::Surface::SidebarScrollbar(_)
            | crate::render::hits::Surface::SidebarNew
            | crate::render::hits::Surface::SidebarMenu
            | crate::render::hits::Surface::NewTab
            | crate::render::hits::Surface::TabScrollLeft
            | crate::render::hits::Surface::TabScrollRight
            | crate::render::hits::Surface::MobileSwitch
            | crate::render::hits::Surface::MobileClose
            | crate::render::hits::Surface::MobileTarget(_)
            | crate::render::hits::Surface::Overlay
            | crate::render::hits::Surface::Notification
            | crate::render::hits::Surface::Empty => Self::Other,
        }
    }
}
