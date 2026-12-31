//! 验证渲染：BSP 布局、pane VT 回放与跨帧序列、侧栏/tab bar、agent 状态显示、主题。

use std::collections::BTreeMap;
use std::time::Instant;

use hc_vt::{CellColor, Rgb, Wide};
use hertc::agent::board::AgentBoard;
use hertc::config::{ClipboardPosition, HerdrPosition};
use hertc::git::board::{GitBoard, PanePlace};
use hertc::git::probe::RepoFacts;
use hertc::host::{self, HostFacts, HostReply};
use hertc::input::keys::KeyMap;
use hertc::input::modes::Mode;
use hertc::input::navigate::NavEntry;
use hertc::overlay::worktree::open_create;
use hertc::render::overlay as overlay_render;
use hertc::render::scrollbar;
use hertc::render::toast;
use hertc::render::{border, chrome, layout, mobile, sidebar, theme, vt::PaneVt};
use hertc::runtime::View;
use hertc::workspace::model::{Dir, Rect, Workspace};
use hertc::worktree::model::Source;
use hertc_agent::{Agent, AgentState};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn first_row_text(vt: &mut PaneVt) -> String {
    let frame = vt.frame().expect("frame");
    let cells = &frame.rows.iter().find(|row| row.y == 0).expect("row").cells;
    cells
        .iter()
        .map(|cell| {
            if cell.text.is_empty() {
                " ".to_string()
            } else {
                cell.text.clone()
            }
        })
        .collect()
}

fn render_buffer_git_mode(
    width: u16,
    height: u16,
    workspace: &Workspace,
    active_tab: usize,
    board: &AgentBoard,
    git: chrome::GitView<'_>,
    sidebar_visible: bool,
    mode_text: Option<&str>,
    mobile_width_threshold: u16,
) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let theme = theme::Palette::default();
    let records: BTreeMap<String, hc_proto::terminal::Terminal> = BTreeMap::new();
    let sidebar_config = hertc::config::sidebar::SidebarConfig::default();
    terminal
        .draw(|frame| {
            let chrome_layout = chrome::layout(
                frame.area(),
                options_with_threshold(sidebar_visible, mobile_width_threshold),
            );
            let tabs = workspace
                .spaces
                .first()
                .map(|space| {
                    tab_bar_layout(space, active_tab, chrome_layout.tabs, board, git, &theme)
                })
                .unwrap_or_default();
            chrome::draw(
                frame,
                chrome_layout,
                &tabs,
                workspace,
                0,
                active_tab,
                &theme::Palette::default(),
                board,
                git,
                &records,
                &sidebar_config,
                sidebar::DEFAULT_SECTION_SPLIT,
                &mut sidebar::Scroll::default(),
                None,
                hertc::config::StatusIndicatorStyle::Dots,
                hertc::config::AgentPanelSort::Spaces,
                None,
                false,
            );
            if let (Some(rect), Some(text)) = (chrome_layout.mode_bar, mode_text) {
                chrome::draw_mode_bar(frame, rect, &theme, text);
            }
        })
        .expect("draw");
    terminal.backend().buffer().clone()
}

fn render_buffer_git(
    width: u16,
    height: u16,
    workspace: &Workspace,
    active_tab: usize,
    board: &AgentBoard,
    git: chrome::GitView<'_>,
) -> ratatui::buffer::Buffer {
    render_buffer_git_mode(
        width,
        height,
        workspace,
        active_tab,
        board,
        git,
        true,
        None,
        chrome::LayoutOptions::default().mobile_width_threshold,
    )
}

/// 显式关掉单列布局的渲染，用来核对宽布局下 tab bar 的裁切与滚动按钮。
fn render_buffer_wide_tab_bar(
    width: u16,
    height: u16,
    workspace: &Workspace,
    active_tab: usize,
    board: &AgentBoard,
) -> ratatui::buffer::Buffer {
    let git = GitBoard::new();
    render_buffer_git_mode(
        width,
        height,
        workspace,
        active_tab,
        board,
        chrome::GitView {
            board: &git,
            enabled: true,
            now: Instant::now(),
        },
        true,
        None,
        0,
    )
}

/// 在 40x12 的 TestBackend 上绘制单列 header，返回 buffer 与 header 几何。
fn mobile_header_buffer(
    workspace: &Workspace,
    board: &AgentBoard,
    active_tab: usize,
) -> (ratatui::buffer::Buffer, mobile::MobileHeader) {
    let backend = TestBackend::new(40, 12);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let palette = theme::Palette::default();
    let git = GitBoard::new();
    let facts = mobile::MobileFacts {
        workspace,
        active_space: 0,
        active_tab,
        board,
        agent_panel_sort: Default::default(),
        git: &git,
        git_enabled: false,
        theme: &palette,
        status_indicators: Default::default(),
    };
    let chrome_layout = chrome::layout(
        ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: 40,
            height: 12,
        },
        chrome::LayoutOptions::default(),
    );
    let header = mobile::header_layout(chrome_layout.mobile_header);
    terminal
        .draw(|frame| {
            mobile::draw_header(frame.buffer_mut(), header, &facts);
        })
        .expect("draw");
    (terminal.backend().buffer().clone(), header)
}

/// 一行文本的全部 span 拼接结果。
fn line_text(line: &ratatui::text::Line<'_>) -> String {
    line.spans.iter().map(|span| span.content.as_ref()).collect()
}

/// 渲染一帧：内容区铺满哨兵字符，随后绘制 chrome 与模式条，用于核对模式条覆盖的只有最后一行。
fn render_mode_scene(
    width: u16,
    height: u16,
    workspace: &Workspace,
    active_tab: usize,
    board: &AgentBoard,
    git: chrome::GitView<'_>,
    sidebar_visible: bool,
    router: &hertc::input::route::Router,
) -> (ratatui::buffer::Buffer, chrome::Chrome) {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let theme = theme::Palette::default();
    let records: BTreeMap<String, hc_proto::terminal::Terminal> = BTreeMap::new();
    let sidebar_config = hertc::config::sidebar::SidebarConfig::default();
    let mut chrome_layout = None;
    terminal
        .draw(|frame| {
            let area = frame.area();
            for y in area.top()..area.bottom() {
                for x in area.left()..area.right() {
                    if let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
                        cell.set_symbol("#");
                    }
                }
            }
            let layout = chrome::layout(area, options(sidebar_visible));
            let tabs = workspace
                .spaces
                .first()
                .map(|space| tab_bar_layout(space, active_tab, layout.tabs, board, git, &theme))
                .unwrap_or_default();
            chrome::draw(
                frame,
                layout,
                &tabs,
                workspace,
                0,
                active_tab,
                &theme::Palette::default(),
                board,
                git,
                &records,
                &sidebar_config,
                sidebar::DEFAULT_SECTION_SPLIT,
                &mut sidebar::Scroll::default(),
                None,
                hertc::config::StatusIndicatorStyle::Dots,
                hertc::config::AgentPanelSort::Spaces,
                None,
                false,
            );
            if let Some(rect) = layout.mode_bar {
                chrome::render_mode_bar(frame, rect, &theme, router, None, false, None);
            }
            chrome_layout = Some(layout);
        })
        .expect("draw");
    (
        terminal.backend().buffer().clone(),
        chrome_layout.expect("layout"),
    )
}

/// 按行填充字符 A、B、C…… 的帧，用于核对模式条只改动自身一行。
fn render_mode_row(
    width: u16,
    height: u16,
    rect: ratatui::layout::Rect,
    router: &hertc::input::route::Router,
) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let theme = theme::Palette::default();
    terminal
        .draw(|frame| {
            let area = frame.area();
            for y in area.top()..area.bottom() {
                let symbol = char::from(b'A' + (y as u8 % 26)).to_string();
                for x in area.left()..area.right() {
                    if let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
                        cell.set_symbol(&symbol);
                    }
                }
            }
            chrome::render_mode_bar(frame, rect, &theme, router, None, false, None);
        })
        .expect("draw");
    terminal.backend().buffer().clone()
}

/// 前缀模式条的示例文本：取当前默认键位表。
fn prefix_bar_sample() -> String {
    chrome::prefix_bar_text(&KeyMap::defaults())
}

fn chrome_rects(chrome: &chrome::Chrome) -> Vec<ratatui::layout::Rect> {
    let mut rects = vec![chrome.tabs, chrome.content];
    rects.extend(chrome.sidebar);
    rects.extend(chrome.mode_bar);
    rects.retain(|rect| !rect.is_empty());
    rects
}

/// 用指定 palette 渲染整个 chrome，用来核对主题换色后的逐格取色。
fn render_buffer_with_palette(
    width: u16,
    height: u16,
    workspace: &Workspace,
    active_tab: usize,
    board: &AgentBoard,
    palette: &theme::Palette,
) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let git = GitBoard::new();
    let records: BTreeMap<String, hc_proto::terminal::Terminal> = BTreeMap::new();
    let sidebar_config = hertc::config::sidebar::SidebarConfig::default();
    terminal
        .draw(|frame| {
            let layout = chrome::layout(frame.area(), options(true));
            let tabs = workspace
                .spaces
                .first()
                .map(|space| {
                    tab_bar_layout(
                        space,
                        active_tab,
                        layout.tabs,
                        board,
                        chrome::GitView {
                            board: &git,
                            enabled: true,
                            now: Instant::now(),
                        },
                        palette,
                    )
                })
                .unwrap_or_default();
            chrome::draw(
                frame,
                layout,
                &tabs,
                workspace,
                0,
                active_tab,
                palette,
                board,
                chrome::GitView {
                    board: &git,
                    enabled: true,
                    now: Instant::now(),
                },
                &records,
                &sidebar_config,
                sidebar::DEFAULT_SECTION_SPLIT,
                &mut sidebar::Scroll::default(),
                None,
                hertc::config::StatusIndicatorStyle::Dots,
                hertc::config::AgentPanelSort::Spaces,
                None,
                false,
            );
        })
        .expect("draw");
    terminal.backend().buffer().clone()
}

fn render_buffer(
    width: u16,
    height: u16,
    workspace: &Workspace,
    active_tab: usize,
    board: &AgentBoard,
) -> ratatui::buffer::Buffer {
    let git = GitBoard::new();
    render_buffer_git(
        width,
        height,
        workspace,
        active_tab,
        board,
        chrome::GitView {
            board: &git,
            enabled: true,
            now: Instant::now(),
        },
    )
}

fn buffer_text(buffer: &ratatui::buffer::Buffer, width: u16, height: u16) -> String {
    let mut out = String::new();
    for y in 0..height {
        for x in 0..width {
            if let Some(cell) = buffer.cell((x, y)) {
                out.push_str(cell.symbol());
            }
        }
        out.push('\n');
    }
    out
}

fn row_text(buffer: &ratatui::buffer::Buffer, width: u16, y: u16) -> String {
    let mut out = String::new();
    for x in 0..width {
        if let Some(cell) = buffer.cell((x, y)) {
            out.push_str(cell.symbol());
        }
    }
    out
}

fn row_span(buffer: &ratatui::buffer::Buffer, x: u16, y: u16, width: u16) -> String {
    let mut out = String::new();
    for column in x..x.saturating_add(width) {
        if let Some(cell) = buffer.cell((column, y)) {
            out.push_str(cell.symbol());
        }
    }
    out
}

/// 侧栏展开或收起、其余取缺省值的布局参数。
fn options(expanded: bool) -> chrome::LayoutOptions {
    options_with_threshold(expanded, chrome::LayoutOptions::default().mobile_width_threshold)
}

/// 侧栏展开或收起、并显式给定单列布局阈值的布局参数。
fn options_with_threshold(expanded: bool, mobile_width_threshold: u16) -> chrome::LayoutOptions {
    chrome::LayoutOptions {
        sidebar_expanded: expanded,
        mobile_width_threshold,
        ..chrome::LayoutOptions::default()
    }
}

/// tab bar 的布局：没有右侧段条目时的形状，供只关心 tab 条的检查使用。
fn tab_bar_layout(
    space: &hertc::workspace::model::Space,
    active_tab: usize,
    rect: ratatui::layout::Rect,
    board: &AgentBoard,
    git: chrome::GitView<'_>,
    theme: &theme::Palette,
) -> chrome::TabBarLayout {
    let _ = (board, git);
    let mut state = chrome::TabBarState::default();
    chrome::tab_bar_layout(
        space,
        active_tab,
        rect,
        true,
        &mut state,
        theme,
        &[],
        " | ",
    )
}

fn render_text(width: u16, height: u16, workspace: &Workspace) -> String {
    let buffer = render_buffer(width, height, workspace, 0, &AgentBoard::new());
    buffer_text(&buffer, width, height)
}

/// 去掉所有空白后的文本；宽字符在缓冲里占两个单元格，逐字断言需要这一步。
fn squeezed(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

/// 含 `needle` 的那一行里，`needle` 首字符单元格的样式。
fn style_of(
    buffer: &ratatui::buffer::Buffer,
    width: u16,
    height: u16,
    needle: &str,
) -> Option<ratatui::style::Style> {
    for y in 0..height {
        let mut row = String::new();
        for x in 0..width {
            row.push_str(buffer.cell((x, y))?.symbol());
        }
        if let Some(byte) = row.find(needle) {
            let column = row[..byte].chars().count() as u16;
            return buffer.cell((column, y)).map(|cell| cell.style());
        }
    }
    None
}

/// 含 `needle` 的那一行里，`needle` 首字符单元格的前景色。
fn color_of(
    buffer: &ratatui::buffer::Buffer,
    width: u16,
    height: u16,
    needle: &str,
) -> Option<Color> {
    for y in 0..height {
        let mut row = String::new();
        for x in 0..width {
            row.push_str(buffer.cell((x, y))?.symbol());
        }
        if let Some(byte) = row.find(needle) {
            let column = row[..byte].chars().count() as u16;
            return buffer.cell((column, y)).map(|cell| cell.fg);
        }
    }
    None
}

fn base_frame(width: u16, height: u16) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| {
            let area = frame.area();
            for y in area.top()..area.bottom() {
                for x in area.left()..area.right() {
                    let symbol = if (x as usize + y as usize) % 2 == 0 {
                        "·"
                    } else {
                        " "
                    };
                    if let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
                        cell.set_symbol(symbol).set_style(
                            ratatui::style::Style::default()
                                .fg(Color::Green)
                                .bg(Color::Blue)
                                .add_modifier(ratatui::style::Modifier::ITALIC),
                        );
                    }
                }
            }
        })
        .expect("draw");
    terminal.backend().buffer().clone()
}

fn find_symbol(
    buffer: &ratatui::buffer::Buffer,
    content: Rect,
    symbol: &str,
) -> Option<(u16, u16)> {
    for y in content.y..content.y.saturating_add(content.h) {
        for x in content.x..content.x.saturating_add(content.w) {
            if buffer.cell((x, y)).map(|cell| cell.symbol()) == Some(symbol) {
                return Some((x, y));
            }
        }
    }
    None
}

