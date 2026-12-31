//! 验证侧栏：行组成、token 取值、自定义标签、样式规则、分隔与宽度分配。

use std::collections::BTreeMap;
use std::time::Instant;

use hc_proto::terminal::Terminal as TerminalRecord;
use hertc::agent::board::AgentBoard;
use hertc::agent::view::{
    AgentViewBuiltinField, AgentViewBuiltinSortField, AgentViewField, AgentViewFilter,
    AgentViewSetParams, AgentViewSort, AgentViewSortField, AgentViewSortOrder, AgentViewValue,
};
use hertc::config::AgentPanelSort;
use hertc::config::sidebar::{
    SidebarCondition, SidebarConfig, SidebarRule, SidebarToken, SidebarTokenKind, SidebarTokenStyle,
};
use hertc::endpoint::{ClientEndpointId, EndpointState, ProfileId};
use hertc::git::board::{GitBoard, PanePlace};
use hertc::git::probe::RepoFacts;
use hertc::render::hits::{Hits, Surface};
use hertc::render::sidebar::{self, AgentGroupKey, SidebarFacts, SidebarRegion};
use hertc::render::theme::Palette;
use hertc::workspace::model::{Dir, Workspace};
use hertc_agent::{Agent, AgentState};
use ratatui::Terminal as RatatuiTerminal;
use ratatui::backend::TestBackend;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use unicode_width::UnicodeWidthStr;

/// 不关心截断的断言使用一个足够的运行时宽度。
const WIDE: u16 = 160;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn plain(kind: SidebarTokenKind) -> SidebarToken {
    SidebarToken {
        kind,
        style: SidebarTokenStyle::default(),
        rules: Vec::new(),
    }
}

fn custom(name: &str) -> SidebarToken {
    plain(SidebarTokenKind::Custom(name.to_string()))
}

fn styled(
    kind: SidebarTokenKind,
    fg: Option<Color>,
    bold: Option<bool>,
    dim: Option<bool>,
    rules: Vec<SidebarRule>,
) -> SidebarToken {
    SidebarToken {
        kind,
        style: SidebarTokenStyle { fg, bold, dim },
        rules,
    }
}

fn rule(condition: SidebarCondition, style: SidebarTokenStyle, hide: bool) -> SidebarRule {
    SidebarRule {
        condition,
        ignore_case: false,
        style,
        hide,
    }
}

fn line_text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn line_width(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum()
}

fn span_style(line: &Line<'_>, needle: &str) -> Option<Style> {
    line.spans
        .iter()
        .find(|span| span.content.contains(needle))
        .map(|span| span.style)
}

fn record(address: &str, title: &str, labels: &[(&str, &str)]) -> TerminalRecord {
    TerminalRecord {
        address: address.to_string(),
        name: None,
        labels: labels
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect(),
        argv: vec!["bash".to_string()],
        cwd: "/work".to_string(),
        keep: false,
        state: "live".to_string(),
        pid: Some(1),
        exit_code: None,
        signal: None,
        reason: None,
        created_ms: 0,
        finished_ms: None,
        screen: "exact".to_string(),
        cols: 80,
        rows: 24,
        identity: String::new(),
        status: None,
        status_ms: None,
        records: BTreeMap::new(),
        turn: 0,
        reported: false,
        waiting_for_person: false,
        title: title.to_string(),
        parent: None,
        notify: false,
        die_with_parent: false,
        rm: false,
        template: None,
        first_message: None,
        submit: None,
        stop: None,
        paste_gap_ms: None,
        foreground: None,
        repository: None,
        activity: None,
        extra: Default::default(),
    }
}

fn repo(root: &str, branch: &str, ahead: u32, behind: u32) -> RepoFacts {
    RepoFacts {
        repo_root: root.to_string(),
        common_dir: format!("{root}/.git"),
        git_dir: format!("{root}/.git"),
        branch: Some(branch.to_string()),
        short_sha: Some("abc1234".to_string()),
        ahead: Some(ahead),
        behind: Some(behind),
    }
}

fn repo_board(panes: &[&str], facts: RepoFacts, now: Instant) -> GitBoard {
    let mut board = GitBoard::new();
    for pane in panes {
        board.set_place(
            pane,
            Some(PanePlace {
                cwd: facts.repo_root.clone(),
                machine: None,
            }),
        );
    }
    if let Some(pane) = panes.first() {
        board.request_now(pane, now);
        let request = board.next(now).expect("probe");
        board.finish(&request, Ok(facts));
    }
    board
}

fn cross_board(first: &str, second: &str, now: Instant) -> GitBoard {
    let mut board = GitBoard::new();
    board.set_place(
        first,
        Some(PanePlace {
            cwd: "/alpha/w".to_string(),
            machine: None,
        }),
    );
    board.set_place(
        second,
        Some(PanePlace {
            cwd: "/beta/w".to_string(),
            machine: None,
        }),
    );
    board.request_now(first, now);
    let request = board.next(now).expect("alpha");
    board.finish(&request, Ok(repo("/alpha", "main", 2, 1)));
    board.request_now(second, now);
    let request = board.next(now).expect("beta");
    board.finish(&request, Ok(repo("/beta", "dev", 0, 0)));
    board
}

fn board_with(entries: &[(&str, Option<Agent>, AgentState)]) -> AgentBoard {
    let now = Instant::now();
    let mut board = AgentBoard::new();
    for (pane, agent, state) in entries {
        board.update(pane, *agent, *state, now);
    }
    board
}

fn make_facts<'a>(
    workspace: &'a Workspace,
    active_space: usize,
    board: &'a AgentBoard,
    git: &'a GitBoard,
    git_enabled: bool,
    now: Instant,
    records: &'a BTreeMap<String, TerminalRecord>,
    theme: &'a Palette,
    config: &'a SidebarConfig,
) -> SidebarFacts<'a> {
    SidebarFacts {
        navigate_selected: None,
        menu_attention: false,
        status_indicators: hertc::config::StatusIndicatorStyle::Dots,
        agent_panel_sort: hertc::config::AgentPanelSort::Spaces,
        workspace,
        active_space,
        board,
        git,
        git_enabled,
        now,
        records,
        theme,
        config,
    }
}

fn one_space(terminal: &str) -> (Workspace, String, String, String) {
    let workspace = Workspace::with_terminal(terminal);
    let space = workspace.spaces[0].id.clone();
    let tab = workspace.spaces[0].tabs[0].id.clone();
    let pane = workspace.spaces[0].tabs[0].focus.clone();
    (workspace, space, tab, pane)
}

fn render_text(
    facts: &SidebarFacts<'_>,
    width: u16,
    height: u16,
    active_tab: usize,
) -> Vec<String> {
    draw_sidebar(
        facts,
        width,
        height,
        active_tab,
        sidebar::DEFAULT_SECTION_SPLIT,
        &mut sidebar::Scroll::default(),
    )
    .0
}

fn draw_sidebar(
    facts: &SidebarFacts<'_>,
    width: u16,
    height: u16,
    active_tab: usize,
    split: f32,
    scroll: &mut sidebar::Scroll,
) -> (Vec<String>, Hits) {
    let (rows, _, hits) = draw_sidebar_full(facts, width, height, active_tab, split, scroll, None);
    (rows, hits)
}

