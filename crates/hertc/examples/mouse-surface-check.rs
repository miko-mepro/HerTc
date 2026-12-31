//! 验证表面命中矩形：pane 内容区、分割线、滚动条与浮层与绘制结果一致。

use crossterm::event::KeyModifiers;
use hertc::input::keys::KeyMap;
use hertc::input::navigate::NavEntry;
use hertc::input::mouse::{
    ContextTarget, RightClickAction, RightClickSurface, right_click, right_click_passthrough,
    sidebar_drag_width,
};
use hertc::overlay::overlay::Overlay;
use hertc::render::hits::{Hits, SidebarViewport, Surface};
use hertc::render::overlay as overlay_render;
use hertc::render::scrollbar::Metrics;
use hertc::render::sidebar::{AgentGroupKey, SidebarRegion, divider_column};
use hertc::render::theme::Palette;
use hertc::runtime::View;
use hertc::workspace::model::{Dir, Rect, Workspace};
use hertc::workspace::ops::DropTarget;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect as URect;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect { x, y, w, h }
}

fn area_80x24() -> Rect {
    rect(0, 0, 80, 24)
}

/// 两个 pane 左右分屏的结构。
fn split_workspace() -> (Workspace, String, String) {
    let mut ws = Workspace::with_terminal("terminal-1");
    let space = ws.spaces[0].id.clone();
    let tab = ws.spaces[0].tabs[0].id.clone();
    ws.split(&space, &tab, Dir::H, "terminal-2").expect("split");
    (ws, space, tab)
}