/// 用 pane 的当前帧与默认色基准画一份缓冲。
fn pane_buffer(vt: &mut PaneVt, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let frame = vt.frame().expect("frame");
    let initial = vt.initial_colors().cloned();
    let area = ratatui::layout::Rect::new(0, 0, width, height);
    let mut buffer = ratatui::buffer::Buffer::empty(area);
    hertc::render::pane::draw(&mut buffer, area, &frame, initial.as_ref(), None);
    buffer
}

fn check_host_colors(failures: &mut u32, builtin: &hc_vt::Colors) {
    let foreground = Rgb { r: 8, g: 9, b: 10 };
    let background = Rgb {
        r: 32,
        g: 33,
        b: 34,
    };
    let indexed = Rgb { r: 1, g: 3, b: 5 };
    let rgb = |color: Rgb| Color::Rgb(color.r, color.g, color.b);
    let cells = b"\x1b[0mN\x1b[31mI\x1b[0;7mV\x1b[0m";
    let mut facts = HostFacts::default();
    host::apply_reply(HostReply::Foreground(foreground), &mut facts);
    host::apply_reply(HostReply::Palette(1, indexed), &mut facts);

    let mut pane = PaneVt::new(20, 1, 200);
    pane.set_host_theme(&facts.theme)
        .expect("partial host colors");
    pane.feed(cells);
    let baseline = pane.initial_colors().expect("host baseline");
    check(
        failures,
        "1.3 部分宿主答复保留未答复字段的 VT 内置值",
        baseline.background == builtin.background
            && baseline.palette[1] == indexed
            && baseline.palette[2] == builtin.palette[2],
    );
    let partial = pane_buffer(&mut pane, 20, 1);
    let reverse = &partial[(2, 0)];
    check(
        failures,
        "1.3 反显同时使用已答复前景与内置底色",
        reverse.fg == rgb(builtin.background) && reverse.bg == rgb(foreground),
    );

    let mut view = View::new(200, false);
    let rect = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 2,
    };
    let second = Rect { x: 20, ..rect };
    let rects = [("first", rect), ("second", second)];
    view.sync(&rects[..1]);
    view.set_host_theme(&facts.theme)
        .expect("existing pane baseline");
    view.feed("first", cells);
    view.feed("first", b"\x1b]11;#aabbcc\x1b\\\x1b]4;1;#102030\x1b\\");

    for index in 0..=u8::MAX {
        let color = Rgb {
            r: index,
            g: 17,
            b: 18,
        };
        host::apply_reply(HostReply::Palette(index, color), &mut facts);
    }
    host::apply_reply(HostReply::Background(background), &mut facts);
    host::apply_reply(
        HostReply::Foreground(Rgb {
            r: 90,
            g: 91,
            b: 92,
        }),
        &mut facts,
    );
    let foreground = facts.theme.foreground.expect("host foreground");

    view.sync(&rects);
    view.set_host_theme(&facts.theme)
        .expect("complete host colors");
    view.feed("second", cells);
    let draw = |view: &mut View| {
        let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 40, 2));
        view.draw(&mut buffer, &rects, None, None);
        buffer
    };
    let buffer = draw(&mut view);
    check(
        failures,
        "1.3 完整宿主答复应用于新 pane，普通颜色保留 reset 与索引",
        buffer[(20, 0)].fg == Color::Reset
            && buffer[(20, 0)].bg == Color::Reset
            && buffer[(21, 0)].fg == Color::Indexed(1)
            && buffer[(22, 0)].fg == rgb(background)
            && buffer[(22, 0)].bg == rgb(foreground),
    );
    check(
        failures,
        "1.3 宿主换色同步已有 pane 并保留程序的底色与索引改色",
        buffer[(0, 0)].bg == Color::Rgb(0xaa, 0xbb, 0xcc)
            && buffer[(1, 0)].fg == Color::Rgb(0x10, 0x20, 0x30)
            && buffer[(2, 0)].fg == Color::Rgb(0xaa, 0xbb, 0xcc)
            && buffer[(2, 0)].bg == rgb(foreground),
    );
    view.feed("first", b"\x1b]111\x1b\\\x1b]104;1\x1b\\");
    let reset = draw(&mut view);
    check(
        failures,
        "1.3 OSC 重置后采用新的宿主颜色基准",
        reset[(0, 0)].bg == Color::Reset
            && reset[(1, 0)].fg == Color::Indexed(1)
            && reset[(2, 0)].fg == rgb(background)
            && reset[(2, 0)].bg == rgb(foreground),
    );
}