fn draw_sidebar_full(
    facts: &SidebarFacts<'_>,
    width: u16,
    height: u16,
    active_tab: usize,
    split: f32,
    scroll: &mut sidebar::Scroll,
    endpoints: Option<(&[EndpointState], &ClientEndpointId)>,
) -> (Vec<String>, ratatui::buffer::Buffer, Hits) {
    let backend = TestBackend::new(width, height);
    let mut terminal = RatatuiTerminal::new(backend).expect("terminal");
    let mut hits = Hits::default();
    terminal
        .draw(|frame| {
            hits = sidebar::render(
                frame,
                frame.area(),
                facts,
                active_tab,
                split,
                scroll,
                endpoints,
            );
        })
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let rows = (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer.cell((x, y)).map(|cell| cell.symbol()).unwrap_or(" "))
                .collect()
        })
        .collect();
    (rows, buffer, hits)
}

fn main() {
    let mut failures = 0;
    let theme = Palette::default();
    let now = Instant::now();
    let empty_records = BTreeMap::new();
    let empty_git = GitBoard::new();
    let config = SidebarConfig::default();

    // 2.1 默认行组成与空行不占位
    let (workspace, _space, _tab, pane) = one_space("t7");
    let board = board_with(&[(&pane, Some(Agent::Claude), AgentState::Working)]);
    let facts = make_facts(
        &workspace,
        0,
        &board,
        &empty_git,
        true,
        now,
        &empty_records,
        &theme,
        &config,
    );
    let rows = sidebar::rows(&facts, WIDE);
    check(
        &mut failures,
        "2.1 space 区默认两行中无分支/状态的一行不占位",
        rows.spaces.len() == 1 && line_text(&rows.spaces[0]) == " ● 1",
    );
    check(
        &mut failures,
        "2.1 单个自动命名的 tab 只显示状态、space 与 agent",
        rows.agents.len() == 2
            && line_text(&rows.agents[0]) == " ● 1"
            && line_text(&rows.agents[1]) == "   claude",
    );

    let shell_board = AgentBoard::new();
    let shell_facts = make_facts(
        &workspace,
        0,
        &shell_board,
        &empty_git,
        true,
        now,
        &empty_records,
        &theme,
        &config,
    );
    check(
        &mut failures,
        "2.1 未识别 agent 的 pane 不进 agent 区",
        sidebar::rows(&shell_facts, WIDE).agents.is_empty(),
    );

    let mut agent_only = SidebarConfig::default();
    agent_only.agents.rows = vec![vec![plain(SidebarTokenKind::Agent)]];
    let agent_only_facts = make_facts(
        &workspace,
        0,
        &shell_board,
        &empty_git,
        true,
        now,
        &empty_records,
        &theme,
        &agent_only,
    );
    check(
        &mut failures,
        "2.1 整行 token 全无值时该行完全消失",
        sidebar::rows(&agent_only_facts, WIDE).agents.is_empty(),
    );

    // 2.1 row_gap
    let mut gapped = Workspace::with_terminal("g1");
    let first_space = gapped.spaces[0].id.clone();
    gapped.rename_space(&first_space, "alpha").unwrap();
    gapped.new_space("beta", "g2", None);
    let mut gap_config = SidebarConfig::default();
    gap_config.spaces.rows = vec![vec![plain(SidebarTokenKind::Workspace)]];
    gap_config.spaces.row_gap = 1;
    let gap_facts = make_facts(
        &gapped,
        0,
        &shell_board,
        &empty_git,
        true,
        now,
        &empty_records,
        &theme,
        &gap_config,
    );
    let gap_rows = sidebar::rows(&gap_facts, WIDE);
    check(
        &mut failures,
        "2.1 row_gap 在相邻 space 行组之间留一个空行",
        gap_rows.spaces.len() == 3
            && line_text(&gap_rows.spaces[0]) == " alpha"
            && line_text(&gap_rows.spaces[1]).is_empty()
            && line_text(&gap_rows.spaces[2]) == " beta",
    );

    // 2.1 高度不足按顺序截断
    let mut many = Workspace::with_terminal("h1");
    let first = many.spaces[0].id.clone();
    many.rename_space(&first, "alpha").unwrap();
    for (label, terminal) in [
        ("beta", "h2"),
        ("gamma", "h3"),
        ("delta", "h4"),
        ("echo", "h5"),
    ] {
        many.new_space(label, terminal, None);
    }
    let mut short_config = SidebarConfig::default();
    short_config.spaces.rows = vec![vec![plain(SidebarTokenKind::Workspace)]];
    short_config.agents.rows = vec![vec![plain(SidebarTokenKind::Workspace)]];
    short_config.spaces.row_gap = 1;
    short_config.agents.row_gap = 1;
    let agent_panes: Vec<_> = many
        .spaces
        .iter()
        .map(|space| {
            (
                space.tabs[0].focus.as_str(),
                Some(Agent::Claude),
                AgentState::Working,
            )
        })
        .collect();
    let many_board = board_with(&agent_panes);
    let short_facts = make_facts(
        &many,
        0,
        &many_board,
        &empty_git,
        true,
        now,
        &empty_records,
        &theme,
        &short_config,
    );
    let short = render_text(&short_facts, 24, 6, 0);
    check(
        &mut failures,
        "2.1 两区正文高度为零时保留 footer 和分隔线",
        short[2].contains("new")
            && short[3].contains("─")
            && !short.iter().any(|row| row.contains("alpha")),
    );
    let mut scroll = sidebar::Scroll::default();
    let (_, initial) = draw_sidebar(&short_facts, 26, 16, 0, 0.5, &mut scroll);
    *scroll.offset(SidebarRegion::Agents) = 2;
    let (moved_rows, moved) = draw_sidebar(&short_facts, 26, 16, 0, 0.5, &mut scroll);
    let beta_key = AgentGroupKey {
        endpoint: None,
        space: many.spaces[1].id.clone(),
    };
    check(
        &mut failures,
        "3.1 两区同时溢出时各有 scrollbar，agent 滚动只移动本区行组",
        initial.sidebar_spaces_viewport.unwrap().scrollbar.is_some()
            && initial.sidebar_agents_viewport.unwrap().scrollbar.is_some()
            && initial.sidebar_spaces == moved.sidebar_spaces
            && moved_rows[11].contains("beta")
            && moved_rows[12].contains("1 working")
            && moved.surface_at(1, 11) == Surface::SidebarAgentGroup(beta_key.clone())
            && moved.surface_at(1, 12) == Surface::SidebarAgentGroup(beta_key.clone())
            && moved.surface_at(1, 13) == Surface::Empty,
    );
    *scroll.offset(SidebarRegion::Spaces) = 2;
    let (resized_rows, resized) = draw_sidebar(&short_facts, 18, 16, 0, 0.625, &mut scroll);
    check(
        &mut failures,
        "3.1 移动分隔线和改宽后夹紧 space 偏移，按绘制行命中",
        resized.sidebar_spaces_viewport.unwrap().metrics.offset == 1
            && resized.sidebar_agents_viewport.unwrap().metrics.offset == 2
            && resized_rows[2].contains("beta")
            && resized_rows[13].contains("beta")
            && resized_rows[14].contains("1 working")
            && resized.surface_at(1, 2) == Surface::SidebarSpace(many.spaces[1].id.clone())
            && resized.surface_at(1, 13) == Surface::SidebarAgentGroup(beta_key.clone())
            && resized.surface_at(1, 14) == Surface::SidebarAgentGroup(beta_key)
            && resized.surface_at(16, 2) == Surface::SidebarScrollbar(SidebarRegion::Spaces)
            && resized.surface_at(1, 10) == Surface::SidebarSplitter
            && resized.surface_at(16, 15) == Surface::SidebarToggle,
    );

    // 2.2 内置 token 取值
    let (mut builtin_ws, builtin_space, builtin_tab, builtin_pane) = one_space("box/t7");
    builtin_ws.rename_tab(&builtin_space, &builtin_tab, "build").unwrap();
    builtin_ws
        .set_pane_label(&builtin_space, &builtin_tab, &builtin_pane, "mypane")
        .unwrap();
    let builtin_board = board_with(&[(&builtin_pane, Some(Agent::Claude), AgentState::Idle)]);
    let mut records = BTreeMap::new();
    records.insert(
        "box/t7".to_string(),
        record(
            "box/t7",
            "\u{1b}[1;32mBuild\u{1b}[0m",
            &[("context", "42%")],
        ),
    );
    let mut builtin_config = SidebarConfig::default();
    builtin_config.agents.rows = vec![vec![
        plain(SidebarTokenKind::StateIcon),
        plain(SidebarTokenKind::StateText),
        plain(SidebarTokenKind::Machine),
        plain(SidebarTokenKind::Workspace),
        plain(SidebarTokenKind::Tab),
        plain(SidebarTokenKind::Pane),
        plain(SidebarTokenKind::Agent),
        plain(SidebarTokenKind::TerminalTitle),
        plain(SidebarTokenKind::TerminalTitleStripped),
    ]];
    let builtin_facts = make_facts(
        &builtin_ws,
        0,
        &builtin_board,
        &empty_git,
        true,
        now,
        &records,
        &theme,
        &builtin_config,
    );
    let builtin_rows = sidebar::rows(&builtin_facts, WIDE);
    let text = line_text(&builtin_rows.agents[0]);
    check(
        &mut failures,
        "2.2 内置 token 逐个取值",
        text.contains("○ idle · box · 1 · build · mypane · claude")
            && text.contains("\u{1b}[1;32mBuild\u{1b}[0m")
            && text.contains("Build"),
    );
    check(
        &mut failures,
        "2.2 terminal_title_stripped 去掉 ESC/CSI 后为纯文本",
        builtin_rows.agents[0]
            .spans
            .iter()
            .any(|span| span.content.as_ref() == "Build"),
    );

    let mut machine_config = SidebarConfig::default();
    machine_config.agents.rows = vec![vec![plain(SidebarTokenKind::Machine)]];
    let local_facts = make_facts(
        &workspace,
        0,
        &shell_board,
        &empty_git,
        true,
        now,
        &empty_records,
        &theme,
        &machine_config,
    );
    check(
        &mut failures,
        "2.2 本机地址没有机器前缀时 machine 省略",
        sidebar::rows(&local_facts, WIDE).agents.is_empty(),
    );
    let remote_facts = make_facts(
        &builtin_ws,
        0,
        &builtin_board,
        &empty_git,
        true,
        now,
        &records,
        &theme,
        &machine_config,
    );
    let remote_rows = sidebar::rows(&remote_facts, WIDE);
    check(
        &mut failures,
        "2.2 带机器前缀的地址显示 machine",
        remote_rows.agents.len() == 1 && line_text(&remote_rows.agents[0]) == " box",
    );

    let mut pane_config = SidebarConfig::default();
    pane_config.agents.rows = vec![vec![plain(SidebarTokenKind::Pane)]];
    let (unlabeled_ws, _, _, unlabeled_pane) = one_space("t7");
    let unlabeled_board = board_with(&[(&unlabeled_pane, Some(Agent::Claude), AgentState::Idle)]);
    let pane_facts = make_facts(
        &unlabeled_ws,
        0,
        &unlabeled_board,
        &empty_git,
        true,
        now,
        &empty_records,
        &theme,
        &pane_config,
    );
    check(
        &mut failures,
        "2.2 没有 pane 标签时取 pane 标识",
        sidebar::rows(&pane_facts, WIDE).agents[0]
            .spans
            .iter()
            .any(|span| span.content.as_ref() == unlabeled_pane),
    );

    // 2.3 branch 与 git_status
    let (mut git_ws, git_space, git_tab, git_pane) = one_space("g1");
    let git_pane2 = git_ws.split(&git_space, &git_tab, Dir::H, "g2").unwrap();
    let mut git_config = SidebarConfig::default();
    git_config.spaces.rows = vec![vec![
        plain(SidebarTokenKind::Branch),
        plain(SidebarTokenKind::GitStatus),
    ]];
    let mut same = GitBoard::new();
    same.set_place(
        &git_pane,
        Some(PanePlace {
            cwd: "/repo/a".to_string(),
            machine: None,
        }),
    );
    same.set_place(
        &git_pane2,
        Some(PanePlace {
            cwd: "/repo/a".to_string(),
            machine: None,
        }),
    );
    same.request_now(&git_pane, now);
    let request = same.next(now).expect("probe");
    same.finish(&request, Ok(repo("/repo", "main", 2, 1)));
    let same_facts = make_facts(
        &git_ws,
        0,
        &shell_board,
        &same,
        true,
        now,
        &empty_records,
        &theme,
        &git_config,
    );
    let same_rows = sidebar::rows(&same_facts, WIDE);
    check(
        &mut failures,
        "2.3 领先 2 落后 1 显示 main 与 ↑2 ↓1",
        same_rows.spaces.len() == 1 && line_text(&same_rows.spaces[0]) == " main ↑2 ↓1",
    );
    check(
        &mut failures,
        "2.5 ↑ 用 agent_done、↓ 用 agent_blocked",
        span_style(&same_rows.spaces[0], "↑2").map(|style| style.fg) == Some(Some(theme.green))
            && span_style(&same_rows.spaces[0], "↓1").map(|style| style.fg)
                == Some(Some(theme.red)),
    );

    for (ahead, behind, expected) in [(2, 0, "main ↑2"), (0, 1, "main ↓1"), (0, 0, "main")] {
        let board = repo_board(
            &[git_pane.as_str(), git_pane2.as_str()],
            repo("/repo", "main", ahead, behind),
            now,
        );
        let facts = make_facts(
            &git_ws,
            0,
            &shell_board,
            &board,
            true,
            now,
            &empty_records,
            &theme,
            &git_config,
        );
        let target = format!(" {expected}");
        check(
            &mut failures,
            &format!("2.3 领先 {ahead} 落后 {behind} 显示 {expected}"),
            line_text(&sidebar::rows(&facts, WIDE).spaces[0]) == target,
        );
    }

    let cross = cross_board(&git_pane, &git_pane2, now);
    let cross_facts = make_facts(
        &git_ws,
        0,
        &shell_board,
        &cross,
        true,
        now,
        &empty_records,
        &theme,
        &git_config,
    );
    check(
        &mut failures,
        "2.3 跨仓库 space 的 branch 与 git_status 一起省略",
        sidebar::rows(&cross_facts, WIDE).spaces.is_empty(),
    );
    let disabled_facts = make_facts(
        &git_ws,
        0,
        &shell_board,
        &same,
        false,
        now,
        &empty_records,
        &theme,
        &git_config,
    );
    check(
        &mut failures,
        "2.3 git 关闭时 branch 与 git_status 一起省略",
        sidebar::rows(&disabled_facts, WIDE).spaces.is_empty(),
    );

    // 2.4 自定义 token
    let (custom_ws, _custom_space, _custom_tab, custom_pane) = one_space("t7");
    let mut label_records = BTreeMap::new();
    label_records.insert("t7".to_string(), record("t7", "", &[("context", "42%")]));
    let mut custom_config = SidebarConfig::default();
    custom_config.agents.rows = vec![vec![custom("context")]];
    let custom_board = board_with(&[(&custom_pane, Some(Agent::Claude), AgentState::Idle)]);
    let custom_facts = make_facts(
        &custom_ws,
        0,
        &custom_board,
        &empty_git,
        true,
        now,
        &label_records,
        &theme,
        &custom_config,
    );
    check(
        &mut failures,
        "2.4 $context 取终端标签值",
        line_text(&sidebar::rows(&custom_facts, WIDE).agents[0]) == " 42%",
    );
    let cleared_facts = make_facts(
        &custom_ws,
        0,
        &shell_board,
        &empty_git,
        true,
        now,
        &empty_records,
        &theme,
        &custom_config,
    );
    check(
        &mut failures,
        "2.4 标签删键后 token 省略",
        sidebar::rows(&cleared_facts, WIDE).agents.is_empty(),
    );
    let mut empty_label_records = BTreeMap::new();
    empty_label_records.insert("t7".to_string(), record("t7", "", &[("context", "")]));
    let empty_label_facts = make_facts(
        &custom_ws,
        0,
        &shell_board,
        &empty_git,
        true,
        now,
        &empty_label_records,
        &theme,
        &custom_config,
    );
    check(
        &mut failures,
        "2.4 标签值为空串时 token 省略",
        sidebar::rows(&empty_label_facts, WIDE).agents.is_empty(),
    );
    let mut space_custom_config = SidebarConfig::default();
    space_custom_config.spaces.rows =
        vec![vec![plain(SidebarTokenKind::Workspace), custom("context")]];
    let space_custom_facts = make_facts(
        &custom_ws,
        0,
        &shell_board,
        &empty_git,
        true,
        now,
        &label_records,
        &theme,
        &space_custom_config,
    );
    check(
        &mut failures,
        "2.4 space 行的 $自定义 token 恒无值",
        line_text(&sidebar::rows(&space_custom_facts, WIDE).spaces[0]) == " 1",
    );

    // 2.5 样式与规则
    let mut style_config = SidebarConfig::default();
    style_config.spaces.rows = vec![vec![styled(
        SidebarTokenKind::Workspace,
        Some(Color::Red),
        Some(true),
        None,
        Vec::new(),
    )]];
    let style_facts = make_facts(
        &workspace,
        0,
        &shell_board,
        &empty_git,
        true,
        now,
        &empty_records,
        &theme,
        &style_config,
    );
    let style_rows = sidebar::rows(&style_facts, WIDE);
    let workspace_style = span_style(&style_rows.spaces[0], "1").expect("workspace span");
    check(
        &mut failures,
        "2.5 workspace 的表格 fg/bold 逐字段覆盖",
        workspace_style.fg == Some(Color::Red)
            && workspace_style.add_modifier.contains(Modifier::BOLD),
    );

    let mut rule_config = SidebarConfig::default();
    rule_config.agents.rows = vec![vec![styled(
        SidebarTokenKind::Custom("context".to_string()),
        None,
        None,
        Some(true),
        vec![
            rule(
                SidebarCondition::GreaterThan(80.0),
                SidebarTokenStyle {
                    fg: Some(Color::Red),
                    ..SidebarTokenStyle::default()
                },
                false,
            ),
            rule(
                SidebarCondition::LessThan(20.0),
                SidebarTokenStyle {
                    fg: Some(Color::Green),
                    ..SidebarTokenStyle::default()
                },
                false,
            ),
        ],
    )]];
    for (value, expected) in [
        ("85", Color::Red),
        ("10", Color::Green),
        ("50", theme.overlay0),
    ] {
        let mut records = BTreeMap::new();
        records.insert("t7".to_string(), record("t7", "", &[("context", value)]));
        let facts = make_facts(
            &custom_ws,
            0,
            &custom_board,
            &empty_git,
            true,
            now,
            &records,
            &theme,
            &rule_config,
        );
        let rows = sidebar::rows(&facts, WIDE);
        let style = span_style(&rows.agents[0], value).expect("value span");
        check(
            &mut failures,
            &format!("2.5 规则对值 {value} 取色"),
            style.fg == Some(expected),
        );
    }

    let mut first_match_config = SidebarConfig::default();
    first_match_config.agents.rows = vec![vec![styled(
        SidebarTokenKind::Custom("context".to_string()),
        None,
        None,
        None,
        vec![
            rule(
                SidebarCondition::GreaterThan(60.0),
                SidebarTokenStyle {
                    fg: Some(Color::Red),
                    ..SidebarTokenStyle::default()
                },
                false,
            ),
            rule(
                SidebarCondition::GreaterThan(80.0),
                SidebarTokenStyle {
                    fg: Some(Color::Blue),
                    ..SidebarTokenStyle::default()
                },
                false,
            ),
        ],
    )]];
    let mut first_match_records = BTreeMap::new();
    first_match_records.insert("t7".to_string(), record("t7", "", &[("context", "85")]));
    let first_match_facts = make_facts(
        &custom_ws,
        0,
        &custom_board,
        &empty_git,
        true,
        now,
        &first_match_records,
        &theme,
        &first_match_config,
    );
    check(
        &mut failures,
        "2.5 规则按顺序取第一条命中",
        span_style(&sidebar::rows(&first_match_facts, WIDE).agents[0], "85").map(|style| style.fg)
            == Some(Some(Color::Red)),
    );

    let mut hide_config = SidebarConfig::default();
    hide_config.agents.rows = vec![vec![
        plain(SidebarTokenKind::StateIcon),
        styled(
            SidebarTokenKind::Custom("status".to_string()),
            None,
            None,
            None,
            vec![rule(
                SidebarCondition::Equals("idle".to_string()),
                SidebarTokenStyle::default(),
                true,
            )],
        ),
    ]];
    let mut hide_records = BTreeMap::new();
    hide_records.insert("t7".to_string(), record("t7", "", &[("status", "idle")]));
    let hide_board = board_with(&[(&custom_pane, Some(Agent::Claude), AgentState::Working)]);
    let hide_facts = make_facts(
        &custom_ws,
        0,
        &hide_board,
        &empty_git,
        true,
        now,
        &hide_records,
        &theme,
        &hide_config,
    );
    let hide_rows = sidebar::rows(&hide_facts, WIDE);
    check(
        &mut failures,
        "2.5 hide 规则的 token 不绘制，其余 token 照常拼接",
        line_text(&hide_rows.agents[0]) == " ●",
    );

    // 2.6 分隔与宽度分配
    let (mut separator_ws, separator_space, _separator_tab, separator_pane) = one_space("t7");
    separator_ws.new_tab_named(&separator_space, None, "t8").unwrap();
    let mut separator_config = SidebarConfig::default();
    separator_config.agents.rows = vec![vec![
        plain(SidebarTokenKind::StateIcon),
        plain(SidebarTokenKind::Workspace),
        plain(SidebarTokenKind::Tab),
    ]];
    let separator_board =
        board_with(&[(&separator_pane, Some(Agent::Claude), AgentState::Working)]);
    let separator_facts = make_facts(
        &separator_ws,
        0,
        &separator_board,
        &empty_git,
        true,
        now,
        &empty_records,
        &theme,
        &separator_config,
    );
    check(
        &mut failures,
        "2.6 状态标记后用单空格，其余用 ·",
        line_text(&sidebar::rows(&separator_facts, WIDE).agents[0]) == " ● 1 · 1",
    );

    let mut git_separator_config = SidebarConfig::default();
    git_separator_config.spaces.rows = vec![vec![
        plain(SidebarTokenKind::Workspace),
        plain(SidebarTokenKind::GitStatus),
    ]];
    let git_separator_facts = make_facts(
        &git_ws,
        0,
        &shell_board,
        &same,
        true,
        now,
        &empty_records,
        &theme,
        &git_separator_config,
    );
    check(
        &mut failures,
        "2.6 git_status 前用单空格",
        line_text(&sidebar::rows(&git_separator_facts, WIDE).spaces[0]) == " 1 ↑2 ↓1",
    );

    let mut width_config = SidebarConfig::default();
    width_config.agents.rows = vec![vec![
        plain(SidebarTokenKind::StateIcon),
        plain(SidebarTokenKind::Agent),
        custom("context"),
    ]];
    let mut width_records = BTreeMap::new();
    width_records.insert(
        "t7".to_string(),
        record("t7", "", &[("context", "42k/200k")]),
    );
    let width_board = board_with(&[(&custom_pane, Some(Agent::OpenCode), AgentState::Working)]);
    let width_facts = make_facts(
        &custom_ws,
        0,
        &width_board,
        &empty_git,
        true,
        now,
        &width_records,
        &theme,
        &width_config,
    );
    for width in [12u16, 20, 26] {
        let lines = sidebar::section_lines(&width_facts, SidebarRegion::Agents, 0, width);
        let fits = lines
            .iter()
            .all(|line| line_width(line) <= usize::from(width));
        check(
            &mut failures,
            &format!("2.6 宽度 {width} 时 agent 行不溢出且状态标记仍在"),
            fits && line_text(&lines[0]).contains('●'),
        );
    }

    let mut git_width_config = SidebarConfig::default();
    git_width_config.spaces.rows = vec![vec![
        plain(SidebarTokenKind::Branch),
        plain(SidebarTokenKind::GitStatus),
    ]];
    let long_board = repo_board(
        &[git_pane.as_str(), git_pane2.as_str()],
        repo("/repo", "feature-branch-long", 2, 1),
        now,
    );
    let long_facts = make_facts(
        &git_ws,
        0,
        &shell_board,
        &long_board,
        true,
        now,
        &empty_records,
        &theme,
        &git_width_config,
    );
    for width in [12u16, 20, 26] {
        let lines = sidebar::section_lines(&long_facts, SidebarRegion::Spaces, 0, width);
        let text = line_text(&lines[0]);
        check(
            &mut failures,
            &format!("2.6 宽度 {width} 时 git_status 始终保留且不溢出"),
            line_width(&lines[0]) <= usize::from(width) && text.contains('↑') && text.contains('↓'),
        );
    }

    let wide_rows = sidebar::rows(&width_facts, 26);
    let narrow_rows = sidebar::rows(&width_facts, 20);
    let wide_line = line_text(&wide_rows.agents[0]);
    let narrow_line = line_text(&narrow_rows.agents[0]);
    check(
        &mut failures,
        "2.6 同一行在 26 列保留 agent 名，在 20 列省略并按剩余宽度截断",
        wide_line.contains("opencode")
            && !narrow_line.contains("opencode")
            && narrow_line.contains("42k/200k")
            && line_width(&wide_rows.agents[0]) <= 26
            && line_width(&narrow_rows.agents[0]) <= 20,
    );

    // footer 的注意力点：有可用更新时 `● ` 紧贴在 `menu` 左侧两列，无更新时只有 `menu`。
    let footer_ws = Workspace::with_terminal("t1");
    let footer_space = footer_ws.spaces[0].id.clone();
    let footer_tab = footer_ws.space(&footer_space).unwrap().tabs[0].id.clone();
    let footer_pane = footer_ws
        .tab(&footer_space, &footer_tab)
        .unwrap()
        .focus
        .clone();
    let footer_board = AgentBoard::new();
    let footer_git = GitBoard::new();
    let footer_config = SidebarConfig::default();
    let plain_facts = make_facts(
        &footer_ws,
        0,
        &footer_board,
        &footer_git,
        false,
        Instant::now(),
        &empty_records,
        &theme,
        &footer_config,
    );
    let plain_rows = render_text(&plain_facts, 26, 20, 0);
    let plain_footer = &plain_rows[plain_rows
        .iter()
        .position(|row| row.contains("menu"))
        .expect("menu row")];
    check(
        &mut failures,
        "1.4 无更新时 footer 只有 new 与 menu",
        plain_footer.contains(" new")
            && plain_footer.contains("menu")
            && !plain_footer.contains('●'),
    );
    let mut attention_facts = plain_facts;
    attention_facts.menu_attention = true;
    let attention_rows = render_text(&attention_facts, 26, 20, 0);
    let attention_footer = &attention_rows[attention_rows
        .iter()
        .position(|row| row.contains("menu"))
        .expect("menu row")];

    check(
        &mut failures,
        "1.4 有更新时 menu 前出现 accent 注意力点",
        attention_footer.contains("● menu") && attention_footer.find("● menu").unwrap() + 6 == 25,
    );
    let _ = footer_pane;

    // 2.3 agents 分组树：默认紧凑单行、聚合图标、空 space 省略、单 agent 建组
    let mut tree_ws = Workspace::with_terminal("ta1");
    let sp_a = tree_ws.spaces[0].id.clone();
    tree_ws.rename_space(&sp_a, "hertc").unwrap();
    let tab_a1 = tree_ws.spaces[0].tabs[0].id.clone();
    let pane_a1 = tree_ws.spaces[0].tabs[0].focus.clone();
    tree_ws.rename_tab(&sp_a, &tab_a1, "dev").unwrap();
    let pane_a2 = tree_ws.split(&sp_a, &tab_a1, Dir::H, "ta2").unwrap();
    let (sp_b, _, pane_b1) = tree_ws.new_space("api", "tb1", None);
    let (sp_empty, _, _) = tree_ws.new_space("empty", "tc1", None);
    let (_sp_d, _, pane_d1) = tree_ws.new_space("docs", "td1", None);
    let make_tree_board = || {
        board_with(&[
            (&pane_a1, Some(Agent::Claude), AgentState::Working),
            (&pane_a2, Some(Agent::Codex), AgentState::Idle),
            (&pane_b1, Some(Agent::Claude), AgentState::Blocked),
            (&pane_d1, Some(Agent::OpenCode), AgentState::Idle),
        ])
    };
    let tree_board = make_tree_board();
    let tree_config = SidebarConfig::default();
    let tree_facts = make_facts(
        &tree_ws,
        0,
        &tree_board,
        &empty_git,
        false,
        now,
        &empty_records,
        &theme,
        &tree_config,
    );
    let mut tree_scroll = sidebar::Scroll::default();
    let (tree_rows, tree_buf, tree_hits) =
        draw_sidebar_full(&tree_facts, 26, 24, 0, 0.35, &mut tree_scroll, None);
    let agents_start = tree_hits.sidebar_agents_viewport.unwrap().body.y as usize;
    let agents_slice = &tree_rows[agents_start..agents_start + 8];
    let key_a = AgentGroupKey {
        endpoint: None,
        space: sp_a.clone(),
    };
    let key_b = AgentGroupKey {
        endpoint: None,
        space: sp_b.clone(),
    };
    check(
        &mut failures,
        "2.3 默认分组两行组头只展开活动 space，子项保持紧凑单行且空 space 不显示",
        agents_slice[0].contains("hertc")
            && agents_slice[0].contains('▾')
            && agents_slice[1].contains("1 working · 1 idle")
            && agents_slice[2].contains("├─")
            && agents_slice[2].contains("dev · claude")
            && agents_slice[3].contains("└─")
            && agents_slice[3].contains("dev · codex")
            && agents_slice[4].contains("api")
            && agents_slice[4].contains('▸')
            && agents_slice[5].contains("1 blocked")
            && agents_slice[6].contains("docs")
            && agents_slice[6].contains('▸')
            && agents_slice[7].contains("1 idle")
            && !tree_rows[agents_start..].iter().any(|row| row.contains("empty"))
            && tree_hits.surface_at(5, agents_start as u16)
                == Surface::SidebarAgentGroup(key_a.clone())
            && tree_hits.surface_at(5, (agents_start + 1) as u16)
                == Surface::SidebarAgentGroup(key_a.clone())
            && tree_hits.surface_at(5, (agents_start + 2) as u16)
                == Surface::SidebarAgent(pane_a1.clone())
            && tree_hits.surface_at(5, (agents_start + 4) as u16)
                == Surface::SidebarAgentGroup(key_b.clone())
            && tree_hits.surface_at(5, (agents_start + 5) as u16)
                == Surface::SidebarAgentGroup(key_b.clone()),
    );
    // 单 tab 无自定义名时省略 tab token
    tree_scroll.toggle_agent_group(key_b.clone());
    let (both_rows, _, both_hits) =
        draw_sidebar_full(&tree_facts, 26, 24, 0, 0.35, &mut tree_scroll, None);
    let b_header_y = agents_start + 4;
    let b_child_y = agents_start + 6;
    check(
        &mut failures,
        "2.3 手动展开非当前组不收起原组，无自定义 tab 名时省略 tab",
        both_rows[agents_start].contains("hertc")
            && both_rows[agents_start].contains('▾')
            && both_rows[b_header_y].contains("api")
            && both_rows[b_header_y].contains('▾')
            && both_rows[b_header_y + 1].contains("1 blocked")
            && both_rows[b_child_y].contains("└─")
            && both_rows[b_child_y].contains("claude")
            && !both_rows[b_child_y].contains(" · ")
            && both_hits.surface_at(5, b_child_y as u16)
                == Surface::SidebarAgent(pane_b1.clone()),
    );
    // 聚合最高优先级 state_icon：api 的 blocked 为 red
    let api_icon_fg = tree_buf.cell((1, (agents_start + 4) as u16)).map(|c| c.fg);
    check(
        &mut failures,
        "2.3 组头 state_icon 按组内最高优先级着色",
        api_icon_fg == Some(theme.red),
    );
    // 切换到 space B：自动收起 A，只展开 B，聚焦子项获 active_row_bg
    let facts_b = make_facts(
        &tree_ws,
        1,
        &tree_board,
        &empty_git,
        false,
        now,
        &empty_records,
        &theme,
        &tree_config,
    );
    let (b_rows, b_buf, _) =
        draw_sidebar_full(&facts_b, 26, 24, 0, 0.35, &mut tree_scroll, None);
    check(
        &mut failures,
        "2.3 切换活动 space 后原组自动收起、新组展开且子项高亮",
        b_rows[agents_start].contains("hertc")
            && b_rows[agents_start].contains('▸')
            && b_rows[agents_start + 2].contains("api")
            && b_rows[agents_start + 2].contains('▾')
            && b_rows[agents_start + 3].contains("1 blocked")
            && b_rows[agents_start + 4].contains("└─")
            && b_buf
                .cell((5, (agents_start + 4) as u16))
                .map(|c| c.bg)
                == Some(theme.active_row_bg),
    );
    // 手动折叠当前活动组 B：保持折叠且两行组头整体承接 active_row_bg
    tree_scroll.toggle_agent_group(key_b.clone());
    let (folded_rows, folded_buf, _) =
        draw_sidebar_full(&facts_b, 26, 24, 0, 0.35, &mut tree_scroll, None);
    let (folded_again, _, _) =
        draw_sidebar_full(&facts_b, 26, 24, 0, 0.35, &mut tree_scroll, None);
    check(
        &mut failures,
        "2.3 手动折叠当前活动组后不弹回且两行组头整体承接 active_row_bg",
        folded_rows[agents_start + 2].contains("api")
            && folded_rows[agents_start + 2].contains('▸')
            && folded_again[agents_start + 2].contains('▸')
            && !folded_rows[agents_start + 4].contains("└─")
            && folded_buf
                .cell((5, (agents_start + 2) as u16))
                .map(|c| c.bg)
                == Some(theme.active_row_bg)
            && folded_buf
                .cell((5, (agents_start + 3) as u16))
                .map(|c| c.bg)
                == Some(theme.active_row_bg),
    );
    // 切到空 space C：全部可见分组收起；再切回 A：A 重新自动展开
    let facts_empty = make_facts(
        &tree_ws,
        2,
        &tree_board,
        &empty_git,
        false,
        now,
        &empty_records,
        &theme,
        &tree_config,
    );
    let (empty_rows, _, _) =
        draw_sidebar_full(&facts_empty, 26, 24, 0, 0.35, &mut tree_scroll, None);
    let (back_a_rows, _, _) =
        draw_sidebar_full(&tree_facts, 26, 24, 0, 0.35, &mut tree_scroll, None);
    check(
        &mut failures,
        "2.3 切入空 space 全部收起，切回含 agent 的 space 自动展开",
        !empty_rows[agents_start..agents_start + 6]
            .iter()
            .any(|row| row.contains('▾') || row.contains("├─") || row.contains("└─"))
            && back_a_rows[agents_start].contains("hertc")
            && back_a_rows[agents_start].contains('▾')
            && back_a_rows[agents_start + 2].contains("├─"),
    );
    let _ = sp_empty;

    // 2.3 自动定位 reveal：滚动视口较短时切到靠后的 space 自动滚入可见区
    let mut reveal_scroll = sidebar::Scroll::default();
    let _ = draw_sidebar(&tree_facts, 26, 16, 0, 0.5, &mut reveal_scroll);
    let facts_d = make_facts(
        &tree_ws,
        3,
        &tree_board,
        &empty_git,
        false,
        now,
        &empty_records,
        &theme,
        &tree_config,
    );
    let (reveal_rows, _, reveal_hits) =
        draw_sidebar_full(&facts_d, 26, 16, 0, 0.5, &mut reveal_scroll, None);
    let reveal_body = reveal_hits.sidebar_agents_viewport.unwrap().body;
    let visible_agents = &reveal_rows[reveal_body.y as usize..(reveal_body.y + reveal_body.h) as usize];
    check(
        &mut failures,
        "2.3 切到靠后的 space 时 agents viewport 自动滚动定位目标组与子项",
        visible_agents.iter().any(|row| row.contains("docs") && row.contains('▾'))
            && visible_agents.iter().any(|row| row.contains("opencode")),
    );

    // 2.3 自定义多行 rows 与 row_gap：组内不插 row_gap（树线连续）、组间留 row_gap
    let mut custom_tree_cfg = SidebarConfig::default();
    custom_tree_cfg.agents.rows = vec![
        vec![plain(SidebarTokenKind::StateIcon), plain(SidebarTokenKind::Tab)],
        vec![plain(SidebarTokenKind::Agent)],
    ];
    custom_tree_cfg.agents.rows_customized = true;
    custom_tree_cfg.agents.row_gap = 1;
    let custom_tree_facts = make_facts(
        &tree_ws,
        0,
        &tree_board,
        &empty_git,
        false,
        now,
        &empty_records,
        &theme,
        &custom_tree_cfg,
    );
    let mut custom_scroll = sidebar::Scroll::default();
    let (custom_rows, _, custom_hits) =
        draw_sidebar_full(&custom_tree_facts, 26, 28, 0, 0.3, &mut custom_scroll, None);
    let c_start = custom_hits.sidebar_agents_viewport.unwrap().body.y as usize;
    check(
        &mut failures,
        "2.3 自定义多行子项组内树线连续无 row_gap，组间保留 row_gap",
        custom_rows[c_start].contains("hertc")
            && custom_rows[c_start + 1].contains("1 working · 1 idle")
            && custom_rows[c_start + 2].contains("├─")
            && custom_rows[c_start + 2].contains("dev")
            && custom_rows[c_start + 3].contains("│")
            && custom_rows[c_start + 3].contains("claude")
            && custom_rows[c_start + 4].contains("└─")
            && custom_rows[c_start + 5].contains("codex")
            && custom_rows[c_start + 6][..25].trim().is_empty()
            && custom_rows[c_start + 7].contains("api"),
    );

    // 2.3 窄侧栏（18 列 + scrollbar）截断不溢出且保留图标与 ▸/▾
    let mut narrow_ws = Workspace::with_terminal("nw1");
    let nw_sp0 = narrow_ws.spaces[0].id.clone();
    narrow_ws
        .rename_space(&nw_sp0, "very-long-workspace-name-alpha")
        .unwrap();
    let nw_tab0 = narrow_ws.spaces[0].tabs[0].id.clone();
    narrow_ws
        .rename_tab(&nw_sp0, &nw_tab0, "super-long-tab-label")
        .unwrap();
    let mut nw_entries = vec![(
        narrow_ws.spaces[0].tabs[0].focus.clone(),
        Some(Agent::OpenCode),
        AgentState::Working,
    )];
    for idx in 1..=5 {
        let (_, _, p) = narrow_ws.new_space(
            &format!("very-long-workspace-name-{idx}"),
            &format!("nw{}", idx + 1),
            None,
        );
        nw_entries.push((p, Some(Agent::Claude), AgentState::Idle));
    }
    let nw_board = board_with(
        &nw_entries
            .iter()
            .map(|(p, a, s)| (p.as_str(), *a, *s))
            .collect::<Vec<_>>(),
    );
    let nw_facts = make_facts(
        &narrow_ws,
        0,
        &nw_board,
        &empty_git,
        false,
        now,
        &empty_records,
        &theme,
        &tree_config,
    );
    let mut nw_scroll = sidebar::Scroll::default();
    let (nw_rows, _, nw_hits) =
        draw_sidebar_full(&nw_facts, 18, 16, 0, 0.4, &mut nw_scroll, None);
    let nw_body = nw_hits.sidebar_agents_viewport.unwrap().body;
    let nw_y = nw_body.y as usize;
    check(
        &mut failures,
        "2.3 窄侧栏带滚动条时两行组头与子项截断不溢出并保留状态图标与折叠符号",
        nw_hits.sidebar_agents_viewport.unwrap().scrollbar.is_some()
            && nw_rows[nw_y].contains('●')
            && nw_rows[nw_y].contains('▾')
            && nw_rows[nw_y].ends_with('│')
            && nw_rows[nw_y + 1].contains("1 working")
            && nw_rows[nw_y + 1].ends_with('│')
            && nw_rows[nw_y + 2].contains("└─")
            && nw_rows[nw_y + 2].contains('●')
            && nw_rows[nw_y + 2].ends_with('│')
            && nw_rows[nw_y..nw_y + usize::from(nw_body.h)]
                .iter()
                .all(|row| UnicodeWidthStr::width(row.as_str()) == 18),
    );

    // 2.3 离线 DIM 缓存分组与多 endpoint 组头标识
    let remote_id = ClientEndpointId::Ssh(
        ProfileId::parse("0123456789abcdef0123456789abcdef".to_string()).unwrap(),
    );
    let (mut remote_ws, r_sp, _, r_p1) = one_space("rt1");
    remote_ws.rename_space(&r_sp, "remote-app").unwrap();
    let r_tab = remote_ws.spaces[0].tabs[0].id.clone();
    let r_p2 = remote_ws.split(&r_sp, &r_tab, Dir::H, "rt2").unwrap();
    let remote_board = board_with(&[
        (&r_p1, Some(Agent::Claude), AgentState::Blocked),
        (&r_p2, Some(Agent::Codex), AgentState::Idle),
    ]);
    let local_ep = EndpointState::disconnected(
        ClientEndpointId::Local,
        "local",
        Some(tree_ws.clone()),
        make_tree_board(),
    );
    let remote_ep = EndpointState::disconnected(
        remote_id.clone(),
        "box",
        Some(remote_ws),
        remote_board,
    );
    let endpoints = [local_ep, remote_ep];
    let mut fed_scroll = sidebar::Scroll::default();
    let (fed_rows, fed_buf, fed_hits) = draw_sidebar_full(
        &tree_facts,
        30,
        30,
        0,
        0.3,
        &mut fed_scroll,
        Some((&endpoints, &ClientEndpointId::Local)),
    );
    let remote_group_key = AgentGroupKey {
        endpoint: Some(remote_id.clone()),
        space: r_sp.clone(),
    };
    let remote_header_rect = fed_hits
        .sidebar_agent_groups
        .iter()
        .find(|(_, key)| key == &remote_group_key)
        .map(|(rect, _)| *rect);
    fed_scroll.toggle_agent_group(remote_group_key.clone());
    let (fed_exp_rows, fed_exp_buf, fed_exp_hits) = draw_sidebar_full(
        &tree_facts,
        30,
        30,
        0,
        0.3,
        &mut fed_scroll,
        Some((&endpoints, &ClientEndpointId::Local)),
    );
    let remote_header_y = remote_header_rect.map(|r| r.y).unwrap_or(0);
    let remote_header_dim = fed_buf
        .cell((2, remote_header_y))
        .is_some_and(|cell| cell.modifier.contains(Modifier::DIM) && cell.fg == theme.overlay0)
        && fed_buf
            .cell((4, remote_header_y + 1))
            .is_some_and(|cell| cell.modifier.contains(Modifier::DIM) && cell.fg == theme.overlay0);
    let remote_child_dim = fed_exp_buf
        .cell((6, remote_header_y + 2))
        .is_some_and(|cell| cell.modifier.contains(Modifier::DIM) && cell.fg == theme.overlay0);
    check(
        &mut failures,
        "2.3 多 endpoint 两行组头带标识且离线缓存分组以 DIM 展示并支持展开",
        remote_header_rect.is_some_and(|rect| rect.h == 2)
            && fed_rows[remote_header_y as usize].contains("box · remote-app")
            && fed_rows[remote_header_y as usize].contains('▸')
            && fed_rows[(remote_header_y + 1) as usize].contains("1 blocked · 1 idle")
            && remote_header_dim
            && fed_exp_rows[remote_header_y as usize].contains('▾')
            && fed_exp_rows[(remote_header_y + 2) as usize].contains("├─")
            && remote_child_dim
            && matches!(
                fed_exp_hits.surface_at(5, remote_header_y + 2),
                Surface::SidebarEndpointAgent(_)
            ),
    );

    // 2.3 priority 与自定义 sort agent_view 回退平铺，切回 grouped 重新收敛
    let mut prio_scroll = sidebar::Scroll::default();
    let _ = draw_sidebar(&tree_facts, 26, 24, 0, 0.35, &mut prio_scroll);
    prio_scroll.toggle_agent_group(key_b.clone());
    let mut prio_facts = make_facts(
        &tree_ws,
        0,
        &tree_board,
        &empty_git,
        false,
        now,
        &empty_records,
        &theme,
        &tree_config,
    );
    prio_facts.agent_panel_sort = AgentPanelSort::Priority;
    let (prio_rows, _, prio_hits) =
        draw_sidebar_full(&prio_facts, 26, 24, 0, 0.35, &mut prio_scroll, None);
    let prio_body = prio_hits.sidebar_agents_viewport.unwrap().body;
    let (back_grouped_rows, _, back_grouped_hits) =
        draw_sidebar_full(&tree_facts, 26, 24, 0, 0.35, &mut prio_scroll, None);
    check(
        &mut failures,
        "2.3 priority 回退平铺，切回 grouped 收敛为仅展开当前活动 space",
        prio_hits.sidebar_agent_groups.is_empty()
            && !prio_rows[prio_body.y as usize..(prio_body.y + prio_body.h) as usize]
                .iter()
                .any(|row| row.contains('▸') || row.contains('▾') || row.contains("├─"))
            && !back_grouped_hits.sidebar_agent_groups.is_empty()
            && back_grouped_rows[prio_body.y as usize].contains("hertc")
            && back_grouped_rows[prio_body.y as usize].contains('▾')
            && back_grouped_rows[prio_body.y as usize + 4].contains("api")
            && back_grouped_rows[prio_body.y as usize + 4].contains('▸'),
    );

    let mut view_ep = EndpointState::disconnected(
        ClientEndpointId::Local,
        "local",
        Some(tree_ws.clone()),
        make_tree_board(),
    );
    view_ep
        .set_agent_view(AgentViewSetParams {
            source: "test".to_string(),
            label: Some("sorted".to_string()),
            filter: None,
            sort: vec![AgentViewSort {
                field: AgentViewSortField::Builtin(AgentViewBuiltinSortField::Attention),
                order: AgentViewSortOrder::Desc,
            }],
        })
        .unwrap();
    let sorted_eps = [view_ep];
    let mut view_scroll = sidebar::Scroll::default();
    let (_, _, sorted_view_hits) = draw_sidebar_full(
        &tree_facts,
        26,
        24,
        0,
        0.35,
        &mut view_scroll,
        Some((&sorted_eps, &ClientEndpointId::Local)),
    );
    let mut filter_only_ep = EndpointState::disconnected(
        ClientEndpointId::Local,
        "local",
        Some(tree_ws.clone()),
        make_tree_board(),
    );
    filter_only_ep
        .set_agent_view(AgentViewSetParams {
            source: "test".to_string(),
            label: Some("blocked".to_string()),
            filter: Some(AgentViewFilter::Eq {
                field: AgentViewField::Builtin(AgentViewBuiltinField::Status),
                value: AgentViewValue::String("blocked".to_string()),
            }),
            sort: Vec::new(),
        })
        .unwrap();
    let filter_eps = [filter_only_ep];
    let (_, _, filter_view_hits) = draw_sidebar_full(
        &tree_facts,
        26,
        24,
        0,
        0.35,
        &mut view_scroll,
        Some((&filter_eps, &ClientEndpointId::Local)),
    );
    check(
        &mut failures,
        "2.3 带自定义 sort 的 agent_view 回退平铺，仅 filter 的 agent_view 保持分组",
        sorted_view_hits.sidebar_agent_groups.is_empty()
            && !sorted_view_hits.sidebar_agents.is_empty()
            && filter_view_hits.sidebar_agent_groups.len() == 1
            && filter_view_hits.sidebar_agent_groups[0].1.space == sp_b,
    );

    // 2.3 底部 Folder 预留隔离与 compact 侧栏平铺
    let mut folder_scroll = sidebar::Scroll::default();
    let (_, _, folder_hits) =
        draw_sidebar_full(&nw_facts, 26, 24, 0, 0.35, &mut folder_scroll, None);
    let folder_body = folder_hits.sidebar_agents_viewport.unwrap().body;
    let mut overlap_folder_hits = folder_hits.clone();
    overlap_folder_hits.sidebar_agent_groups.push((
        hertc::workspace::model::Rect {
            x: 0,
            y: 22,
            w: 25,
            h: 2,
        },
        key_a.clone(),
    ));
    check(
        &mut failures,
        "2.3 底部 Folder 预留两行与 agent 分组命中隔离且图标优先级高于分组头",
        !folder_hits.sidebar_icons.is_empty()
            && folder_body.y + folder_body.h <= 22
            && folder_hits
                .sidebar_agent_groups
                .iter()
                .all(|(rect, _)| rect.y + rect.h <= 22)
            && folder_hits
                .sidebar_agents
                .iter()
                .all(|(rect, _)| rect.y + rect.h <= 22)
            && matches!(folder_hits.surface_at(1, 22), Surface::SidebarIcon(_))
            && matches!(folder_hits.surface_at(1, 23), Surface::SidebarIcon(_))
            && matches!(overlap_folder_hits.surface_at(1, 22), Surface::SidebarIcon(_))
            && matches!(overlap_folder_hits.surface_at(1, 23), Surface::SidebarIcon(_)),
    );
    let backend = TestBackend::new(4, 20);
    let mut compact_terminal = RatatuiTerminal::new(backend).expect("compact");
    let mut compact_hits = Hits::default();
    compact_terminal
        .draw(|frame| {
            compact_hits = sidebar::render_collapsed(
                frame,
                frame.area(),
                &tree_facts,
                0,
                &mut sidebar::Scroll::default(),
                None,
            );
        })
        .expect("compact draw");
    check(
        &mut failures,
        "2.3 compact 四列侧栏保持平铺不建分组头",
        compact_hits.sidebar_agent_groups.is_empty() && compact_hits.sidebar_agents.len() == 4,
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