fn main() {
    let mut failures = 0;

    let (ws, space, tab) = split_workspace();
    let tree = ws.tab(&space, &tab).expect("tab").tree.clone();
    let area = area_80x24();

    // 1. pane 内容区是内容区的一个划分
    let without_gutter = Hits::build(&tree, area, false, None);
    let mut covered = 0u32;
    for (rect, _) in &without_gutter.panes {
        covered += u32::from(rect.w) * u32::from(rect.h);
    }
    check(
        &mut failures,
        "1.1 关掉 gutter 时 pane 矩形铺满内容区",
        covered == u32::from(area.w) * u32::from(area.h),
    );

    let mut overlapped = false;
    for (index, (a, _)) in without_gutter.panes.iter().enumerate() {
        for (b, _) in without_gutter.panes.iter().skip(index + 1) {
            if a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h {
                overlapped = true;
            }
        }
    }
    check(&mut failures, "1.2 pane 矩形互不重叠", !overlapped);

    check(
        &mut failures,
        "1.3 两个 pane 各占一半宽度",
        without_gutter
            .panes
            .iter()
            .all(|(rect, _)| rect.w == 40 && rect.h == 24),
    );

    // 2. gutter 打开时滚动条那一列正好是每个 pane 的末列
    let with_gutter = Hits::build(&tree, area, true, None);
    let gutter_ok = with_gutter.scrollbars.len() == with_gutter.panes.len()
        && with_gutter.scrollbars.iter().all(|(track, pane)| {
                track.w == 1
                    && track.h == 24
                    && with_gutter
                        .pane_outers
                        .iter()
                        .any(|(outer, id)| id == pane && track.x == outer.x + outer.w - 1)
            });
    check(&mut failures, "2.1 每个 pane 末列是一条滚动条", gutter_ok);

    check(
        &mut failures,
        "2.2 有 gutter 时内容区宽度减一",
        with_gutter
            .panes
            .iter()
            .zip(with_gutter.pane_outers.iter())
            .all(|((content, _), (outer, _))| content.w + 1 == outer.w),
    );

    check(
        &mut failures,
        "2.3 滚动条先于分割线命中",
        matches!(
            with_gutter.surface_at(39, 5),
            Surface::Scrollbar { track, .. } if track == rect(39, 0, 1, 24)
        ),
    );

    // 3. 分割线覆盖两个 pane 的交界列
    let splitter_rects: Vec<Rect> = without_gutter
        .splitters
        .iter()
        .map(|(rect, _)| *rect)
        .collect();
    check(
        &mut failures,
        "3.1 一条左右分割线",
        without_gutter.splitters.len() == 1,
    );
    check(
        &mut failures,
        "3.2 分割线矩形跨交界列并含容差",
        splitter_rects
            .first()
            .is_some_and(|rect| rect.x == 39 && rect.w == 3 && rect.y == 0 && rect.h == 24),
    );
    check(
        &mut failures,
        "3.3 交界列命中分割线",
        matches!(
            without_gutter.surface_at(40, 5),
            Surface::Splitter(hit) if hit.dir == Dir::H && hit.line == 40 && hit.path.is_empty()
        ),
    );
    check(
        &mut failures,
        "3.4 关掉 gutter 后原先的滚动条列命中分割线",
        matches!(
            without_gutter.surface_at(39, 5),
            Surface::Splitter(hit) if hit.line == 40
        ),
    );
    check(
        &mut failures,
        "3.5 分割线外的列仍命中 pane",
        matches!(
            without_gutter.surface_at(20, 5),
            Surface::Pane { ref pane, .. } if pane == "pane-1"
        ),
    );

    // 4. 矩形与真实绘制一致：每个 pane 的首格写上自己的字符
    let mut view = View::new(1024 * 1024, false);
    let rects: Vec<(&str, Rect)> = without_gutter
        .panes
        .iter()
        .map(|(rect, pane)| (pane.as_str(), *rect))
        .collect();
    view.sync(&rects);
    view.feed("pane-1", b"AAA");
    view.feed("pane-2", b"BBB");
    let mut buffer = Buffer::empty(URect {
        x: 0,
        y: 0,
        width: area.w,
        height: area.h,
    });
    view.draw(&mut buffer, &rects, Some("pane-1"), None);
    let glyph_at = |buffer: &Buffer, x: u16, y: u16| {
        buffer
            .cell((x, y))
            .map(|cell| cell.symbol().to_string())
            .unwrap_or_default()
    };
    check(
        &mut failures,
        "4.1 左侧 pane 首格画出自己的内容",
        glyph_at(&buffer, 0, 0) == "A",
    );
    check(
        &mut failures,
        "4.2 右侧 pane 首格按命中矩形的位置画出自己的内容",
        without_gutter
            .panes
            .iter()
            .find(|(_, pane)| pane == "pane-2")
            .is_some_and(|(rect, _)| glyph_at(&buffer, rect.x, rect.y) == "B"),
    );

    // 5. 浮层层：矩形取自绘制结果
    let mut ws2 = Workspace::with_terminal("terminal-1");
    let _ = &mut ws2;
    let mut overlay = Overlay::help();
    let mut buffer = Buffer::empty(URect {
        x: 0,
        y: 0,
        width: area.w,
        height: area.h,
    });
    let drawn = overlay_render::draw(
        &mut buffer,
        &mut overlay,
        area,
        &KeyMap::defaults(),
        &Palette::default(),
    );
    let popup = drawn.popup;
    let with_overlay = Hits::build(&tree, area, false, Some(drawn));
    check(
        &mut failures,
        "5.1 浮层矩形与绘制返回一致",
        with_overlay
            .overlay
            .as_ref()
            .is_some_and(|hit| hit.popup == popup),
    );
    check(
        &mut failures,
        "5.2 浮层矩形内命中浮层",
        with_overlay.overlay.as_ref().is_some_and(|hit| {
            hit.popup.w > 0
                && matches!(
                    with_overlay.surface_at(hit.popup.x, hit.popup.y),
                    Surface::Overlay
                )
        }),
    );
    check(
        &mut failures,
        "5.3 浮层外仍按 pane 命中",
        matches!(
            with_overlay.surface_at(0, 0),
            Surface::Pane { ref pane, .. } if pane == "pane-1"
        ),
    );

    // 5.1 打开边框时边框与内容区各自命中
    {
        use hertc::render::border::PaneBorders;
        use hertc::render::hits::Borders;

        let bordered = Hits::build_with(
            &tree,
            area,
            false,
            None,
            Borders {
                mode: PaneBorders::Auto,
                gaps: false,
                outer: true,
                focus: Some("pane-1"),
            },
        );
        check(
            &mut failures,
            "5.1.1 80x24 分屏画边框后两个 pane 的完整矩形仍铺满内容区",
            bordered.pane_outers.len() == 2
                && bordered.pane_outers[0].0 == rect(0, 0, 40, 24)
                && bordered.pane_outers[1].0 == rect(40, 0, 40, 24),
        );
        check(
            &mut failures,
            "5.1.2 左上角命中左侧 pane 的边框，边框内一格起是内容区",
            matches!(
                bordered.surface_at(0, 0),
                Surface::Border { ref pane, .. } if pane == "pane-1"
            ) && matches!(
                bordered.surface_at(1, 1),
                Surface::Pane { ref pane, .. } if pane == "pane-1"
            ),
        );
        check(
            &mut failures,
            "5.1.3 交界列仍是分割线，右侧 pane 的上边框命中该 pane",
            matches!(bordered.surface_at(40, 5), Surface::Splitter(_))
                && matches!(
                    bordered.surface_at(45, 0),
                    Surface::Border { ref pane, .. } if pane == "pane-2"
                )
                && bordered
                    .panes
                    .iter()
                    .any(|(rect, pane)| pane == "pane-2" && rect.x == 41 && rect.y == 1),
        );

        let small = Hits::build_with(
            &tree,
            rect(0, 0, 40, 12),
            false,
            None,
            Borders {
                mode: PaneBorders::Auto,
                gaps: false,
                outer: true,
                focus: Some("pane-1"),
            },
        );
        check(
            &mut failures,
            "5.1.4 40x12 下边框矩形与内容区仍成对出现",
            small.pane_outers.len() == 2
                && small.panes.len() == 2
                && small.panes[0].0 == rect(1, 1, 19, 10)
                && small.panes[1].0 == rect(21, 1, 18, 10),
        );

        let plain = Hits::build_with(&tree, area, false, None, Borders::default());
        check(
            &mut failures,
            "5.1.5 关掉边框时内容区铺满，左上角直接命中 pane 内容",
            plain.panes.iter().all(|(rect, _)| rect.h == area.h)
                && plain.pane_outers[0].0 == rect(0, 0, 40, 24)
                && matches!(
                    plain.surface_at(0, 0),
                    Surface::Pane { ref pane, .. } if pane == "pane-1"
                ),
        );
    }

    // 5.6 tab bar 的新建按钮与滚动按钮各自命中，且不与 tab 重叠
    {
        let mut chrome = Hits {
            tab_bar: Some(rect(26, 0, 54, 1)),
            tab_strip: Some(rect(26, 0, 22, 1)),
            ..Hits::default()
        };
        chrome.tabs.push(hertc::render::hits::TabHit {
            rect: rect(29, 0, 8, 1),
            tab: "tab-1".to_string(),
        });
        chrome.tabs.push(hertc::render::hits::TabHit {
            rect: rect(38, 0, 4, 1),
            tab: "tab-2".to_string(),
        });
        chrome.new_tab = Some(rect(45, 0, 3, 1));
        chrome.tab_scroll_left = Some(rect(26, 0, 3, 1));
        chrome.tab_scroll_right = Some(rect(42, 0, 3, 1));
        check(
            &mut failures,
            "5.6 新建按钮与左右滚动按钮各自命中",
            matches!(chrome.surface_at(46, 0), Surface::NewTab)
                && matches!(chrome.surface_at(27, 0), Surface::TabScrollLeft)
                && matches!(chrome.surface_at(43, 0), Surface::TabScrollRight),
        );
        check(
            &mut failures,
            "5.6 tab 两半与滚动按钮按完整顺序落位，标线取同一份矩形",
            chrome.tab_drop_at(30, 0) == Some((DropTarget::Before("tab-1".into()), rect(28, 0, 1, 1)))
                && chrome.tab_drop_at(35, 0) == Some((DropTarget::After("tab-1".into()), rect(37, 0, 1, 1)))
                && chrome.tab_drop_at(41, 0) == Some((DropTarget::After("tab-2".into()), rect(41, 0, 1, 1)))
                && chrome.tab_drop_at(27, 0) == Some((DropTarget::Start, rect(29, 0, 1, 1)))
                && chrome.tab_drop_at(43, 0) == Some((DropTarget::End, rect(41, 0, 1, 1)))
                && chrome.tab_drop_at(35, 1).is_none(),
        );
        check(
            &mut failures,
            "5.6 tab 命中优先于新建与滚动按钮",
            matches!(chrome.surface_at(30, 0), Surface::Tab(ref tab) if tab == "tab-1"),
        );
    }

    // 6. 单 pane 没有分割线，窄 pane 不留 gutter
    let ws3 = Workspace::with_terminal("terminal-1");
    let single = ws3.spaces[0].tabs[0].tree.clone();
    let single_gutter = Hits::build(&single, area, true, None);
    check(
        &mut failures,
        "6.1 单 pane 没有分割线",
        single_gutter.splitters.is_empty(),
    );
    check(
        &mut failures,
        "6.2 窄 pane 不留 gutter",
        Hits::build(&single, rect(0, 0, 4, 10), true, None)
            .scrollbars
            .is_empty(),
    );

    // 7. 鼠标手势的纯函数
    let group_key = AgentGroupKey {
        endpoint: None,
        space: "space-1".to_string(),
    };
    let sidebar = Hits {
        sidebar: Some(rect(0, 0, 26, 24)),
        sidebar_splitter: Some(rect(0, 12, 25, 1)),
        sidebar_toggle: Some(rect(24, 23, 1, 1)),
        sidebar_agent_groups: vec![
            (rect(0, 12, 25, 1), group_key.clone()),
            (rect(0, 16, 25, 1), group_key.clone()),
            (rect(0, 23, 25, 1), group_key.clone()),
        ],
        sidebar_agents_viewport: Some(SidebarViewport {
            body: rect(0, 15, 25, 9),
            metrics: Metrics {
                offset: 0,
                max_offset: 5,
                viewport_rows: 9,
            },
            scrollbar: Some(rect(24, 15, 1, 9)),
        }),
        ..Hits::default()
    };
    check(
        &mut failures,
        "7.1 区段分隔与 scrollbar 按当前帧生效，收起按钮覆盖 scrollbar 末格",
        sidebar.surface_at(24, 12) == Surface::SidebarSplitter
            && sidebar.surface_at(24, 22) == Surface::SidebarScrollbar(SidebarRegion::Agents)
            && sidebar.surface_at(24, 23) == Surface::SidebarToggle
            && sidebar.sidebar_region_at(0, 12).is_none(),
    );
    check(
        &mut failures,
        "7.1 agent 分组头优先级低于 toggle/splitter/scrollbar，其余列命中整行",
        sidebar.surface_at(5, 12) == Surface::SidebarSplitter
            && sidebar.surface_at(24, 16) == Surface::SidebarScrollbar(SidebarRegion::Agents)
            && sidebar.surface_at(24, 23) == Surface::SidebarToggle
            && sidebar.surface_at(0, 16) == Surface::SidebarAgentGroup(group_key.clone())
            && sidebar.surface_at(23, 16) == Surface::SidebarAgentGroup(group_key.clone()),
    );

    let chrome_area = rect(0, 0, 80, 24);
    check(
        &mut failures,
        "7.2.1 指针列换算侧栏宽度",
        sidebar_drag_width(chrome_area, 29, 18, 36) == 30,
    );
    check(
        &mut failures,
        "7.2.2 拖到下限以下夹取到下限",
        sidebar_drag_width(chrome_area, 5, 18, 36) == 18,
    );
    check(
        &mut failures,
        "7.2.3 拖到上限以上夹取到上限",
        sidebar_drag_width(chrome_area, 50, 18, 36) == 36,
    );
    check(
        &mut failures,
        "7.2.4 宽度按区域左缘换算",
        sidebar_drag_width(rect(10, 0, 70, 24), 39, 18, 36) == 30,
    );
    check(
        &mut failures,
        "7.2.5 侧栏分界列是侧栏右缘那一列，与侧栏行组不重叠",
        divider_column(URect {
            x: 0,
            y: 2,
            width: 26,
            height: 30,
        }) == URect {
            x: 25,
            y: 2,
            width: 1,
            height: 30,
        } && divider_column(URect {
            x: 5,
            y: 2,
            width: 26,
            height: 30,
        }) == URect {
            x: 30,
            y: 2,
            width: 1,
            height: 30,
        },
    );
    check(
        &mut failures,
        "7.2.6 侧栏宽度为零时没有分界列",
        divider_column(URect {
            x: 0,
            y: 2,
            width: 0,
            height: 30,
        }) == URect {
            x: 0,
            y: 2,
            width: 0,
            height: 0,
        },
    );

    let mut ordering = Workspace::with_terminal("t1");
    let (first_visible, _, _) = ordering.new_space("two", "t2", None);
    let (last_visible, _, _) = ordering.new_space("three", "t3", None);
    let (next, _, _) = ordering.new_space("four", "t4", None);
    let spaces = Hits {
        sidebar_spaces_viewport: Some(SidebarViewport {
            body: rect(0, 2, 20, 6),
            metrics: Metrics {
                offset: 1,
                max_offset: 2,
                viewport_rows: 2,
            },
            scrollbar: Some(rect(19, 2, 1, 6)),
        }),
        sidebar_spaces: vec![
            (rect(0, 2, 19, 2), first_visible.clone()),
            (rect(0, 5, 19, 2), last_visible),
        ],
        ..Hits::default()
    };
    check(
        &mut failures,
        "7.3 裁剪后的首尾落位按完整顺序选取相邻 space",
        spaces.sidebar_space_drop_at(5, 2, &ordering.spaces)
            == Some((DropTarget::Before(first_visible), rect(0, 1, 19, 1)))
            && spaces.sidebar_space_drop_at(5, 7, &ordering.spaces)
                == Some((DropTarget::Before(next), rect(0, 7, 19, 1)))
            && spaces.sidebar_space_drop_at(5, 8, &ordering.spaces).is_none(),
    );

    check(
        &mut failures,
        "7.4.1 未按修饰键时右键 pane 内容区开菜单",
        right_click(RightClickSurface::PaneContent("pane-1"), false)
            == RightClickAction::OpenMenu(ContextTarget::Pane("pane-1")),
    );
    check(
        &mut failures,
        "7.4.2 按住透传修饰键时右键 pane 内容区转发",
        right_click(RightClickSurface::PaneContent("pane-1"), true) == RightClickAction::Forward,
    );
    let control = KeyModifiers::CONTROL;
    let alt = KeyModifiers::ALT;
    let none = KeyModifiers::NONE;
    check(
        &mut failures,
        "2.5 透传要求 pane 上报，按配置精确匹配并剥离修饰键",
        right_click_passthrough(true, false, Some(control), control) == Some(control)
            && right_click_passthrough(true, true, Some(control), control | alt).is_none()
            && right_click_passthrough(true, true, Some(control), none) == Some(none)
            && right_click_passthrough(true, true, Some(control), alt).is_none()
            && right_click_passthrough(false, true, Some(control), none).is_none()
            && right_click_passthrough(false, true, Some(control), control).is_none(),
    );
    check(
        &mut failures,
        "7.4.3 按住透传修饰键时右键 pane 边框仍开菜单",
        right_click(RightClickSurface::PaneBorder("pane-1"), true)
            == RightClickAction::OpenMenu(ContextTarget::Pane("pane-1")),
    );
    check(
        &mut failures,
        "7.4.4 右键 tab 开菜单",
        right_click(RightClickSurface::Tab("tab-1"), false)
            == RightClickAction::OpenMenu(ContextTarget::Tab("tab-1")),
    );
    check(
        &mut failures,
        "7.4.5 右键侧栏 space 行开菜单",
        right_click(RightClickSurface::SidebarSpace("space-1"), false)
            == RightClickAction::OpenMenu(ContextTarget::Space("space-1")),
    );
    check(
        &mut failures,
        "7.4.6 右键侧栏 agent 行开该 pane 的菜单",
        right_click(RightClickSurface::SidebarAgent("pane-2"), false)
            == RightClickAction::OpenMenu(ContextTarget::Pane("pane-2")),
    );
    check(
        &mut failures,
        "7.4.7 没有右键目标的表面不动作",
        right_click(RightClickSurface::Other, true) == RightClickAction::Ignore,
    );
    let pane_surface = Surface::Pane {
        pane: "pane-1".to_string(),
        outer: rect(0, 0, 40, 24),
    };
    check(
        &mut failures,
        "7.4.8 命中表里的 pane 表面按内容区处理",
        right_click(RightClickSurface::from(&pane_surface), false)
            == RightClickAction::OpenMenu(ContextTarget::Pane("pane-1")),
    );
    let group_surface = Surface::SidebarAgentGroup(group_key);
    check(
        &mut failures,
        "7.4.9 右键 agent 分组头忽略不弹菜单",
        RightClickSurface::from(&group_surface) == RightClickSurface::Other
            && right_click(RightClickSurface::from(&group_surface), false)
                == RightClickAction::Ignore,
    );

    // 8 单列布局的命中优先级：关闭 > 条目 > switch，且这些表面盖住 pane 时不返回 Pane
    let narrow_area = rect(0, 0, 80, 10);
    let mut narrow_hits = Hits::build(&tree, narrow_area, false, None);
    let target_entry = NavEntry::Space(space.clone());
    narrow_hits.mobile_switch = Some(rect(20, 0, 10, 2));
    narrow_hits.mobile_close = Some(rect(0, 0, 10, 2));
    narrow_hits.mobile_targets = vec![(rect(0, 0, 20, 2), target_entry.clone())];
    narrow_hits.mobile_max_scroll = 5;
    check(
        &mut failures,
        "8.1 关闭按钮优先于重叠的条目",
        narrow_hits.surface_at(1, 0) == Surface::MobileClose,
    );
    check(
        &mut failures,
        "8.2 条目优先于 pane 内容区",
        narrow_hits.surface_at(15, 0) == Surface::MobileTarget(target_entry.clone()),
    );
    check(
        &mut failures,
        "8.3 switch 按钮在无重叠处命中",
        narrow_hits.surface_at(25, 0) == Surface::MobileSwitch,
    );
    check(
        &mut failures,
        "8.4 表面盖住的 pane 区域不返回 Pane",
        !matches!(narrow_hits.surface_at(5, 1), Surface::Pane { .. }),
    );
    check(
        &mut failures,
        "8.5 空白处返回 Empty",
        narrow_hits.surface_at(50, 12) == Surface::Empty,
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
