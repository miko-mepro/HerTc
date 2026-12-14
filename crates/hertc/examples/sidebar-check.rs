//! 验证侧栏：行组成、token 取值、自定义标签、样式规则、分隔与宽度分配。

use std::collections::BTreeMap;
use std::time::Instant;

use hc_proto::terminal::Terminal as TerminalRecord;
use hertc::agent::board::AgentBoard;
use hertc::config::sidebar::{
    SidebarCondition, SidebarConfig, SidebarRule, SidebarToken, SidebarTokenKind, SidebarTokenStyle,
};
use hertc::git::board::{GitBoard, PanePlace};
use hertc::git::probe::RepoFacts;
use hertc::render::hits::{Hits, Surface};
use hertc::render::sidebar::{self, SidebarFacts, SidebarRegion};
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
    let backend = TestBackend::new(width, height);
    let mut terminal = RatatuiTerminal::new(backend).expect("terminal");
    let mut hits = Hits::default();
    terminal
        .draw(|frame| {
            hits = sidebar::render(frame, frame.area(), facts, active_tab, split, scroll, None);
        })
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let rows = (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer.cell((x, y)).map(|cell| cell.symbol()).unwrap_or(" "))
                .collect()
        })
        .collect();
    (rows, hits)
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
    *scroll.offset(SidebarRegion::Agents) = 1;
    let (moved_rows, moved) = draw_sidebar(&short_facts, 26, 16, 0, 0.5, &mut scroll);
    check(
        &mut failures,
        "3.1 两区同时溢出时各有 scrollbar，agent 滚动只移动本区行组",
        initial.sidebar_spaces_viewport.unwrap().scrollbar.is_some()
            && initial.sidebar_agents_viewport.unwrap().scrollbar.is_some()
            && initial.sidebar_spaces == moved.sidebar_spaces
            && moved_rows[11].contains("beta")
            && moved.surface_at(1, 11)
                == Surface::SidebarAgent(many.spaces[1].tabs[0].focus.clone())
            && moved.surface_at(1, 12) == Surface::Empty,
    );
    *scroll.offset(SidebarRegion::Spaces) = 2;
    let (resized_rows, resized) = draw_sidebar(&short_facts, 18, 16, 0, 0.625, &mut scroll);
    check(
        &mut failures,
        "3.1 移动分隔线和改宽后夹紧 space 偏移，按绘制行命中",
        resized.sidebar_spaces_viewport.unwrap().metrics.offset == 1
            && resized.sidebar_agents_viewport.unwrap().metrics.offset == 1
            && resized_rows[2].contains("beta")
            && resized_rows[13].contains("beta")
            && resized.surface_at(1, 2) == Surface::SidebarSpace(many.spaces[1].id.clone())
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

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