fn main() {
    let mut failures = 0;

    // 4.1 BSP 布局
    let mut ws = Workspace::with_terminal("t1");
    let space = ws.spaces[0].id.clone();
    let tab = ws.space(&space).unwrap().tabs[0].id.clone();
    ws.split(&space, &tab, Dir::H, "t2").unwrap();
    ws.split(&space, &tab, Dir::V, "t3").unwrap();
    let chrome_layout = chrome::layout(
        ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: 120,
            height: 40,
        },
        options(true),
        );
    let area = layout::from_ratatui(chrome_layout.content);
    let rects = layout::pane_rects(&ws.tab(&space, &tab).unwrap().tree, area);
    let covered: u32 = rects
        .iter()
        .map(|(_, rect)| rect.w as u32 * rect.h as u32)
        .sum();
    let overlap = rects.iter().enumerate().any(|(i, (_, a))| {
        rects
            .iter()
            .skip(i + 1)
            .any(|(_, b)| a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h)
    });
    check(
        &mut failures,
        "4.1 内容区铺满且不重叠",
        rects.len() == 3 && covered == area.w as u32 * area.h as u32 && !overlap,
    );

    // 4.2 pane VT 回放
    let mut pane = PaneVt::new(20, 4, 200);
    pane.feed(b"\x1b[31mRED\x1b[0m\r\n");
    pane.feed("你好".as_bytes());
    let frame = pane.frame().expect("frame");
    let first = frame.rows.iter().find(|row| row.y == 0).expect("row");
    let second = frame.rows.iter().find(|row| row.y == 1).expect("row");
    check(
        &mut failures,
        "4.2 字符与颜色",
        first.cells[0].text == "R" && first.cells[0].fg == CellColor::Palette(1),
    );
    check(
        &mut failures,
        "4.2 双宽字符占两列",
        second.cells[0].text == "你"
            && second.cells[0].wide == Wide::Wide
            && second.cells[1].wide == Wide::SpacerTail,
    );

    // 4.3 跨帧转义序列与宽字符
    let mut pane = PaneVt::new(20, 2, 200);
    let bytes = "\x1b[32m绿\x1b[0m".as_bytes();
    pane.feed(&bytes[..3]);
    pane.feed(&bytes[3..]);
    let text = first_row_text(&mut pane);
    let frame = pane.frame().expect("frame");
    let cell = &frame.rows.iter().find(|row| row.y == 0).unwrap().cells[0];
    check(
        &mut failures,
        "4.3 切半的转义序列不产生片段",
        cell.text == "绿"
            && cell.fg == CellColor::Palette(2)
            && !text.trim_start().starts_with('3'),
    );
    let mut pane = PaneVt::new(20, 2, 200);
    let wide = "你".as_bytes();
    pane.feed(&wide[..1]);
    pane.feed(&wide[1..]);
    let frame = pane.frame().expect("frame");
    let cell = &frame.rows.iter().find(|row| row.y == 0).unwrap().cells[0];
    let before = pane_buffer(&mut pane, 20, 2);
    pane.feed(b"\r\x1b[2K\x1b[7m \x1b[0m");
    let after = pane_buffer(&mut pane, 20, 2);
    check(
        &mut failures,
        "4.3 跨帧宽字符占两列，退格后反显光标旁的尾格也刷新",
        cell.text == "你" && cell.wide == Wide::Wide
            && before.diff(&after).iter().any(|(x, y, cell)| {
                (*x, *y) == (1, 0) && cell.symbol() == " " && cell.bg == ratatui::style::Color::Reset
            }),
    );

    // 4.4 侧栏、tab bar 与窄窗口
    let wide = render_text(100, 20, &ws);
    check(
        &mut failures,
        "4.4 宽窗口显示两段侧栏与 tab bar",
        wide.contains(" spaces") && wide.contains(" agents") && wide.contains("1"),
    );
    check(
        &mut failures,
        "4.4 侧栏不再绘制旧的 tab 行与缩进标记",
        !wide.contains('▸'),
    );
    let narrow_width = options(true).sidebar_min_width - 1;
    let narrow_layout = chrome::layout(
        ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: narrow_width,
            height: 10,
        },
        options(true),
        );
    check(
        &mut failures,
        "4.4 窄窗口隐藏侧栏但保留当前 tab",
        narrow_layout.mobile_header.height > 0 && narrow_layout.sidebar.is_none(),
    );
    check(
        &mut failures,
        "4.4 窄窗口内容区占满宽度",
        narrow_layout.sidebar.is_none() && narrow_layout.content.width == narrow_width,
    );

    // 2.7 两区段几何、分隔线与矮窗口
    let sidebar_area = ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: 24,
        height: 18,
    };
    let geometry = sidebar::sections(sidebar_area);
    check(
        &mut failures,
        "2.7 高度够时切出两段与一行分隔线",
        geometry.spaces
            == ratatui::layout::Rect {
                x: 0,
                y: 0,
                width: 23,
                height: 9,
            }
            && geometry.divider
                == Some(ratatui::layout::Rect {
                    x: 0,
                    y: 9,
                    width: 23,
                    height: 1,
                })
            && geometry.agents
                == ratatui::layout::Rect {
                    x: 0,
                    y: 9,
                    width: 23,
                    height: 9,
                },
    );
    let short_area = ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: 24,
        height: 5,
    };
    let short_geometry = sidebar::sections(short_area);
    check(
        &mut failures,
        "2.7 矮窗口对半分且不画分隔线",
        short_geometry.divider.is_none()
            && short_geometry.spaces.height == 3
            && short_geometry.agents
                == ratatui::layout::Rect {
                    x: 0,
                    y: 3,
                    width: 23,
                    height: 2,
                },
    );
    let geometry_buffer = render_buffer(100, 20, &ws, 0, &AgentBoard::new());
    let divider_row = row_span(&geometry_buffer, 0, 10, 24);
    check(
        &mut failures,
        "2.7 分隔线整行画 ─",
        divider_row.chars().all(|cell| cell == '─'),
    );

    // 模式条与侧栏可见性
    let viewport = ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: 120,
        height: 40,
    };
    let chrome_layout_bar = chrome::layout(viewport, options(true));
    check(
        &mut failures,
        "内容区高度不因模式条出现而改变",
        chrome_layout_bar.content.height == viewport.height - chrome::TAB_BAR_HEIGHT,
    );
    let bar_rect = chrome_layout_bar.mode_bar.expect("mode bar");
    check(
        &mut failures,
        "模式条落在内容区最后一行并占满内容宽度",
        bar_rect.y == chrome_layout_bar.content.y + chrome_layout_bar.content.height - 1
            && bar_rect.x == chrome_layout_bar.content.x
            && bar_rect.width == chrome_layout_bar.content.width
            && bar_rect.height == 1,
    );

    let mode_text = prefix_bar_sample();
    let mut router = hertc::input::route::Router::new(KeyMap::defaults());
    router.press(crossterm::event::KeyEvent::new(crossterm::event::KeyCode::Char('b'), crossterm::event::KeyModifiers::CONTROL));
    let mode_git = GitBoard::new();
    let (mode_buffer, mode_layout) = render_mode_scene(
        100,
        20,
        &ws,
        0,
        &AgentBoard::new(),
        chrome::GitView {
            board: &mode_git,
            enabled: true,
            now: Instant::now(),
        },
        true,
        &router,
    );
    let default_map = KeyMap::defaults();
    check(
        &mut failures,
        "调整模式的模式条文本",
        chrome::mode_bar_text(Mode::Resize, false, &default_map).as_deref()
            == Some("RESIZE  h/l width  j/k height  esc done"),
    );
    check(
        &mut failures,
        "前缀等待态的模式条带当前前缀键",
        chrome::mode_bar_text(Mode::Normal, true, &default_map)
            .map(|text| text.starts_with("PREFIX") && text.contains("ctrl+b"))
            .unwrap_or(false),
    );
    check(
        &mut failures,
        "普通与锁定模式没有模式条",
        chrome::mode_bar_text(Mode::Normal, false, &default_map).is_none()
            && chrome::mode_bar_text(Mode::Locked, false, &default_map).is_none(),
    );

    let mode_rect = mode_layout.mode_bar.expect("mode bar");
    let content = mode_layout.content;
    let mode_row = row_span(&mode_buffer, mode_rect.x, mode_rect.y, mode_rect.width);
    let rows_above = (content.y..mode_rect.y).all(|y| {
        row_span(&mode_buffer, content.x, y, content.width)
            .chars()
            .all(|ch| ch == '#')
    });
    check(
        &mut failures,
        "模式条只覆盖内容区最后一行，上方各行保持 pane 内容",
        mode_rect.y == content.y + content.height - 1
            && rows_above
            && !mode_row.contains('#')
            && mode_row.contains("PREFIX"),
    );

    let small_rect = ratatui::layout::Rect {
        x: 0,
        y: 1,
        width: 12,
        height: 1,
    };
    let truncated = render_mode_row(20, 3, small_rect, &router);
    let truncated_row = row_span(&truncated, small_rect.x, small_rect.y, small_rect.width);
    let untouched_right = row_span(
        &truncated,
        small_rect.x + small_rect.width,
        small_rect.y,
        20 - small_rect.width,
    );
    check(
        &mut failures,
        "模式条宽度 12 时按行截断且不越过右边界",
        mode_text.chars().count() > small_rect.width as usize
            && truncated_row.chars().count() <= small_rect.width as usize
            && truncated_row.contains("PREFIX")
            && untouched_right == "B".repeat((20 - small_rect.width) as usize),
    );
    check(
        &mut failures,
        "模式条截断不影响相邻行",
        row_span(&truncated, 0, 0, 20) == "A".repeat(20)
            && row_span(&truncated, 0, 2, 20) == "C".repeat(20),
    );

    let hidden_mode = chrome::LayoutOptions {
        collapsed_mode: hertc::config::SidebarCollapsedMode::Hidden,
        ..options(false)
    };
    let full_width = chrome::layout(viewport, hidden_mode);
    check(
        &mut failures,
        "3.5 收起呈现为 hidden 时侧栏让出全部列",
        full_width.sidebar.is_none()
            && full_width.sidebar_collapsed
            && full_width.content.x == viewport.x
            && full_width.content.width == viewport.width,
    );
    let width_40 = ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: 40,
        height: 10,
    };
    let hidden_at_40 = chrome::layout(width_40, hidden_mode);
    check(
        &mut failures,
        "3.5 宽度 40 且收起为 hidden 时内容区占满",
        hidden_at_40.sidebar.is_none() && hidden_at_40.content.width == 40,
    );
    let compact = chrome::layout(viewport, options(false));
    check(
        &mut failures,
        "3.5 compact sidebar 保留编号、状态和分界共四列",
        compact
            .sidebar
            .is_some_and(|rect| rect.width == chrome::COLLAPSED_SIDEBAR_WIDTH)
            && compact.sidebar_collapsed
            && compact.content.x == viewport.x + chrome::COLLAPSED_SIDEBAR_WIDTH
            && compact.content.width == viewport.width - chrome::COLLAPSED_SIDEBAR_WIDTH,
    );
    let narrow_terminal = chrome::layout(
        ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: options(true).sidebar_min_width - 1,
            height: 10,
        },
        options(true),
    );
    check(
        &mut failures,
        "3.4 终端宽度低于 sidebar_min_width 时不占内容区列",
        narrow_terminal.sidebar.is_none() && !narrow_terminal.sidebar_collapsed,
    );
    for width in [26u16, 18, 36] {
        let sized = chrome::layout(
            viewport,
            chrome::LayoutOptions {
                sidebar_width: width,
                ..options(true)
            },
        );
        let sidebar = sized.sidebar.expect("sidebar");
        check(
            &mut failures,
            &format!("3.4 侧栏宽度 {width} 时按该宽度切分"),
            sidebar.width == width
                && sized.content.x == viewport.x + width
                && sized.content.width == viewport.width - width,
        );
    }
    let single_tab = chrome::layout(
        viewport,
        chrome::LayoutOptions {
            tab_count: 1,
            hide_tab_bar_when_single_tab: true,
            ..options(true)
        },
    );
    let multi_tab = chrome::layout(
        viewport,
        chrome::LayoutOptions {
            tab_count: 2,
            hide_tab_bar_when_single_tab: true,
            ..options(true)
        },
    );
    check(
        &mut failures,
        "3.6 单 tab 隐藏 tab bar 后内容区高度加 1，多 tab 恢复",
        single_tab.tabs.height == 0
            && multi_tab.tabs.height == chrome::TAB_BAR_HEIGHT
            && single_tab.content.height == multi_tab.content.height + 1,
    );
    let below_threshold = chrome::layout(
        ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: narrow_width,
            height: 10,
        },
        options(true),
        );
    check(
        &mut failures,
        "宽度低于 sidebar_min_width 时侧栏收起",
        below_threshold.sidebar.is_none() && below_threshold.content.width == narrow_width,
    );
    let tiny_area = ratatui::layout::Rect {
        x: 3,
        y: 2,
        width: 50,
        height: 3,
    };
    let tiny_layout = chrome::layout(tiny_area, options(true));
    let tiny_rects = chrome_rects(&tiny_layout);
    check(
        &mut failures,
        "高度 3 行时各矩形都不越界",
        tiny_rects.iter().all(|rect| {
            rect.x >= tiny_area.x
                && rect.y >= tiny_area.y
                && rect.x.saturating_add(rect.width) <= tiny_area.x + tiny_area.width
                && rect.y.saturating_add(rect.height) <= tiny_area.y + tiny_area.height
        }),
    );

    // 4.5 主题
    let default = theme::Palette::default();
    check(
        &mut failures,
        "4.5 缺省主题为 catppuccin",
        default == theme::Palette::from_name("catppuccin").expect("catppuccin"),
    );
    check(
        &mut failures,
        "4.5 18 个内置主题都能构造且互不相同",
        theme::THEME_NAMES.iter().all(|name| {
            theme::Palette::from_name(name)
                .is_some_and(|palette| *name == "catppuccin" || palette != default)
        }),
    );
    check(
        &mut failures,
        "4.5 主题名别名归一化",
        theme::canonical_name("Latte") == Some("catppuccin-latte")
            && theme::canonical_name("gruvbox_dark") == Some("gruvbox")
            && theme::canonical_name("rosepine dawn") == Some("rose-pine-dawn")
            && theme::canonical_name("no-such-theme").is_none(),
    );
    check(
        &mut failures,
        "4.5 颜色格式：hex、短 hex、rgb() 与 reset 别名",
        theme::parse_color("#112233") == Some(Color::Rgb(0x11, 0x22, 0x33))
            && theme::parse_color("#123") == Some(Color::Rgb(0x11, 0x22, 0x33))
            && theme::parse_color("rgb(1, 2, 3)") == Some(Color::Rgb(1, 2, 3))
            && theme::parse_color("transparent") == Some(Color::Reset)
            && theme::parse_color("notacolor").is_none(),
    );
    let mut custom = hertc::config::theme::CustomThemeColors::default();
    custom.accent = theme::parse_color("#010203");
    let overridden = default.clone().with_overrides(&custom);
    check(
        &mut failures,
        "4.5 [theme.custom] 只覆盖写出的键",
        overridden.accent == Color::Rgb(0x01, 0x02, 0x03)
            && overridden.text == default.text
            && overridden.panel_bg == default.panel_bg,
    );
    let mut unknown = hertc::config::theme::ThemeConfig::default();
    unknown.name = Some("no-such-theme".to_string());
    let (fallback, diagnostics) = theme::resolve(&unknown);
    check(
        &mut failures,
        "4.5 未知主题名报该键并回落到 catppuccin",
        fallback == default
            && diagnostics
                .iter()
                .any(|diag| diag.key == "theme.name" && diag.message.contains("no-such-theme")),
    );
    let mut auto = hertc::config::theme::ThemeConfig::default();
    auto.auto_switch = true;
    auto.dark_name = Some("nord".to_string());
    let (selected, diagnostics) = theme::resolve(&auto);
    check(
        &mut failures,
        "4.5 明暗未知时 auto_switch 采用 dark_name",
        selected == theme::Palette::from_name("nord").expect("nord") && diagnostics.is_empty(),
    );

    // 4.5 三个主题在 76x22 与 100x12 下的逐格取色
    for (name, label) in [
        ("catppuccin", "深色"),
        ("catppuccin-latte", "浅色"),
        ("terminal", "ANSI"),
    ] {
        let palette = theme::Palette::from_name(name).expect(name);
        let themed_ws = Workspace::with_terminal("t1");
        let themed_space = themed_ws.spaces[0].id.clone();
        let themed_tab = themed_ws.space(&themed_space).unwrap().tabs[0].id.clone();
        let themed_pane = themed_ws
            .tab(&themed_space, &themed_tab)
            .unwrap()
            .focus
            .clone();
        let mut themed_board = AgentBoard::new();
        themed_board.update(
            &themed_pane,
            Some(Agent::Claude),
            AgentState::Blocked,
            Instant::now(),
        );
        for (width, height) in [(76u16, 22u16), (100u16, 12u16)] {
            let buffer =
                render_buffer_with_palette(width, height, &themed_ws, 0, &themed_board, &palette);
            // spaces 标题前的空格使用 sidebar 底色，短视口中也不会落进 agent 行。
            let sidebar_bg = buffer.cell((0, 0)).map(|cell| cell.bg);
            // 焦点 space 的行组在 space 区首行（标题两行之后）
            let active_row_bg = buffer.cell((1, 2)).map(|cell| cell.bg);
            let tab_bg = buffer.cell((width - 1, 0)).map(|cell| cell.bg);
            check(
                &mut failures,
                &format!("4.5 {label}主题 {width}x{height} 侧栏、焦点行与 tab bar 取色"),
                sidebar_bg == Some(palette.sidebar_bg)
                    && active_row_bg == Some(palette.active_row_bg)
                    && tab_bg == Some(palette.panel_bg),
            );
            check(
                &mut failures,
                &format!("4.5 {label}主题 {width}x{height} 状态标记取 red"),
                color_of(&buffer, width, height, "● 1") == Some(palette.red)
                    || color_of(&buffer, width, height, "●") == Some(palette.red),
            );
        }
    }

    // agent 4.2 侧栏两段：space 行聚合状态，agent 行显示 agent 名
    let now = Instant::now();
    let default_theme = theme::Palette::default();
    let mut agent_ws = Workspace::with_terminal("t1");
    let agent_space = agent_ws.spaces[0].id.clone();
    let agent_tab = agent_ws.space(&agent_space).unwrap().tabs[0].id.clone();
    let claude_pane = agent_ws
        .tab(&agent_space, &agent_tab)
        .unwrap()
        .focus
        .clone();
    let shell_pane = agent_ws
        .split(&agent_space, &agent_tab, Dir::H, "t2")
        .expect("split");
    let mut board = AgentBoard::new();
    board.update(&claude_pane, Some(Agent::Claude), AgentState::Blocked, now);
    board.update(&shell_pane, None, AgentState::Unknown, now);
    let buffer = render_buffer(100, 20, &agent_ws, 0, &board);
    let text = buffer_text(&buffer, 100, 20);
    check(
        &mut failures,
        "agent 4.2 侧栏 space 行聚合状态标记，agent 行显示 agent 名",
        text.matches("● 1").count() == 2 && !text.contains("● 1 · 1") && text.contains("claude"),
    );
    check(
        &mut failures,
        "agent 4.2 等人标记取主题的 agent_blocked 颜色",
        color_of(&buffer, 100, 20, "● 1") == Some(default_theme.red),
    );
    let agent_sidebar = chrome::layout(
        ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 20,
        },
        options(true),
    )
    .sidebar
    .expect("sidebar");
    let agent_sections = sidebar::sections(agent_sidebar);
    let shell_row = row_span(
        &buffer,
        agent_sections.agents.x,
        agent_sections.agents.y + 2,
        agent_sections.agents.width,
    );
    check(
        &mut failures,
        "agent 4.2 未识别 agent 不进 agent 区",
        shell_row.trim().is_empty() && !text.contains(&shell_pane),
    );
    let narrow_buffer = render_buffer(narrow_width, 10, &agent_ws, 0, &board);
    let narrow_text = buffer_text(&narrow_buffer, narrow_width, 10);
    check(
        &mut failures,
        "agent 4.2 窄终端隐藏侧栏时不出现 agent 行",
        !narrow_text.contains("claude") && !narrow_text.contains("1 · 1"),
    );

    // 2.7 workspace 名称、agent token 与聚焦行底色分别取样。
    let mut focus_ws = Workspace::with_terminal("f1");
    focus_ws.spaces[0].label = "focus-space".to_string();
    let focus_space = focus_ws.spaces[0].id.clone();
    let focus_tab = focus_ws.spaces[0].tabs[0].id.clone();
    let first_pane = focus_ws.spaces[0].tabs[0].focus.clone();
    let second_pane = focus_ws
        .split(&focus_space, &focus_tab, Dir::H, "f2")
        .expect("split");
    let mut focus_board = AgentBoard::new();
    focus_board.update(&first_pane, Some(Agent::Claude), AgentState::Working, now);
    focus_board.update(&second_pane, Some(Agent::Codex), AgentState::Working, now);
    let focus_buffer = render_buffer(100, 20, &focus_ws, 0, &focus_board);
    let focus_text = buffer_text(&focus_buffer, 100, 20);
    let focus_space_style = style_of(&focus_buffer, 100, 20, "focus-space").expect("space style");
    let first_agent_style = style_of(&focus_buffer, 100, 20, "claude").expect("claude style");
    let second_agent_style = style_of(&focus_buffer, 100, 20, "codex").expect("codex style");
    check(
        &mut failures,
        "2.7 当前 space 的行组加粗",
        focus_space_style
            .add_modifier
            .contains(ratatui::style::Modifier::BOLD),
    );
    check(
        &mut failures,
        "2.7 聚焦 pane 的 agent 使用活动行底色，两行的 agent token 均使用次要文字样式",
        second_agent_style.bg == Some(default_theme.active_row_bg)
            && first_agent_style.bg == Some(default_theme.sidebar_bg)
            && [first_agent_style, second_agent_style].iter().all(|style| {
                style.fg == Some(default_theme.overlay0)
                    && !style.add_modifier.contains(ratatui::style::Modifier::BOLD)
            }),
    );
    check(
        &mut failures,
        "2.7 grouped 宽布局侧栏展示两行分组头（含状态汇总与折叠符）及树线紧凑子项",
        focus_text.contains("focus-space")
            && focus_text.contains("2 working")
            && focus_text.contains('▾')
            && focus_text.contains("├─")
            && focus_text.contains("└─"),
    );

    // 4.3 tab bar：标签居中、焦点 tab 反色、右侧新建按钮、标签不含状态标记与 git
    let mut tab_ws = Workspace::with_terminal("t1");
    let tab_space = tab_ws.spaces[0].id.clone();
    let first_tab = tab_ws.space(&tab_space).unwrap().tabs[0].id.clone();
    let idle_pane = tab_ws.tab(&tab_space, &first_tab).unwrap().focus.clone();
    let (_, blocked_pane) = tab_ws.new_tab(&tab_space, "2", "t2").expect("new tab");
    let mut tab_board = AgentBoard::new();
    tab_board.update(&idle_pane, Some(Agent::Claude), AgentState::Idle, now);
    tab_board.observe_focus(&idle_pane);
    tab_board.update(&blocked_pane, Some(Agent::Codex), AgentState::Blocked, now);
    let tab_buffer = render_buffer(100, 20, &tab_ws, 0, &tab_board);
    let tab_text = buffer_text(&tab_buffer, 100, 20);
    let focus_style = style_of(&tab_buffer, 100, 20, "1");
    check(
        &mut failures,
        "4.3 焦点 tab 用 accent 反色块",
        focus_style.map(|style| style.bg) == Some(Some(default_theme.accent))
            && focus_style.map(|style| style.fg) == Some(Some(default_theme.accent_foreground())),
    );
    check(
        &mut failures,
        "4.3 tab 标签不带状态标记，agent 状态只在侧栏",
        !tab_text.contains("1!") && !tab_text.contains("2!") && !tab_text.contains("1*"),
    );
    check(
        &mut failures,
        "4.3 tab 条末尾有新建按钮",
        row_text(&tab_buffer, 100, 0).contains(" + "),
    );
    let blocked_buffer = render_buffer(100, 20, &tab_ws, 1, &tab_board);
    check(
        &mut failures,
        "4.3 切到第二个 tab 后焦点反色跟着走",
        style_of(&blocked_buffer, 100, 20, "2").map(|style| style.bg)
            == Some(Some(default_theme.accent)),
    );

    // git 5.x：分支与领先/落后只出现在侧栏 space 行，不进 tab 条
    let git_now = Instant::now();
    let mut single_ws = Workspace::with_terminal("t1");
    let single_space = single_ws.spaces[0].id.clone();
    let single_tab = single_ws.space(&single_space).unwrap().tabs[0].id.clone();
    let single_pane = single_ws
        .tab(&single_space, &single_tab)
        .unwrap()
        .focus
        .clone();
    let second_pane = single_ws
        .split(&single_space, &single_tab, Dir::H, "t2")
        .expect("split");
    let repo_facts = RepoFacts {
        repo_root: "/repo".to_string(),
        common_dir: "/repo/.git".into(),
        git_dir: "/repo/.git".into(),
        branch: Some("main".to_string()),
        short_sha: Some("abc1234".to_string()),
        ahead: Some(2),
        behind: Some(1),
    };
    let mut same_repo = GitBoard::new();
    same_repo.set_place(
        &single_pane,
        Some(PanePlace {
            cwd: "/repo".to_string(),
            machine: None,
        }),
    );
    same_repo.set_place(
        &second_pane,
        Some(PanePlace {
            cwd: "/repo".to_string(),
            machine: None,
        }),
    );
    same_repo.request_now(&single_pane, git_now);
    let request = same_repo.next(git_now).expect("probe");
    same_repo.finish(&request, Ok(repo_facts.clone()));
    let same_buffer = render_buffer_git(
        100,
        20,
        &single_ws,
        0,
        &AgentBoard::new(),
        chrome::GitView {
            board: &same_repo,
            enabled: true,
            now: git_now,
        },
    );
    let same_row = row_text(&same_buffer, 100, 0);
    check(
        &mut failures,
        "git 5.1 tab 条不带分支与领先/落后",
        same_row.contains("1") && !same_row.contains("main") && !same_row.contains('↑'),
    );
    check(
        &mut failures,
        "git 5.1 分支与领先/落后出现在侧栏 space 行",
        squeezed(&buffer_text(&same_buffer, 100, 20)).contains("main↑2↓1"),
    );

    let mut cross_repo = GitBoard::new();
    cross_repo.set_place(
        &single_pane,
        Some(PanePlace {
            cwd: "/alpha/src".to_string(),
            machine: None,
        }),
    );
    cross_repo.set_place(
        &second_pane,
        Some(PanePlace {
            cwd: "/beta".to_string(),
            machine: None,
        }),
    );
    cross_repo.request_now(&single_pane, git_now);
    let request = cross_repo.next(git_now).expect("probe");
    cross_repo.finish(
        &request,
        Ok(RepoFacts {
            repo_root: "/alpha".to_string(),
        common_dir: "/alpha/.git".into(),
        git_dir: "/alpha/.git".into(),
            branch: Some("main".to_string()),
            short_sha: Some("aaa1111".to_string()),
            ahead: Some(2),
            behind: Some(1),
        }),
    );
    cross_repo.request_now(&second_pane, git_now);
    let request = cross_repo.next(git_now).expect("probe");
    cross_repo.finish(
        &request,
        Ok(RepoFacts {
            repo_root: "/beta".to_string(),
        common_dir: "/beta/.git".into(),
        git_dir: "/beta/.git".into(),
            branch: Some("dev".to_string()),
            short_sha: Some("bbb2222".to_string()),
            ahead: Some(0),
            behind: Some(0),
        }),
    );
    let cross_buffer = render_buffer_git(
        100,
        20,
        &single_ws,
        0,
        &AgentBoard::new(),
        chrome::GitView {
            board: &cross_repo,
            enabled: true,
            now: git_now,
        },
    );
    let cross_text = squeezed(&buffer_text(&cross_buffer, 100, 20));
    check(
        &mut failures,
        "git 5.1 跨仓库的 space 不显示分支",
        !cross_text.contains("main") && !cross_text.contains("dev"),
    );

    let disabled_buffer = render_buffer_git(
        100,
        20,
        &single_ws,
        0,
        &AgentBoard::new(),
        chrome::GitView {
            board: &same_repo,
            enabled: false,
            now: git_now,
        },
    );
    let disabled_text = buffer_text(&disabled_buffer, 100, 20);
    check(
        &mut failures,
        "git 5.2 enabled=false 时侧栏与 tab 条都不出现 git 文本",
        !disabled_text.contains("main") && !disabled_text.contains('↑'),
    );

    let mut detached = GitBoard::new();
    detached.set_place(
        &single_pane,
        Some(PanePlace {
            cwd: "/repo".to_string(),
            machine: None,
        }),
    );
    detached.set_place(
        &second_pane,
        Some(PanePlace {
            cwd: "/repo".to_string(),
            machine: None,
        }),
    );
    detached.request_now(&single_pane, git_now);
    let request = detached.next(git_now).expect("probe");
    detached.finish(
        &request,
        Ok(RepoFacts {
            repo_root: "/repo".to_string(),
        common_dir: "/repo/.git".into(),
        git_dir: "/repo/.git".into(),
            branch: None,
            short_sha: Some("deadbee".to_string()),
            ahead: Some(2),
            behind: Some(0),
        }),
    );
    let detached_buffer = render_buffer_git(
        100,
        20,
        &single_ws,
        0,
        &AgentBoard::new(),
        chrome::GitView {
            board: &detached,
            enabled: true,
            now: git_now,
        },
    );
    check(
        &mut failures,
        "git 5.1 detached 在侧栏显示短 sha，计数为 0 的一侧不出现箭头",
        squeezed(&buffer_text(&detached_buffer, 100, 20)).contains("deadbee↑2"),
    );

    // git 5.3 tab 条宽度：标签完整时不被分支挤压，放不下时只缩标签
    let mut clip_ws = Workspace::with_terminal("t1");
    let clip_space = clip_ws.spaces[0].id.clone();
    clip_ws.space_mut(&clip_space).unwrap().tabs[0].label = "AAAA".to_string();
    clip_ws.new_tab(&clip_space, "BBBB", "t2").expect("tab");
    clip_ws.new_tab(&clip_space, "CCCC", "t3").expect("tab");
    let full_clip_buffer = render_buffer(120, 20, &clip_ws, 0, &AgentBoard::new());
    let full_row = row_text(&full_clip_buffer, 120, 0);
    check(
        &mut failures,
        "git 5.3 宽窗口 tab 标签完整且居中留白",
        full_row.contains(" AAAA ") && full_row.contains(" BBBB ") && full_row.contains(" CCCC "),
    );
    let narrow_clip_buffer = render_buffer_wide_tab_bar(54, 20, &clip_ws, 0, &AgentBoard::new());
    let narrow_row = row_text(&narrow_clip_buffer, 54, 0);
    check(
        &mut failures,
        "git 5.3 放不下时按右沿裁切，前面的标签完整",
        narrow_row.contains("AAAA") && !narrow_row.contains("CCCC"),
    );
    let overflow_buffer = render_buffer_wide_tab_bar(17, 20, &clip_ws, 0, &AgentBoard::new());
    let overflow_row = row_text(&overflow_buffer, 17, 0);
    check(
        &mut failures,
        "git 5.3 溢出且够宽时出现滚动按钮，两端标记省略",
        overflow_row.contains(" < ") && overflow_row.contains(" > ") && overflow_row.contains('…'),
    );

    // 3.5 浮层落屏：框内清底，框外在原样式上增加 DIM。
    let overlay_source = Source {
        repo_key: "/repo/.git".to_string(),
        repo_root: "/repo".to_string(),
        repo_name: "repo".to_string(),
        machine: None,
    };
    let mut overlay = open_create(&overlay_source, "~/worktrees");
    let canvas_width = 40;
    let canvas_height = 20;
    let snapshot = base_frame(canvas_width, canvas_height);
    let content = Rect {
        x: 2,
        y: 1,
        w: 34,
        h: 16,
    };
    let mut framed = snapshot.clone();
    let overlay_hits = overlay_render::draw(
        &mut framed,
        &mut overlay,
        content,
        &KeyMap::defaults(),
        &theme::Palette::default(),
    );
    check(
        &mut failures,
        "4.3 浮层的遮挡矩形与绘制使用同一计算",
        overlay_render::area(&overlay, content, &KeyMap::defaults()) == overlay_hits.popup,
    );

    let top_left = find_symbol(&framed, content, "┌");
    let top_right = find_symbol(&framed, content, "┐");
    let bottom_left = find_symbol(&framed, content, "└");
    let bottom_right = find_symbol(&framed, content, "┘");
    check(
        &mut failures,
        "3.5 浮层四角齐全",
        matches!(
            (top_left, top_right, bottom_left, bottom_right),
            (Some(_), Some(_), Some(_), Some(_))
        ),
    );

    check(
        &mut failures,
        "4.3 浮层四角落在遮挡矩形边界上",
        top_left == Some((overlay_hits.popup.x, overlay_hits.popup.y))
            && top_right
                == Some((
                overlay_hits.popup.x + overlay_hits.popup.w - 1,
                overlay_hits.popup.y,
            ))
            && bottom_left
                == Some((
                overlay_hits.popup.x,
                overlay_hits.popup.y + overlay_hits.popup.h - 1,
            ))
            && bottom_right
                == Some((
                overlay_hits.popup.x + overlay_hits.popup.w - 1,
                overlay_hits.popup.y + overlay_hits.popup.h - 1,
            )),
    );

    if let (Some(tl), Some(tr), Some(bl), Some(br)) =
        (top_left, top_right, bottom_left, bottom_right)
    {
        check(
            &mut failures,
            "3.5 浮层框完全落在 content 内",
            tl.0 >= content.x
                && tl.1 >= content.y
                && tr.0 < content.x + content.w
                && br.1 < content.y + content.h,
        );
        check(
            &mut failures,
            "3.5 浮层框线位置正确",
            tl.1 == tr.1
                && bl.1 == br.1
                && tl.0 == bl.0
                && tr.0 == br.0
                && tl.0 < tr.0
                && tl.1 < bl.1,
        );

        let title_text: String = (tl.0..=tr.0)
            .filter_map(|x| framed.cell((x, tl.1 + 1)).map(|cell| cell.symbol().to_string()))
            .collect();
        check(
            &mut failures,
            "3.5 worktree 标题放在框内首行",
            squeezed(&title_text).contains(&squeezed(&overlay.title())),
        );

        let bottom_ok = (tl.0..=tr.0).all(|x| {
            matches!(
                framed.cell((x, br.1)).map(|cell| cell.symbol()),
                Some("└") | Some("─") | Some("┘")
            )
        }) && framed.cell((tl.0, br.1)).map(|cell| cell.symbol()) == Some("└")
            && framed.cell((tr.0, br.1)).map(|cell| cell.symbol()) == Some("┘");
        let sides_ok = (tl.1 + 1..br.1).all(|y| {
            framed.cell((tl.0, y)).map(|cell| cell.symbol()) == Some("│")
                && framed.cell((tr.0, y)).map(|cell| cell.symbol()) == Some("│")
        });
        check(&mut failures, "3.5 边框字符正确", bottom_ok && sides_ok);

        let mut outside_dimmed = true;
        let mut inside_changed = false;
        for y in 0..canvas_height {
            for x in 0..canvas_width {
                let inside = x >= tl.0 && x <= tr.0 && y >= tl.1 && y <= br.1;
                if inside {
                    inside_changed |= framed.cell((x, y)) != snapshot.cell((x, y));
                } else {
                    let mut expected = snapshot[(x, y)].clone();
                    expected.modifier.insert(ratatui::style::Modifier::DIM);
                    outside_dimmed &= framed[(x, y)] == expected;
                }
            }
        }
        check(&mut failures, "3.5 框外逐格保留字符与原样式并增加 DIM", outside_dimmed);
        check(&mut failures, "3.5 框内清底并绘制内容", inside_changed);
    } else {
        for what in [
            "3.5 浮层框完全落在 content 内",
            "3.5 浮层框线位置正确",
            "3.5 worktree 标题放在框内首行",
            "3.5 边框字符正确",
            "3.5 框外逐格保留字符与原样式并增加 DIM",
            "3.5 框内清底并绘制内容",
        ] {
            check(&mut failures, what, false);
        }
    }

    let reopened = base_frame(canvas_width, canvas_height);
    check(
        &mut failures,
        "3.5 关闭后与最初快照逐格相同",
        reopened == snapshot,
    );

    // 3.5 滚动条几何
    {
        use hertc::render::scrollbar::{
            Metrics, grab_offset, offset_from_drag_row, offset_from_row, thumb,
        };

        let track = Rect {
            x: 5,
            y: 2,
            w: 1,
            h: 15,
        };
        let no_scroll = Metrics {
            offset: 0,
            max_offset: 0,
            viewport_rows: 5,
        };
        check(
            &mut failures,
            "3.5 无滚动时不画滚动条",
            thumb(track, no_scroll).is_none(),
        );
        let zero_height = Rect {
            x: 5,
            y: 2,
            w: 1,
            h: 0,
        };
        let scrolled = Metrics {
            offset: 0,
            max_offset: 10,
            viewport_rows: 5,
        };
        check(
            &mut failures,
            "3.5 轨道高度为 0 时不画滚动条",
            thumb(zero_height, scrolled).is_none(),
        );

        let top = thumb(track, scrolled).expect("thumb");
        check(
            &mut failures,
            "3.5 slider 在顶部贴住轨道顶边",
            top.x == track.x && top.y == track.y && top.w == 1 && top.h == 5,
        );
        let at_bottom = Metrics {
            offset: 10,
            ..scrolled
        };
        let bottom = thumb(track, at_bottom).expect("thumb");
        check(
            &mut failures,
            "3.5 slider 在底部贴住轨道底边",
            bottom.y + bottom.h == track.y + track.h && bottom.h == top.h,
        );

        let click_track = Rect {
            x: 0,
            y: 0,
            w: 1,
            h: 15,
        };
        check(
            &mut failures,
            "3.5 点击轨道顶部映射到 offset 0",
            offset_from_row(click_track, scrolled, 0) == 0,
        );
        check(
            &mut failures,
            "3.5 点击轨道中部按滑块中心映射",
            offset_from_row(click_track, scrolled, 7) == 5,
        );
        check(
            &mut failures,
            "3.5 点击轨道底部夹到 max_offset",
            offset_from_row(click_track, scrolled, 14) == 10,
        );
        check(
            &mut failures,
            "3.5 点击越出轨道先夹到轨道范围",
            offset_from_row(click_track, scrolled, 100) == 10,
        );

        let grab = grab_offset(click_track, scrolled, 2);
        check(&mut failures, "3.5 滑块内的行返回抓取偏移", grab == Some(2));
        check(
            &mut failures,
            "3.5 滑块外的行没有抓取偏移",
            grab_offset(click_track, scrolled, 5).is_none(),
        );
        let grab = grab.expect("grab");
        check(
            &mut failures,
            "3.5 拖动保持抓取点并映射到 offset",
            offset_from_drag_row(click_track, scrolled, 7, grab) == 5,
        );
        check(
            &mut failures,
            "3.5 拖到底部夹到 max_offset",
            offset_from_drag_row(click_track, scrolled, 14, grab) == 10,
        );
        check(
            &mut failures,
            "3.5 拖回顶部夹到 offset 0",
            offset_from_drag_row(click_track, scrolled, 0, grab) == 0,
        );

        let one_row = Rect {
            x: 0,
            y: 3,
            w: 1,
            h: 1,
        };
        let one_thumb = thumb(one_row, scrolled).expect("thumb");
        check(
            &mut failures,
            "3.5 高度为 1 的轨道滑块占满该行",
            one_thumb.y == 3
                && one_thumb.h == 1
                && offset_from_row(one_row, scrolled, 3) == 0
                && offset_from_drag_row(one_row, scrolled, 3, 0) == 0
                && grab_offset(one_row, scrolled, 3) == Some(0),
        );

        let tall_viewport = Metrics {
            offset: 0,
            max_offset: 2,
            viewport_rows: 100,
        };
        let full = thumb(track, tall_viewport).expect("thumb");
        check(
            &mut failures,
            "3.5 viewport_rows 大于内容时 slider 占满轨道",
            full.y == track.y
                && full.h == track.h
                && offset_from_row(track, tall_viewport, 10) == 0,
        );
    }

    // 3.6 / 3.7 help 浮层的绘制、滚动与命中
    {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use hertc::overlay::overlay::Overlay;

        let map = KeyMap::defaults();
        let content = Rect {
            x: 0,
            y: 0,
            w: 90,
            h: 28,
        };
        let empty = || {
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, content.w, content.h))
        };
        let rows = |buf: &ratatui::buffer::Buffer| -> Vec<String> {
            (0..content.h)
                .map(|y| {
                    (0..content.w)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<Vec<&str>>()
                        .join("")
                })
                .collect()
        };

        let mut help = Overlay::help();
        let mut buf = empty();
        let hits = overlay_render::draw(
            &mut buf,
            &mut help,
            content,
            &map,
            &theme::Palette::default(),
        );
        check(
            &mut failures,
            "4.3 help 浮层的遮挡矩形与绘制一致",
            overlay_render::area(&help, content, &KeyMap::defaults()) == hits.popup,
        );
        let text = rows(&buf);
        check(
            &mut failures,
            "3.6 help 浮层固定 76x22 居中",
            hits.popup
                == Rect {
                    x: 7,
                    y: 3,
                    w: 76,
                    h: 22,
                },
        );
        check(
            &mut failures,
            "3.6 标题与关闭按钮位于内框首行",
            text[4].contains("keybinds") && text[4].contains("esc close"),
        );
        check(
            &mut failures,
            "3.6 未搜索时显示过滤提示",
            text[5].contains("press / to filter"),
        );
        check(
            &mut failures,
            "3.6 正文按分组标题开始",
            text[7].contains("global") && text.iter().any(|row| row.contains("navigation")),
        );
        check(
            &mut failures,
            "3.6 内容超出时正文右侧出现滚动条",
            hits.scrollbar.is_some()
                && text[3..25]
                    .iter()
                    .filter(|row| matches!(row.chars().nth(81), Some('▐' | '▕')))
                    .count()
                    == 15,
        );
        check(
            &mut failures,
            "3.7 命中区域分派",
            hits.hit(70, 4) == overlay_render::OverlayHit::Cancel
                && hits.hit(81, 8) == overlay_render::OverlayHit::Scrollbar
                && hits.hit(20, 10) == overlay_render::OverlayHit::Body
                && hits.hit(0, 0) == overlay_render::OverlayHit::Outside,
        );

        let pagedown = KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE);
        for _ in 0..40 {
            help.handle_key(pagedown);
        }
        let mut buf = empty();
        let hits = overlay_render::draw(
            &mut buf,
            &mut help,
            content,
            &map,
            &theme::Palette::default(),
        );
        let (track, metrics) = hits.scrollbar.expect("滚动条");
        let text = rows(&buf);
        check(
            &mut failures,
            "3.7 拖动滚动条按行映射滚动位置",
            scrollbar::offset_from_drag_row(track, metrics, track.y, 0) == 0
                && scrollbar::offset_from_drag_row(track, metrics, track.y + track.h - 1, 0)
                    == metrics.max_offset
                && scrollbar::offset_from_row(track, metrics, track.y + track.h - 1)
                    == metrics.max_offset,
        );
        check(
            &mut failures,
            "3.6 pagedown 到顶后停在最大滚动",
            metrics.max_offset > 0
                && metrics.offset == metrics.max_offset
                && help.help_scroll() == metrics.max_offset,
        );
        check(
            &mut failures,
            "3.6 滚到底后末条目后有一行组间留白",
            text[20].contains("last pane") && !text[21].contains("last pane"),
        );

        help.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for character in "pane".chars() {
            help.handle_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        let mut buf = empty();
        let hits = overlay_render::draw(
            &mut buf,
            &mut help,
            content,
            &map,
            &theme::Palette::default(),
        );
        let text = rows(&buf);
        check(
            &mut failures,
            "3.6 搜索态显示查询、光标与 back 按钮",
            text[5].contains("/ pane") && hits.editor_cursor == Some((15, 5)) && text[4].contains("esc back"),
        );
        check(
            &mut failures,
            "3.6 过滤后只剩命中分组",
            !text.iter().any(|row| row.contains("workspaces / tabs"))
                && text.iter().any(|row| row.contains("zoom pane")),
        );
        check(
            &mut failures,
            "3.7 搜索态下按钮仍可命中",
            hits.cancel.w > 0
                && hits.hit(hits.cancel.x + 1, hits.cancel.y) == overlay_render::OverlayHit::Cancel,
        );

        for character in "zzz".chars() {
            help.handle_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        let mut buf = empty();
        let hits = overlay_render::draw(
            &mut buf,
            &mut help,
            content,
            &map,
            &theme::Palette::default(),
        );
        let text = rows(&buf);
        check(
            &mut failures,
            "3.6 无匹配时显示空结果提示",
            text[7].contains("no matching keybinds") && hits.scrollbar.is_none(),
        );

        let narrow = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 14,
        };
        let mut narrow_buf =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, narrow.w, narrow.h));
        let mut help = Overlay::help();
        let hits = overlay_render::draw(
            &mut narrow_buf,
            &mut help,
            narrow,
            &map,
            &theme::Palette::default(),
        );
        check(
            &mut failures,
            "3.6 窄终端收缩到内容区且仍可操作",
            hits.popup == Rect { x: 2, y: 1, w: 36, h: 12 } && hits.cancel.w > 0,
        );
    }

    // 4.5 关闭确认框的绘制与命中
    {
        use hertc::overlay::overlay::Overlay;
        use hertc::workspace::close::CloseRequest;
        use hertc::workspace::ops::Target;

        let content = Rect {
            x: 0,
            y: 0,
            w: 90,
            h: 28,
        };
        let empty = || {
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, content.w, content.h))
        };
        let rows = |buf: &ratatui::buffer::Buffer, h: u16, w: u16| -> Vec<String> {
            (0..h)
                .map(|y| {
                    (0..w)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<Vec<&str>>()
                        .join("")
                })
                .collect()
        };

        let mut workspace = Workspace::with_terminal("t1");
        let space = workspace.spaces[0].id.clone();
        let tab = workspace.spaces[0].tabs[0].id.clone();
        workspace.split(&space, &tab, Dir::H, "t2").unwrap();
        workspace.split(&space, &tab, Dir::V, "t3").unwrap();
        let request = CloseRequest::from_workspace(&workspace, Target::Space(space.clone())).unwrap();
        let mut confirm = Overlay::confirm_close(request, "herdr");
        let mut buf = empty();
        let hits = overlay_render::draw(
            &mut buf,
            &mut confirm,
            content,
            &KeyMap::defaults(),
            &theme::Palette::default(),
        );
        let text = rows(&buf, content.h, content.w);
        check(
            &mut failures,
            "4.3 关闭确认框的遮挡矩形与绘制一致",
            overlay_render::area(&confirm, content, &KeyMap::defaults()) == hits.popup,
        );
        check(
            &mut failures,
            "4.5 关闭确认框固定 64x6 居中",
            hits.popup
                == Rect {
                    x: 13,
                    y: 11,
                    w: 64,
                    h: 6,
                },
        );
        check(
            &mut failures,
            "4.5 标题和正文位于框内前两行",
            text[11].contains("─") && text[12].contains(" Close workspace?")
                && text[13].contains(" herdr — 3 panes"),
        );
        check(
            &mut failures,
            "4.5 确认与取消按钮居中且可见",
            hits.confirm == Rect { x: 31, y: 15, w: 13, h: 1 }
                && hits.cancel == Rect { x: 46, y: 15, w: 12, h: 1 }
                && text[15].contains("↵ confirm") && text[15].contains("esc cancel"),
        );
        check(
            &mut failures,
            "4.5 按钮与框体命中分类",
            hits.hit(hits.confirm.x + 1, hits.confirm.y) == overlay_render::OverlayHit::Confirm
                && hits.hit(hits.cancel.x + 1, hits.cancel.y) == overlay_render::OverlayHit::Cancel
                && hits.hit(20, 12) == overlay_render::OverlayHit::Body
                && hits.hit(0, 0) == overlay_render::OverlayHit::Outside
                && hits.scrollbar.is_none(),
        );

        let narrow = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };
        let request = CloseRequest::from_workspace(&workspace, Target::Tab { space, tab }).unwrap();
        let mut confirm = Overlay::confirm_close(request, &"x".repeat(60));
        let mut narrow_buf =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, narrow.w, narrow.h));
        let hits = overlay_render::draw(
            &mut narrow_buf,
            &mut confirm,
            narrow,
            &KeyMap::defaults(),
            &theme::Palette::default(),
        );
        let text = rows(&narrow_buf, narrow.h, narrow.w);
        check(
            &mut failures,
            "4.5 窄终端截断内容不越界",
            hits.popup
                == Rect {
                    x: 2,
                    y: 1,
                    w: 36,
                    h: 6,
                }
                && text[1].trim_end().ends_with('┐')
                && text[6].trim_end().ends_with('┘')
                && text[2..6].iter().all(|row| row.trim_end().ends_with('│'))
                && text[3].chars().filter(|cell| *cell == 'x').count() == 33,
        );
    }

    // toast 3.1-3.4 卡片几何、取色与落屏
    {
        let card_theme = theme::Palette::default();
        let area = Rect {
            x: 10,
            y: 5,
            w: 40,
            h: 20,
        };
        let canvas = ratatui::layout::Rect::new(0, 0, 100, 40);
        let title = "claude needs attention";
        let body = "core · 2 · dev";
        let draw_card = |position: HerdrPosition| -> (Rect, ratatui::buffer::Buffer) {
            let mut buffer = ratatui::buffer::Buffer::empty(canvas);
            let rect = toast::draw_card(
                area,
                &mut buffer,
                title,
                Some(body),
                card_theme.red,
                position,
                &card_theme,
            );
            (rect, buffer)
        };

        let (top_left, top_left_buffer) = draw_card(HerdrPosition::TopLeft);
        let (top_right, _) = draw_card(HerdrPosition::TopRight);
        let (bottom_left, _) = draw_card(HerdrPosition::BottomLeft);
        let (bottom_right, _) = draw_card(HerdrPosition::BottomRight);
        check(
            &mut failures,
            "4.3 toast 卡片矩形与绘制一致",
            top_left_buffer[(top_left.x, top_left.y)].symbol() == "┌"
                && top_left_buffer[(top_left.x + top_left.w - 1, top_left.y)].symbol() == "┐"
                && top_left_buffer[(top_left.x, top_left.y + top_left.h - 1)].symbol() == "└"
                && top_left_buffer[(top_left.x + top_left.w - 1, top_left.y + top_left.h - 1)]
                    .symbol()
                    == "┘",
        );
        let width = 28;
        check(
            &mut failures,
            "toast 3.2 四种位置贴角且宽度取标题与正文较宽者加 6",
            top_left
                == Rect {
                    x: 10,
                    y: 5,
                    w: width,
                    h: 4,
                }
                && top_right
                    == Rect {
                        x: 22,
                        y: 5,
                        w: width,
                        h: 4,
                    }
                && bottom_left
                    == Rect {
                        x: 10,
                        y: 21,
                        w: width,
                        h: 4,
                    }
                && bottom_right
                    == Rect {
                        x: 22,
                        y: 21,
                        w: width,
                        h: 4,
                    },
        );

        let mut no_body_buffer = ratatui::buffer::Buffer::empty(canvas);
        let no_body = toast::draw_card(
            area,
            &mut no_body_buffer,
            "claude finished",
            None,
            card_theme.green,
            HerdrPosition::TopLeft,
            &card_theme,
        );
        check(
            &mut failures,
            "toast 3.2 无正文时高度 3 行",
            no_body
                == Rect {
                    x: 10,
                    y: 5,
                    w: 21,
                    h: 3,
                },
        );
        let mut empty_body_buffer = ratatui::buffer::Buffer::empty(canvas);
        let empty_body = toast::draw_card(
            area,
            &mut empty_body_buffer,
            "claude finished",
            Some(""),
            card_theme.green,
            HerdrPosition::TopLeft,
            &card_theme,
        );
        check(
            &mut failures,
            "toast 3.2 空正文按无正文处理",
            empty_body == no_body,
        );

        let narrow_area = Rect {
            x: 2,
            y: 3,
            w: 12,
            h: 10,
        };
        let mut narrow_buffer =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 30, 14));
        for y in 0..14 {
            for x in 0..30 {
                narrow_buffer[(x, y)].set_symbol("x");
            }
        }
        let narrow = toast::draw_card(
            narrow_area,
            &mut narrow_buffer,
            title,
            Some(body),
            card_theme.red,
            HerdrPosition::BottomRight,
            &card_theme,
        );
        let narrow_title_row = row_span(&narrow_buffer, narrow.x, narrow.y + 1, narrow.w);
        let outside_untouched = (0..14).all(|y| {
            (0..30).all(|x| {
                let inside = x >= narrow.x
                    && x < narrow.x + narrow.w
                    && y >= narrow.y
                    && y < narrow.y + narrow.h;
                inside || narrow_buffer[(x, y)].symbol() == "x"
            })
        });
        check(
            &mut failures,
            "toast 3.2 窄终端夹到内容区宽度并截断标题",
            narrow
                == Rect {
                    x: 2,
                    y: 9,
                    w: 12,
                    h: 4,
                }
                && outside_untouched
                && narrow_title_row.contains("claude")
                && !narrow_title_row.contains("attention")
                && narrow_buffer[(narrow.x, narrow.y)].symbol() == "┌"
                && narrow_buffer[(narrow.x + narrow.w - 1, narrow.y)].symbol() == "┐",
        );

        let mut color_buffer = ratatui::buffer::Buffer::empty(canvas);
        let color_rect = toast::draw_card(
            area,
            &mut color_buffer,
            title,
            Some(body),
            card_theme.red,
            HerdrPosition::TopLeft,
            &card_theme,
        );
        let dot_cell = color_buffer
            .cell((color_rect.x + 1, color_rect.y + 1))
            .expect("cell");
        let title_cell = color_buffer
            .cell((color_rect.x + 3, color_rect.y + 1))
            .expect("cell");
        let body_cell = color_buffer
            .cell((color_rect.x + 3, color_rect.y + 2))
            .expect("cell");
        let border_cell = color_buffer
            .cell((color_rect.x, color_rect.y))
            .expect("cell");
        let blank_cell = color_buffer
            .cell((color_rect.x + 1, color_rect.y + 2))
            .expect("cell");
        check(
            &mut failures,
            "toast 3.1 默认取色：卡片底、边框、标题、正文与状态点",
            dot_cell.fg == card_theme.red
                && title_cell.fg == card_theme.text
                && title_cell
                    .style()
                    .add_modifier
                    .contains(ratatui::style::Modifier::BOLD)
                && body_cell.fg == card_theme.overlay0
                && border_cell.fg == card_theme.overlay0
                && blank_cell.bg == card_theme.surface_dim,
        );

        let mut overrides = hertc::config::theme::CustomThemeColors::default();
        overrides.surface_dim = theme::parse_color("#010203");
        overrides.overlay0 = theme::parse_color("#040506");
        overrides.text = theme::parse_color("#070809");
        overrides.red = theme::parse_color("#0a0b0c");
        overrides.green = theme::parse_color("#0d0e0f");
        let custom = theme::Palette::default().with_overrides(&overrides);
        let mut custom_buffer = ratatui::buffer::Buffer::empty(canvas);
        let custom_rect = toast::draw_card(
            area,
            &mut custom_buffer,
            title,
            Some(body),
            custom.red,
            HerdrPosition::TopLeft,
            &custom,
        );
        let custom_cell = |x: u16, y: u16| custom_buffer.cell((x, y)).expect("cell").fg;
        check(
            &mut failures,
            "toast 3.1 [theme] 覆盖后逐格生效",
            custom_cell(custom_rect.x, custom_rect.y) == Color::Rgb(0x04, 0x05, 0x06)
                && custom_cell(custom_rect.x + 1, custom_rect.y + 1)
                    == Color::Rgb(0x0a, 0x0b, 0x0c)
                && custom_cell(custom_rect.x + 3, custom_rect.y + 1)
                    == Color::Rgb(0x07, 0x08, 0x09)
                && custom_cell(custom_rect.x + 3, custom_rect.y + 2)
                    == Color::Rgb(0x04, 0x05, 0x06)
                && custom_buffer
                    .cell((custom_rect.x + 1, custom_rect.y + 2))
                    .expect("cell")
                    .bg
                    == Color::Rgb(0x01, 0x02, 0x03),
        );

        // 复制反馈：六种位置与避让
        let feedback_area = Rect {
            x: 5,
            y: 5,
            w: 40,
            h: 20,
        };
        let feedback_width = 23;
        let feedback_canvas = ratatui::layout::Rect::new(0, 0, 60, 40);
        let draw_feedback = |position: ClipboardPosition| -> Rect {
            let mut buffer = ratatui::buffer::Buffer::empty(feedback_canvas);
            toast::draw_feedback(
                feedback_area,
                &mut buffer,
                "copied to clipboard",
                position,
                &card_theme,
                Rect {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                },
            )
        };
        let top_left_fb = draw_feedback(ClipboardPosition::TopLeft);
        let top_center_fb = draw_feedback(ClipboardPosition::TopCenter);
        let top_right_fb = draw_feedback(ClipboardPosition::TopRight);
        let bottom_left_fb = draw_feedback(ClipboardPosition::BottomLeft);
        let bottom_center_fb = draw_feedback(ClipboardPosition::BottomCenter);
        let bottom_right_fb = draw_feedback(ClipboardPosition::BottomRight);
        check(
            &mut failures,
            "toast 3.3 六种复制反馈位置贴边且水平居中",
            top_left_fb
                == Rect {
                    x: 5,
                    y: 5,
                    w: feedback_width,
                    h: 3,
                }
                && top_center_fb
                    == Rect {
                        x: 13,
                        y: 5,
                        w: feedback_width,
                        h: 3,
                    }
                && top_right_fb
                    == Rect {
                        x: 22,
                        y: 5,
                        w: feedback_width,
                        h: 3,
                    }
                && bottom_left_fb
                    == Rect {
                        x: 5,
                        y: 22,
                        w: feedback_width,
                        h: 3,
                    }
                && bottom_center_fb
                    == Rect {
                        x: 13,
                        y: 22,
                        w: feedback_width,
                        h: 3,
                    }
                && bottom_right_fb
                    == Rect {
                        x: 22,
                        y: 22,
                        w: feedback_width,
                        h: 3,
                    },
        );

        let no_overlap = |a: Rect, b: Rect| {
            a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y
        };
        let avoid_area = Rect {
            x: 0,
            y: 0,
            w: 60,
            h: 20,
        };
        let mut notification_buffer =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 60, 20));
        let notification = toast::draw_card(
            avoid_area,
            &mut notification_buffer,
            title,
            Some(body),
            card_theme.red,
            HerdrPosition::BottomRight,
            &card_theme,
        );
        let mut shifted_buffer =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 60, 20));
        let shifted = toast::draw_feedback(
            avoid_area,
            &mut shifted_buffer,
            "copied to clipboard",
            ClipboardPosition::BottomRight,
            &card_theme,
            notification,
        );
        let inside_area = |rect: Rect| {
            rect.x >= avoid_area.x
                && rect.y >= avoid_area.y
                && rect.x + rect.w <= avoid_area.x + avoid_area.w
                && rect.y + rect.h <= avoid_area.y + avoid_area.h
        };
        check(
            &mut failures,
            "toast 3.3 底部反馈向上让开通知卡片且两者不重叠",
            shifted
                == Rect {
                    x: 37,
                    y: 13,
                    w: feedback_width,
                    h: 3,
                }
                && no_overlap(shifted, notification)
                && inside_area(shifted)
                && inside_area(notification),
        );

        let mut top_notice_buffer =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 60, 20));
        let top_notification = toast::draw_card(
            avoid_area,
            &mut top_notice_buffer,
            title,
            Some(body),
            card_theme.green,
            HerdrPosition::TopRight,
            &card_theme,
        );
        let mut top_shifted_buffer =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 60, 20));
        let top_shifted = toast::draw_feedback(
            avoid_area,
            &mut top_shifted_buffer,
            "copied to clipboard",
            ClipboardPosition::TopRight,
            &card_theme,
            top_notification,
        );
        check(
            &mut failures,
            "toast 3.3 顶部反馈向下让开通知卡片且两者不重叠",
            top_shifted
                == Rect {
                    x: 37,
                    y: 4,
                    w: feedback_width,
                    h: 3,
                }
                && no_overlap(top_shifted, top_notification),
        );

        // 3.4 落屏：卡片只改写自身矩形，底层布局不变，重绘即恢复
        let viewport = ratatui::layout::Rect::new(0, 0, 100, 20);
        let ws_layout = chrome::layout(viewport, options(true));
        let content = layout::from_ratatui(ws_layout.content);
        let layout_rects = chrome_rects(&ws_layout);
        let pane_rects = layout::pane_rects(&ws.tab(&space, &tab).unwrap().tree, content);

        let mut sentinel =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 100, 20));
        for y in 0..20 {
            for x in 0..100 {
                sentinel[(x, y)].set_symbol("x");
            }
        }
        let painted = toast::draw_card(
            content,
            &mut sentinel,
            title,
            Some(body),
            card_theme.red,
            HerdrPosition::BottomRight,
            &card_theme,
        );
        let mut inside_changed = true;
        let mut outside_intact = true;
        for y in 0..20 {
            for x in 0..100 {
                let inside = x >= painted.x
                    && x < painted.x + painted.w
                    && y >= painted.y
                    && y < painted.y + painted.h;
                if inside {
                    inside_changed &= sentinel[(x, y)].symbol() != "x";
                } else {
                    outside_intact &= sentinel[(x, y)].symbol() == "x";
                }
            }
        }
        check(
            &mut failures,
            "toast 3.4 卡片内逐格改写、卡片外保持哨兵",
            inside_changed && outside_intact,
        );

        let base = render_buffer(100, 20, &ws, 0, &AgentBoard::new());
        let mut carded = base.clone();
        let painted_on_chrome = toast::draw_card(
            content,
            &mut carded,
            title,
            Some(body),
            card_theme.red,
            HerdrPosition::BottomRight,
            &card_theme,
        );
        let repainted = render_buffer(100, 20, &ws, 0, &AgentBoard::new());
        let ws_layout_after = chrome::layout(viewport, options(true));
        check(
            &mut failures,
            "toast 3.4 叠画卡片不改变侧栏/tab bar/状态行与 pane 矩形",
            layout_rects == chrome_rects(&ws_layout_after)
                && pane_rects
                    == layout::pane_rects(
                        &ws.tab(&space, &tab).unwrap().tree,
                        layout::from_ratatui(ws_layout_after.content),
                    ),
        );
        check(
            &mut failures,
            "toast 3.4 卡片覆盖内容区且消失后重绘逐格还原",
            carded != base && painted_on_chrome.w > 0 && repainted == base,
        );
    }

    // Settings 的分节、当前生效主题和短视口命中。
    {
        use hertc::config::Config;
        use hertc::host::HostAppearance;
        use hertc::integration::{Status, Target};
        use hertc::overlay::integration::Row;
        use hertc::overlay::overlay::Overlay;
        use hertc::overlay::settings::SettingsSection;
        use hertc::render::overlay::OverlayHit;

        let mut rows = Target::ALL.map(|target| Row {
            target,
            status: Status::NotInstalled,
            available: true,
        });
        rows[Target::Omp.index()].status = Status::Current;
        rows[Target::Claude.index()].status = Status::Outdated;
        rows[Target::Codex.index()].available = false;
        rows[Target::AntigravityCli.index()].status = Status::Current;
        rows[Target::Grok.index()].status = Status::Outdated;
        rows[Target::Grok.index()].available = false;

        let content = Rect {
            x: 0,
            y: 0,
            w: 90,
            h: 28,
        };
        let lines = |buf: &ratatui::buffer::Buffer, h: u16, w: u16| -> Vec<String> {
            (0..h)
                .map(|y| {
                    (0..w)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<Vec<&str>>()
                        .join("")
                })
                .collect()
        };

        let mut overlay = Overlay::integrations(rows.clone());
        let mut buf =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, content.w, content.h));
        let hits = overlay_render::draw(
            &mut buf,
            &mut overlay,
            content,
            &KeyMap::defaults(),
            &theme::Palette::default(),
        );
        let text = lines(&buf, content.h, content.w);
        check(
            &mut failures,
            "4.1 integrations 浮层固定 76x22 居中",
            hits.popup
                == Rect {
                x: 7,
                y: 1,
                w: 76,
                h: 26,
            },
        );
        check(
            &mut failures,
            "Settings 的标题、五节和 Integrations 选项分别占用各自行",
            text[2].contains("settings")
                && text[3].contains("theme   language   indicators   sound   toasts   ● integrations")
                && text[6].contains("agent integrations")
                && text[9].contains("+ pi")
                && text[9].contains("available")
                && text[10].contains("✓ omp")
                && text[10].contains("installed")
                && text[11].contains("↻ claude")
                && text[11].contains("update available")
                && text[12].contains("– codex")
                && text[12].contains("not found")
                && text[18].contains("kilo"),
        );
        check(
            &mut failures,
            "4.1 不可用 target 在行内标出",
            text[12].contains("not found") && text[9].contains("available"),
        );
        check(
            &mut failures,
            "4.1 选中行、分节和按钮使用当前帧命中",
            hits.settings_section(11, 3) == Some(SettingsSection::Theme)
                && hits.settings_section(
                    text[3].find("integrations").expect("分节行含 integrations") as u16,
                    3,
                ) == Some(SettingsSection::Integrations)
                && hits.settings_row(11, 10) == Some(1)
                && hits.settings_row(11, 22) == Some(13)
                && hits.settings_row(11, 23).is_none()
                && hits.hit(hits.confirm.x, hits.confirm.y) == OverlayHit::Confirm
                && hits.hit(hits.cancel.x, hits.cancel.y) == OverlayHit::Cancel,
        );
        check(
            &mut failures,
            "4.1 底部提示行与安装、关闭按钮分开",
            text[24].contains("↑↓ select  tab section")
                && text[25].contains("↵ install")
                && text[25].contains("esc close"),
        );

        overlay.set_integration_status(Target::Pi, Status::Current);
        let mut buf =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, content.w, content.h));
        overlay_render::draw(
            &mut buf,
            &mut overlay,
            content,
            &KeyMap::defaults(),
            &theme::Palette::default(),
        );
        let text = lines(&buf, content.h, content.w);
        check(
            &mut failures,
            "4.3 状态写回后同一帧重绘出新文本",
            text[9].contains("✓ pi") && text[9].contains("installed"),
        );

        // 0.5 76x26 滚动到第 17 行，且状态刷新后选中行不跳动
        overlay.select_settings_row(Target::Grok.index());
        let mut buf =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, content.w, content.h));
        let hits = overlay_render::draw(
            &mut buf,
            &mut overlay,
            content,
            &KeyMap::defaults(),
            &theme::Palette::default(),
        );
        let text = lines(&buf, content.h, content.w);
        check(
            &mut failures,
            "0.5 76x26 滚动到 17 行末尾显示 antigravity-cli 与 grok",
            text[9].contains("codex")
                && text[21].contains("✓ antigravity-cli")
                && text[21].contains("installed")
                && text[22].contains("↻ grok")
                && text[22].contains("update available")
                && hits.settings_row(11, 9) == Some(Target::Codex.index())
                && hits.settings_row(11, 21) == Some(Target::AntigravityCli.index())
                && hits.settings_row(11, 22) == Some(Target::Grok.index()),
        );
        let mut refreshed = rows.clone();
        refreshed[Target::Grok.index()].status = Status::Current;
        overlay.set_integration_rows(refreshed);
        let mut buf =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, content.w, content.h));
        let hits = overlay_render::draw(
            &mut buf,
            &mut overlay,
            content,
            &KeyMap::defaults(),
            &theme::Palette::default(),
        );
        let text = lines(&buf, content.h, content.w);
        check(
            &mut failures,
            "0.5 76x26 刷新 17 行状态后选中行与滚动位置不跳动",
            overlay.selected_integration() == Some(Target::Grok)
                && text[22].contains("✓ grok")
                && text[22].contains("installed")
                && hits.settings_row(11, 22) == Some(Target::Grok.index()),
        );

        let narrow = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 16,
        };
        let mut overlay = Overlay::integrations(rows.clone());
        overlay.select_settings_row(Target::Codex.index());
        let mut narrow_buf =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, narrow.w, narrow.h));
        let hits = overlay_render::draw(
            &mut narrow_buf,
            &mut overlay,
            narrow,
            &KeyMap::defaults(),
            &theme::Palette::default(),
        );
        let narrow_text = lines(&narrow_buf, narrow.h, narrow.w);
        check(
            &mut failures,
            "4.3 窄终端仍保留 Settings 的外边距",
            hits.popup == Rect { x: 2, y: 1, w: 36, h: 14 }
                && narrow_text[1].trim().starts_with('┌')
                && narrow_text[1].trim().ends_with('┐')
                && narrow_text[2].contains("settings"),
        );
        check(
            &mut failures,
            "4.3 窄终端每行文本不溢出框外",
            (2..14).all(|y| {
                let row = narrow_text[y].trim();
                row.starts_with('│') && row.ends_with('│')
            }),
        );
        check(
            &mut failures,
            "4.3 窄终端仅绘制和命中滚入视口的 target",
            narrow_text[9].contains("claude")
                && narrow_text[10].contains("– codex")
                && narrow_text[10].contains("not found")
                && hits.settings_row(4, 9) == Some(Target::Claude.index())
                && hits.settings_row(4, 10) == Some(Target::Codex.index())
                && hits.settings_row(4, 11).is_none(),
        );

        // 0.5 40x12 窄高度下滚动到任意 target 仍可见可命中，且刷新不跳动
        let tiny = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 12,
        };
        let mut tiny_overlay = Overlay::integrations(rows.clone());
        tiny_overlay.select_settings_row(Target::AntigravityCli.index());
        let mut tiny_buf =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, tiny.w, tiny.h));
        let hits = overlay_render::draw(
            &mut tiny_buf,
            &mut tiny_overlay,
            tiny,
            &KeyMap::defaults(),
            &theme::Palette::default(),
        );
        let tiny_text = lines(&tiny_buf, tiny.h, tiny.w);
        check(
            &mut failures,
            "0.5 40x12 窄高度下滚动到 antigravity-cli 可见且命中",
            hits.popup == Rect { x: 2, y: 1, w: 36, h: 10 }
                && (2..10).all(|y| {
                    let row = tiny_text[y].trim();
                    row.starts_with('│') && row.ends_with('│')
                })
                && tiny_text[6].contains("✓ antigravity-cli")
                && hits.settings_row(4, 6) == Some(Target::AntigravityCli.index())
                && hits.settings_row(4, 7).is_none(),
        );
        let mut tiny_refreshed = rows;
        tiny_refreshed[Target::AntigravityCli.index()].status = Status::Outdated;
        tiny_overlay.set_integration_rows(tiny_refreshed);
        let mut tiny_buf =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, tiny.w, tiny.h));
        let hits = overlay_render::draw(
            &mut tiny_buf,
            &mut tiny_overlay,
            tiny,
            &KeyMap::defaults(),
            &theme::Palette::default(),
        );
        let tiny_text = lines(&tiny_buf, tiny.h, tiny.w);
        check(
            &mut failures,
            "0.5 40x12 刷新后选中行与滚动位置不变",
            tiny_overlay.selected_integration() == Some(Target::AntigravityCli)
                && tiny_text[6].contains("↻ antigravity-cli")
                && tiny_text[6].contains("update")
                && hits.settings_row(4, 6) == Some(Target::AntigravityCli.index()),
        );

        let mut config = Config::default();
        config.theme.auto_switch = true;
        config.theme.light_name = Some("rose-pine-dawn".into());
        let mut overlay = Overlay::settings(&config);
        overlay.refresh_settings_theme(&config, Some(HostAppearance::Light));
        let screen = Rect { h: 12, ..narrow };
        let theme = theme::resolve_effective_theme(&config.theme, Some(HostAppearance::Light), None).0;
        let hits = overlay_render::draw(&mut narrow_buf, &mut overlay, screen, &KeyMap::defaults(), &theme);
        let selected = overlay.settings_state().unwrap().selected_index();
        let text = lines(&narrow_buf, screen.h, screen.w);
        check(
            &mut failures,
            "40×12 Theme 将宿主明暗对应的主题滚到可见行并标记当前值",
            text[6].contains("▸ rose-pine-dawn ✓")
                && hits.settings_row(4, 6) == Some(selected)
                && hits.settings_row(4, 7).is_none(),
        );
    }

    // 3.1/3.2/3.7 pane 边框、gap 与取色
    {
        use hertc::render::border::PaneBorders;

        let border_theme = theme::Palette::default();
        let pane = |x: u16, y: u16, w: u16, h: u16, focused: bool| border::PaneInfo {
            rect: Rect { x, y, w, h },
            focused,
        };

        let single = [pane(0, 0, 20, 6, true)];
        let auto_single = border::outlines(&single, PaneBorders::Auto, true, true);
        check(
            &mut failures,
            "3.1 auto 档唯一 pane 不画边框，内容占满",
            auto_single.len() == 1
                && auto_single[0].edges == border::Edges::NONE
                && border::content_rect(auto_single[0].rect, auto_single[0].edges)
                    == single[0].rect,
        );
        let always_single = border::outlines(&single, PaneBorders::Always, true, true);
        let always_no_outer = border::outlines(&single, PaneBorders::Always, true, false);
        check(
            &mut failures,
            "3.1 always 档唯一 pane 画满四边，内容扣除边框；关闭外沿时四边都不画",
            always_single[0].edges == border::Edges::ALL
                && border::content_rect(always_single[0].rect, always_single[0].edges)
                    == Rect {
                        x: 1,
                        y: 1,
                        w: 18,
                        h: 4,
                    }
                && always_no_outer[0].edges == border::Edges::NONE,
        );

        let split = [pane(0, 0, 10, 5, true), pane(10, 0, 10, 5, false)];
        let auto_split = border::outlines(&split, PaneBorders::Auto, false, true);
        check(
            &mut failures,
            "3.1 auto 档分屏各自画边框，右侧 pane 用左边框作缝",
            auto_split[0].edges
                == border::Edges {
                    top: true,
                    right: false,
                    bottom: true,
                    left: true,
                }
                && auto_split[1].edges == border::Edges::ALL
                && border::content_rect(auto_split[0].rect, auto_split[0].edges)
                    == Rect {
                        x: 1,
                        y: 1,
                        w: 9,
                        h: 3,
                    }
                && border::content_rect(auto_split[1].rect, auto_split[1].edges)
                    == Rect {
                        x: 11,
                        y: 1,
                        w: 8,
                        h: 3,
                    },
        );
        let off_split = border::outlines(&split, PaneBorders::Off, false, true);
        check(
            &mut failures,
            "3.1 off 档不画边框，两个 pane 的矩形不收缩",
            off_split
                .iter()
                .all(|outline| outline.edges == border::Edges::NONE)
                && off_split[0].rect == split[0].rect
                && off_split[1].rect == split[1].rect,
        );

        let quad = [
            pane(0, 0, 8, 4, true),
            pane(8, 0, 8, 4, false),
            pane(0, 4, 8, 4, false),
            pane(8, 4, 8, 4, false),
        ];
        let no_outer = border::outlines(&quad, PaneBorders::Auto, false, false);
        check(
            &mut failures,
            "3.1 关闭外沿时四个靠外的角都不画边框",
            !no_outer[0].edges.top
                && !no_outer[0].edges.left
                && !no_outer[1].edges.top
                && !no_outer[1].edges.right
                && !no_outer[2].edges.left
                && !no_outer[2].edges.bottom
                && !no_outer[3].edges.right
                && !no_outer[3].edges.bottom,
        );

        let split_area = ratatui::layout::Rect::new(0, 0, 20, 6);
        let mut split_buffer = ratatui::buffer::Buffer::empty(split_area);
        let labels: Vec<Option<&str>> = vec![Some("pane-a"), None];
        border::draw(
            &mut split_buffer,
            &split,
            PaneBorders::Auto,
            false,
            true,
            &labels,
            &border_theme,
        );
        let top_row = row_span(&split_buffer, 0, 0, 20);
        check(
            &mut failures,
            "3.1 分屏缝是一条 T 形竖线，标签落在上边框",
            split_buffer[(10, 2)].symbol() == "│"
                && top_row.starts_with('┌')
                && top_row.contains('┬')
                && top_row.contains("pane-a")
                && top_row.ends_with('┐'),
        );
        check(
            &mut failures,
            "3.7 聚焦 pane 的边框取 accent，未聚焦 pane 的边框取 overlay0",
            split_buffer[(0, 2)].fg == border_theme.accent
                && split_buffer[(19, 2)].fg == border_theme.overlay0
                && border_theme.accent != border_theme.overlay0,
        );

        let quad_area = ratatui::layout::Rect::new(0, 0, 16, 8);
        let mut quad_buffer = ratatui::buffer::Buffer::empty(quad_area);
        border::draw(
            &mut quad_buffer,
            &quad,
            PaneBorders::Auto,
            false,
            false,
            &[],
            &border_theme,
        );
        check(
            &mut failures,
            "3.1 关闭外沿后内部十字仍连贯，最外一圈留空",
            quad_buffer[(8, 4)].symbol() == "┼"
                && quad_buffer[(8, 0)].symbol() == "│"
                && quad_buffer[(0, 4)].symbol() == "─"
                && quad_buffer[(15, 4)].symbol() == "─"
                && quad_buffer[(8, 7)].symbol() == "│"
                && quad_buffer[(0, 0)].symbol() == " "
                && quad_buffer[(15, 0)].symbol() == " "
                && quad_buffer[(0, 7)].symbol() == " "
                && quad_buffer[(15, 7)].symbol() == " ",
        );

        let gap_out = border::outlines(&split, PaneBorders::Auto, true, true);
        let mut gap_buffer = ratatui::buffer::Buffer::empty(split_area);
        border::draw(
            &mut gap_buffer,
            &split,
            PaneBorders::Auto,
            true,
            true,
            &[],
            &border_theme,
        );
        check(
            &mut failures,
            "3.2 gap 打开时相邻 pane 各自保留边线，不共享同一条边框",
            gap_out[0].edges.right
                && gap_out[1].edges.left
                && gap_buffer[(9, 2)].symbol() == "│"
                && gap_buffer[(10, 2)].symbol() == "│",
        );
        let gap_off = border::outlines(&split, PaneBorders::Off, true, true);
        check(
            &mut failures,
            "3.2 关闭边框并打开 gap 时左右相邻 pane 之间空出一列",
            gap_off[0].rect
                == Rect {
                    x: 0,
                    y: 0,
                    w: 9,
                    h: 5,
                }
                && gap_off[1].rect == split[1].rect,
        );
        let stacked = [pane(0, 0, 8, 5, true), pane(0, 5, 8, 5, false)];
        let stacked_gap = border::outlines(&stacked, PaneBorders::Off, true, true);
        check(
            &mut failures,
            "3.2 关闭边框并打开 gap 时上下相邻 pane 之间空出一行",
            stacked_gap[0].rect
                == Rect {
                    x: 0,
                    y: 0,
                    w: 8,
                    h: 4,
                }
                && stacked_gap[1].rect == stacked[1].rect,
        );

        // 3.3 边框上的标签与 agent 标记
        check(
            &mut failures,
            "3.3 手动标签优先于 agent 标记",
            border::label(Some("reviewer"), Some("claude"), true) == Some("reviewer")
                && border::label(Some("reviewer"), Some("claude"), false) == Some("reviewer"),
        );
        check(
            &mut failures,
            "3.3 没有手动标签时按开关取 agent 标记",
            border::label(None, Some("claude"), true) == Some("claude")
                && border::label(None, Some("claude"), false).is_none(),
        );
        check(
            &mut failures,
            "3.3 空白手动标签按没有标签处理",
            border::label(Some("   "), Some("codex"), true) == Some("codex")
                && border::label(Some("   "), None, true).is_none(),
        );
        let label_area = ratatui::layout::Rect::new(0, 0, 20, 6);
        let mut label_buffer = ratatui::buffer::Buffer::empty(label_area);
        border::draw(
            &mut label_buffer,
            &split,
            PaneBorders::Auto,
            false,
            true,
            &[Some("claude"), Some("codex")],
            &border_theme,
        );
        check(
            &mut failures,
            "3.3 两个 pane 的标记各自落在自己的上边框",
            row_span(&label_buffer, 0, 0, 20).contains("claude")
                && row_span(&label_buffer, 10, 0, 10).contains("codex"),
        );
        check(
            &mut failures,
            "3.3 聚焦 pane 的标记取 accent，与侧栏焦点一致",
            label_buffer[(1, 0)].fg == border_theme.accent
                && label_buffer[(11, 0)].fg == border_theme.overlay0,
        );
    }

    // 4.1 zoom：聚焦 pane 独占内容区，绘制、命中与内容矩形共用同一份几何
    {
        let mut zoom_ws = Workspace::with_terminal("t1");
        let space = zoom_ws.spaces[0].id.clone();
        let tab = zoom_ws.space(&space).unwrap().tabs[0].id.clone();
        zoom_ws.split(&space, &tab, Dir::H, "t2").unwrap();
        let area = layout::from_ratatui(chrome_layout.content);
        let before = {
            let tab = zoom_ws.tab(&space, &tab).unwrap();
            layout::tab_geometry(
                tab,
                area,
                hertc::render::border::PaneBorders::Auto,
                false,
                true,
            )
        };
        check(
            &mut failures,
            "4.1 未 zoom 时几何给出全部 pane 与一条分割线",
            before.panes.len() == 2 && before.splitters.len() == 1,
        );
        zoom_ws.set_zoom(&space, &tab, true).unwrap();
        let zoomed = {
            let tab = zoom_ws.tab(&space, &tab).unwrap();
            layout::tab_geometry(
                tab,
                area,
                hertc::render::border::PaneBorders::Auto,
                false,
                true,
            )
        };
        let focus = zoom_ws.tab(&space, &tab).unwrap().focus.clone();
        check(
            &mut failures,
            "4.1 zoom 时只有聚焦 pane 且占满内容区、没有分割线",
            zoomed.panes.len() == 1
                && zoomed.panes[0].0 == focus
                && zoomed.panes[0].1 == area
                && zoomed.splitters.is_empty(),
        );
        check(
            &mut failures,
            "4.1 zoom 时 pane_count 仍按 tab 的成员数给 auto 判边框",
            zoomed.pane_count == 2
                && zoomed
                    .outline(&focus)
                    .is_some_and(|outline| outline.edges == hertc::render::border::Edges::ALL),
        );
        let hits = hertc::render::hits::Hits::from_geometry(&zoomed, false, None);
        check(
            &mut failures,
            "4.1 zoom 的命中只认聚焦 pane，分割线不再命中",
            hits.panes.len() == 1
                && hits.splitters.is_empty()
                && hits.pane_outers.len() == 1
                && hits.pane_outers[0].0 == area,
        );
        zoom_ws.set_zoom(&space, &tab, false).unwrap();
        let restored = {
            let tab = zoom_ws.tab(&space, &tab).unwrap();
            layout::tab_geometry(
                tab,
                area,
                hertc::render::border::PaneBorders::Auto,
                false,
                true,
            )
        };
        check(
            &mut failures,
            "4.1 退出 zoom 恢复原 split 布局",
            restored.panes == before.panes && restored.splitters == before.splitters,
        );
    }

    // 4.1 tab bar 位置：top 在内容区上方、bottom 在下方；两者都只在主区内
    {
        let screen = ratatui::layout::Rect::new(0, 0, 80, 24);
        let top = chrome::layout(
            screen,
            chrome::LayoutOptions {
                tab_bar_position: hertc::config::TabBarPosition::Top,
                ..options(true)
            },
        );
        let bottom = chrome::layout(
            screen,
            chrome::LayoutOptions {
                tab_bar_position: hertc::config::TabBarPosition::Bottom,
                ..options(true)
            },
        );
        let sidebar_width = top.sidebar.map_or(0, |rect| rect.width);
        check(
            &mut failures,
            "4.1 top 位置：tab bar 在内容区上方且只在主区内",
            top.tabs.y == 0
                && top.tabs.x == sidebar_width
                && top.tabs.width == screen.width - sidebar_width
                && top.content.y == top.tabs.height
                && top.content.x == sidebar_width
                && top.content.y + top.content.height == screen.height,
        );
        check(
            &mut failures,
            "4.1 bottom 位置：tab bar 在内容区下方且只在主区内",
            bottom.content.y == 0
                && bottom.content.x == sidebar_width
                && bottom.tabs.y == bottom.content.height
                && bottom.tabs.x == sidebar_width
                && bottom.tabs.y + bottom.tabs.height == screen.height,
        );
    }

    // 4.1 tab bar 右侧段：右对齐、宽度不足整段收起、不占 tab 命中
    {
        use hertc::ui::tab_bar_status::TabBarSegment;

        let mut right_ws = Workspace::with_terminal("t1");
        let space = right_ws.spaces[0].id.clone();
        let tab = right_ws.space(&space).unwrap().tabs[0].id.clone();
        right_ws.split(&space, &tab, Dir::H, "t2").unwrap();
        let _board = AgentBoard::new();
        let _git = GitBoard::new();
        let theme = theme::Palette::default();
        let segments = [
            TabBarSegment {
                text: "ZOOM".to_string(),
                accent: true,
            },
            TabBarSegment {
                text: "10:30".to_string(),
                accent: false,
            },
        ];
        let wide = ratatui::layout::Rect::new(0, 0, 80, 1);
        let mut wide_state = chrome::TabBarState::default();
        let layout_wide = chrome::tab_bar_layout(
            right_ws.space(&space).unwrap(),
            0,
            wide,
            true,
            &mut wide_state,
            &theme,
            &segments,
            " ",
        );
        let status_end = layout_wide
            .status
            .last()
            .map(|(rect, _)| rect.x + rect.width)
            .unwrap_or(0);
        check(
            &mut failures,
            "4.1 右侧段按配置顺序右对齐到 tab bar 右沿",
            layout_wide.status.len() == 2
                && status_end == wide.x + wide.width
                && layout_wide.separators.len() == 1,
        );
        check(
            &mut failures,
            "4.1 右侧段的命中矩形不与任何 tab 重叠",
            layout_wide.status.iter().all(|(status, _)| {
                layout_wide.tabs.iter().all(|(tab, _, _)| {
                    status.x + status.width <= tab.x || tab.x + tab.width <= status.x
                })
            }),
        );
        let narrow = ratatui::layout::Rect::new(0, 0, chrome::MIN_TAB_STRIP_WIDTH + 10, 1);
        let mut narrow_state = chrome::TabBarState::default();
        let layout_narrow = chrome::tab_bar_layout(
            right_ws.space(&space).unwrap(),
            0,
            narrow,
            true,
            &mut narrow_state,
            &theme,
            &segments,
            " ",
        );
        check(
            &mut failures,
            "4.1 宽度不足以保留 tab 条时右侧段整段收起、tab 仍可见",
            layout_narrow.status.is_empty()
                && layout_narrow.separators.is_empty()
                && !layout_narrow.tabs.is_empty(),
        );
    }

    // 4.6 单列布局：阈值、header 与 switcher 的几何与绘制
    let default_threshold = chrome::LayoutOptions::default().mobile_width_threshold;
    let at_threshold = chrome::layout(
        ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: default_threshold,
            height: 12,
        },
        chrome::LayoutOptions::default(),
    );
    let past_threshold = chrome::layout(
        ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: default_threshold + 1,
            height: 12,
        },
        chrome::LayoutOptions::default(),
    );
    check(
        &mut failures,
        "4.6 宽度等于阈值走单列布局",
        at_threshold.sidebar.is_none()
            && at_threshold.mobile_header.height > 0
            && at_threshold.tabs.height == 0,
    );
    check(
        &mut failures,
        "4.6 宽度超过阈值走宽布局",
        past_threshold.sidebar.is_some()
            && past_threshold.mobile_header == ratatui::layout::Rect::default()
            && past_threshold.tabs.height > 0,
    );

    let short = chrome::layout(
        ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: 40,
            height: 1,
        },
        chrome::LayoutOptions::default(),
    );
    check(
        &mut failures,
        "4.6 40x1 时 header 高 1、content 高 0",
        short.mobile_header.height == 1 && short.content.height == 0,
    );
    let mobile_12 = chrome::layout(
        ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: 40,
            height: 12,
        },
        chrome::LayoutOptions::default(),
    );
    check(
        &mut failures,
        "4.6 40x12 时 header 高 2、content 占余下 10 行且满宽",
        mobile_12.mobile_header.height == 2
            && mobile_12.content.height == 10
            && mobile_12.content.x == 0
            && mobile_12.content.width == 40,
    );

    let truncated = mobile::truncate_end("提交 herdr 的反馈", 16);
    check(
        &mut failures,
        "4.6 truncate_end 按显示宽度截断并以省略号结尾",
        truncated == "提交 herdr 的反…"
            && unicode_width::UnicodeWidthStr::width(truncated.as_str()) <= 16,
    );
    check(
        &mut failures,
        "4.6 truncate_end 的零宽与单列边界",
        mobile::truncate_end("abc", 0).is_empty() && mobile::truncate_end("abc", 1) == "…",
    );

    let mut single_mobile_ws = Workspace::with_terminal("t1");
    single_mobile_ws.spaces[0].label = "docs".to_string();
    let (single_header_buffer, _) = mobile_header_buffer(&single_mobile_ws, &AgentBoard::new(), 0);
    let single_first = row_text(&single_header_buffer, 40, 0);
    check(
        &mut failures,
        "4.6 header 第一行含 space 名与右对齐的 tab 1",
        single_first.contains("docs")
            && single_first
                .trim_end_matches([' ', '│'])
                .ends_with("tab 1"),
    );

    let mut mobile_ws = Workspace::with_terminal("t1");
    let mobile_space = mobile_ws.spaces[0].id.clone();
    mobile_ws.spaces[0].label = "docs".to_string();
    mobile_ws.new_tab(&mobile_space, "2", "t2").expect("tab");
    mobile_ws.new_tab(&mobile_space, "3", "t3").expect("tab");
    let mobile_panes: Vec<String> = mobile_ws.spaces[0]
        .tabs
        .iter()
        .map(|tab| tab.focus.clone())
        .collect();
    let now = Instant::now();

    let (empty_header_buffer, empty_header) =
        mobile_header_buffer(&mobile_ws, &AgentBoard::new(), 1);
    let empty_first = row_text(&empty_header_buffer, 40, 0);
    let empty_second = row_text(&empty_header_buffer, 40, 1);
    check(
        &mut failures,
        "4.6 多 tab 时第一行右对齐给出 tab 2 · 2/3",
        empty_first.contains("docs")
            && empty_first
                .trim_end_matches([' ', '│'])
                .ends_with("tab 2 · 2/3"),
    );
    check(
        &mut failures,
        "4.6 没有 agent 时第二行为 no agents",
        empty_second.starts_with(" no agents"),
    );
    check(
        &mut failures,
        "4.6 switch 按钮宽 10 且含 switch 文本",
        empty_header.button.width == 10
            && row_span(
                &empty_header_buffer,
                empty_header.button.x,
                empty_header.button.y + 1,
                empty_header.button.width,
            )
            .contains("switch"),
    );

    let mut mobile_board = AgentBoard::new();
    for pane in &mobile_panes[..2] {
        mobile_board.update(pane, Some(Agent::Claude), AgentState::Working, now);
        mobile_board.update(pane, Some(Agent::Claude), AgentState::Idle, now);
    }
    mobile_board.update(&mobile_panes[2], Some(Agent::Claude), AgentState::Working, now);
    let (agent_header_buffer, _) = mobile_header_buffer(&mobile_ws, &mobile_board, 1);
    let agent_second = row_text(&agent_header_buffer, 40, 1);
    check(
        &mut failures,
        "4.6 第二行汇总出 2 done 与 1 working",
        agent_second.contains("2 done") && agent_second.contains("1 working"),
    );

    let mobile_theme = theme::Palette::default();
    let mobile_git = GitBoard::new();
    let switcher_facts = mobile::MobileFacts {
        workspace: &mobile_ws,
        active_space: 0,
        active_tab: 1,
        board: &mobile_board,
        agent_panel_sort: Default::default(),
        git: &mobile_git,
        git_enabled: false,
        theme: &mobile_theme,
        status_indicators: Default::default(),
    };
    let switcher_area = ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: 40,
        height: 12,
    };
    let selected_space = NavEntry::Space(mobile_space.clone());
    let switcher_items = mobile::items(&switcher_facts, Some(&selected_space), 39, None, Default::default());
    let switcher = mobile::switcher_layout(
        switcher_area,
        &switcher_items,
        0,
        false,
        Some(&selected_space),
    );
    check(
        &mut failures,
        "4.6 switcher 40x12 的 header、close、rule 与 viewport 几何",
        switcher.header.height == 2
            && switcher.close.width == 10
            && switcher.rule.y == 2
            && switcher.viewport.y == 3,
    );

    let section_names: Vec<String> = switcher_items
        .iter()
        .filter(|item| item.target.is_none())
        .map(|item| line_text(&item.lines[0]).trim().to_string())
        .collect();
    check(
        &mut failures,
        "4.6 switcher 段顺序为 agents/spaces/tabs/menu",
        section_names
            .iter()
            .map(String::as_str)
            .eq(["agents", "spaces", "tabs", "menu"]),
    );
    let section_at = |name: &str| {
        switcher_items
            .iter()
            .position(|item| item.target.is_none() && line_text(&item.lines[0]).trim() == name)
            .expect("section")
    };
    let spaces_at = section_at("spaces");
    let tabs_at = section_at("tabs");
    check(
        &mut failures,
        "4.6 spaces 段以 + new workspace 开头、tabs 段以 + new tab 开头",
        line_text(&switcher_items[spaces_at + 1].lines[0]).contains("+ new workspace")
            && line_text(&switcher_items[tabs_at + 1].lines[0]).contains("+ new tab"),
    );
    let selected_item = switcher_items
        .iter()
        .find(|item| item.target.as_ref() == Some(&selected_space))
        .expect("选中的 space 条目");
    check(
        &mut failures,
        "4.6 选中项底色取 surface0",
        selected_item.background == mobile_theme.surface0,
    );

    // 4.7 pane 默认色与调色板索引
    let mut reference = hc_vt::Vt::new(20, 4, 200);
    let builtin = reference.colors().expect("colors");
    let mut pane = PaneVt::new(20, 4, 200);
    let initial = pane.initial_colors().expect("initial").clone();
    check(
        &mut failures,
        "4.7 新建 pane 的初始默认色等于 VT 内置默认值",
        initial.foreground == builtin.foreground
            && initial.background == builtin.background
            && initial.palette == builtin.palette,
    );
    check(
        &mut failures,
        "4.7 初始快照带 256 项调色板",
        initial.palette.len() == 256,
    );
    pane.feed(b"\x1b]11;rgb:28/2a/36\x1b\\\x1b]4;2;rgb:11/22/33\x1b\\");
    let frame = pane.frame().expect("frame");
    check(
        &mut failures,
        "4.7 feed 之后当前默认色已变、初始快照不变",
        frame.colors.background == hc_vt::Rgb { r: 0x28, g: 0x2a, b: 0x36 }
            && frame.colors.palette[2] == hc_vt::Rgb { r: 0x11, g: 0x22, b: 0x33 }
            && pane.initial_colors() == Some(&initial),
    );

    let mut plain = PaneVt::new(40, 3, 200);
    plain.feed(b"plain \x1b[32mgreen\x1b[0m \x1b[38;2;1;2;3mrgb\x1b[0m\r\n");
    plain.feed(b"\x1b[7minverse\x1b[0m \x1b[41m\x1b[8minvisible\x1b[0m\r\n");
    plain.feed(b"\x1b]4;3;rgb:11/22/33\x1b\\\x1b[33moverride\x1b[0m \x1b[31mindexed\x1b[0m");
    let buffer = pane_buffer(&mut plain, 40, 3);
    let cell_style = |x: u16, y: u16| buffer.cell((x, y)).expect("cell");
    check(
        &mut failures,
        "4.7 未上色文本的前景与底色都是 reset",
        cell_style(0, 0).fg == Color::Reset && cell_style(0, 0).bg == Color::Reset,
    );
    check(
        &mut failures,
        "4.7 ANSI 绿色下放为索引 2",
        cell_style(6, 0).fg == Color::Indexed(2) && cell_style(6, 0).bg == Color::Reset,
    );
    check(
        &mut failures,
        "4.7 RGB 色原样画",
        cell_style(12, 0).fg == Color::Rgb(1, 2, 3),
    );
    let inverse = cell_style(0, 1);
    check(
        &mut failures,
        "4.7 反显两侧都是具体 RGB 且不相同",
        matches!(inverse.fg, Color::Rgb(..))
            && matches!(inverse.bg, Color::Rgb(..))
            && inverse.fg != inverse.bg,
    );
    check(
        &mut failures,
        "4.7 反显前景是默认底色、底色是默认前景",
        inverse.fg == Color::Rgb(builtin.background.r, builtin.background.g, builtin.background.b)
            && inverse.bg
                == Color::Rgb(builtin.foreground.r, builtin.foreground.g, builtin.foreground.b),
    );
    check(
        &mut failures,
        "4.7 不可见单元格前景取底色",
        cell_style(8, 1).fg == Color::Indexed(1) && cell_style(8, 1).bg == Color::Indexed(1),
    );
    check(
        &mut failures,
        "4.7 OSC 4 改写过的索引画具体 RGB",
        cell_style(0, 2).fg == Color::Rgb(0x11, 0x22, 0x33),
    );
    check(
        &mut failures,
        "4.7 同帧未改写的索引仍下放为 Indexed",
        cell_style(9, 2).fg == Color::Indexed(1),
    );

    let mut changed = PaneVt::new(20, 2, 200);
    changed.feed(b"\x1b]11;rgb:28/2a/36\x1b\\\x1b[0mdefault bg");
    let changed_buffer = pane_buffer(&mut changed, 20, 2);
    let changed_cell = changed_buffer.cell((0, 0)).expect("cell");
    check(
        &mut failures,
        "4.7 程序改过默认底色时未上色单元格画具体 RGB",
        changed_cell.bg == Color::Rgb(0x28, 0x2a, 0x36) && changed_cell.fg == Color::Reset,
    );

    let mut diff = PaneVt::new(20, 1, 200);
    diff.feed(b"before");
    let before = pane_buffer(&mut diff, 20, 1).cell((0, 0)).expect("cell").bg;
    diff.feed(b"\x1b]11;rgb:28/2a/36\x1b\\");
    let after = pane_buffer(&mut diff, 20, 1).cell((0, 0)).expect("cell").bg;
    check(
        &mut failures,
        "4.7 同一 pane 前后两帧从 reset 切到具体底色",
        before == Color::Reset && after == Color::Rgb(0x28, 0x2a, 0x36),
    );
    check_host_colors(&mut failures, &builtin);

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
