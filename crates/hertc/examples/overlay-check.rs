//! 验证浮层：文本输入、可过滤列表、三个 worktree 浮层与浮层几何。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hertc::input::keys::Action;
use hertc::overlay::context_menu;
use hertc::overlay::global_menu;
use hertc::overlay::list::List;
use hertc::overlay::overlay::{
    ApplyKind, ApplyRequest, ExecKind, ExecRequest, Overlay, OverlayKind,
    OverlayOutcome, RenameTarget,
};
use hertc::overlay::slot::Overlays;
use hertc::overlay::text_input::TextInput;
use hertc::overlay::worktree::{open_create, open_list, open_remove};
use hertc::input::keys::KeyMap;
use hertc::input::modes::Mode;
use hertc::input::route::Router;
use hertc::render::theme::Palette;
use hertc::render::overlay::{
    centered, draw, draw_context_menu, frame, OverlayHit,
};
use hertc::workspace::close::CloseRequest;
use hertc::workspace::model::{Dir, Rect, Workspace};
use hertc::workspace::ops::Target as StructureTarget;
use hertc::worktree::model::{Source, WorktreeEntry};
use ratatui::text::Span;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn press(overlay: &mut hertc::overlay::overlay::Overlay, code: KeyCode) -> OverlayOutcome {
    overlay.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn press_char(
    overlay: &mut hertc::overlay::overlay::Overlay,
    character: char,
) -> OverlayOutcome {
    press(overlay, KeyCode::Char(character))
}

fn type_text(overlay: &mut hertc::overlay::overlay::Overlay, text: &str) {
    for character in text.chars() {
        let outcome = press_char(overlay, character);
        assert!(matches!(outcome, OverlayOutcome::None));
    }
}

fn source() -> Source {
    Source {
        repo_key: "/repo/.git".to_string(),
        repo_root: "/repo".to_string(),
        repo_name: "repo".to_string(),
        machine: Some("host".to_string()),
    }
}

fn entry(
    path: &str,
    branch: Option<&str>,
    linked: bool,
    open_space: Option<&str>,
) -> WorktreeEntry {
    WorktreeEntry {
        path: path.to_string(),
        checkout_path: Some(path.to_string()),
        branch: branch.map(str::to_string),
        is_bare: false,
        is_detached: branch.is_none(),
        is_prunable: false,
        is_locked: false,
        is_linked: linked,
        open_space: open_space.map(str::to_string),
    }
}

fn display_width(text: &str) -> usize {
    Span::raw(text).width()
}

fn main() {
    let mut failures = 0;

    // 3.1 文本输入
    let mut input = TextInput::new("abc");
    input.insert("d");
    check(
        &mut failures,
        "3.1 插入落在末尾",
        input.value() == "abcd" && input.cursor() == 4,
    );
    input.left();
    input.insert("X");
    check(
        &mut failures,
        "3.1 插入落在光标处",
        input.value() == "abcXd" && input.cursor() == 4,
    );
    input.backspace();
    check(
        &mut failures,
        "3.1 退格删除光标前一个字符",
        input.value() == "abcd" && input.cursor() == 3,
    );
    input.delete();
    check(
        &mut failures,
        "3.1 删除光标处一个字符",
        input.value() == "abc" && input.cursor() == 3,
    );

    let mut wide = TextInput::new("你好");
    check(&mut failures, "3.1 双宽字符宽度为 2", wide.width() == 4);
    wide.backspace();
    check(
        &mut failures,
        "3.1 宽字符退格只删一个字符",
        wide.value() == "你" && wide.width() == 2,
    );
    wide.insert("a");
    wide.backspace();
    check(
        &mut failures,
        "3.1 宽字符后退格只删 ASCII",
        wide.value() == "你" && wide.width() == 2,
    );

    let mut cursor = TextInput::new("a你b");
    cursor.home();
    check(&mut failures, "3.1 Home 移到行首", cursor.cursor() == 0);
    cursor.end();
    check(&mut failures, "3.1 End 移到行尾", cursor.cursor() == 5);
    cursor.left();
    check(
        &mut failures,
        "3.1 左移落在多字节字符边界",
        cursor.cursor() == 4 && cursor.value().is_char_boundary(cursor.cursor()),
    );
    cursor.left();
    check(
        &mut failures,
        "3.1 再左移跨过整个多字节字符",
        cursor.cursor() == 1 && cursor.value().is_char_boundary(cursor.cursor()),
    );
    cursor.right();
    check(
        &mut failures,
        "3.1 右移跨过整个多字节字符",
        cursor.cursor() == 4 && cursor.value().is_char_boundary(cursor.cursor()),
    );
    cursor.delete();
    check(
        &mut failures,
        "3.1 光标不落在字符中间时删除整字符",
        cursor.value() == "a你",
    );

    // 2.2 字形簇边界
    let mut cluster = TextInput::new("e\u{301}x");
    cluster.end();
    cluster.left();
    check(
        &mut failures,
        "2.2 左移跨过组合序列整簇",
        cluster.cursor() == 3 && cluster.value().is_char_boundary(3),
    );
    cluster.left();
    check(&mut failures, "2.2 再左移落在行首", cluster.cursor() == 0);
    cluster.end();
    cluster.backspace();
    cluster.backspace();
    check(
        &mut failures,
        "2.2 退格按字形簇删除组合序列",
        cluster.value().is_empty(),
    );
    let mut family = TextInput::new("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}!");
    family.end();
    family.backspace();
    check(
        &mut failures,
        "2.2 退格只删掉尾部的 ASCII",
        family.value() == "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
    );
    family.backspace();
    check(&mut failures, "2.2 家庭 emoji 整簇删除", family.value().is_empty());

    // 2.3 整段替换态
    let mut replace = TextInput::new_prefilled("3");
    check(&mut failures, "2.3 预填名处于替换态", replace.replace_on_type());
    replace.insert("b");
    check(
        &mut failures,
        "2.3 第一次插入替换整段",
        replace.value() == "b" && !replace.replace_on_type(),
    );
    let mut replace = TextInput::new_prefilled("3");
    replace.backspace();
    check(
        &mut failures,
        "2.3 替换态退格清空整段",
        replace.value().is_empty() && !replace.replace_on_type(),
    );

    // 2.4 词移动、删除与粘回
    let mut words = TextInput::new("feat/login.rs x");
    words.end();
    words.word_left();
    check(&mut failures, "2.4 词左移到上一个词尾", words.cursor() == 14);
    words.word_left();
    check(&mut failures, "2.4 再词左移跨过空格与词", words.cursor() == 11);
    words.word_right();
    check(&mut failures, "2.4 词右移停在标点边界", words.cursor() == 13);
    let mut killed = TextInput::new("abc");
    killed.end();
    killed.kill_to_start();
    check(&mut failures, "2.4 ctrl+u 删到行首", killed.value().is_empty());
    killed.yank();
    check(&mut failures, "2.4 ctrl+y 粘回删除内容", killed.value() == "abc");
    let mut word_kill = TextInput::new("foo bar");
    word_kill.end();
    word_kill.kill_word();
    check(&mut failures, "2.4 ctrl+w 删除前一个词", word_kill.value() == "foo ");
    word_kill.yank();
    check(&mut failures, "2.4 粘回被删的词", word_kill.value() == "foo bar");
    let mut forward = TextInput::new("foo bar");
    forward.home();
    forward.delete_word();
    check(&mut failures, "2.4 alt+d 删除后一个词", forward.value() == " bar");
    let mut keys = TextInput::new("x");
    check(
        &mut failures,
        "2.4 字符键交给输入框",
        keys.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)) == Some(true)
            && keys.value() == "xy",
    );
    check(
        &mut failures,
        "2.4 Enter 不归输入框管",
        keys.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).is_none(),
    );

    // 2.5 插入归一化与确认前 trim
    let mut pasted = TextInput::new("");
    pasted.insert("a\r\nb\tc");
    check(&mut failures, "2.5 换行与制表符归一为空格", pasted.value() == "a b c");
    let mut trimmed = TextInput::new("  name  ");
    trimmed.trim();
    check(&mut failures, "2.5 确认前去掉首尾空白", trimmed.value() == "name");

    // 3.2 可过滤列表
    let mut list = List::new(
        ["main", "feat/login", "feat/x", "fix"]
            .iter()
            .map(|item| item.to_string())
            .collect(),
    );
    check(
        &mut failures,
        "3.2 空查询保留全部",
        list.items().len() == 4 && list.selected() == Some(0),
    );
    list.set_query("FEAT");
    check(
        &mut failures,
        "3.2 过滤大小写不敏感且选中回到首个",
        list.items() == vec!["feat/login", "feat/x"] && list.selected() == Some(0),
    );
    list.down();
    check(
        &mut failures,
        "3.2 下移选中过滤后的第二项",
        list.selected() == Some(1),
    );
    list.up();
    check(
        &mut failures,
        "3.2 上移回到第一项",
        list.selected() == Some(0),
    );
    list.set_query("zzz");
    check(
        &mut failures,
        "3.2 无匹配时选中为空",
        list.items().is_empty() && list.selected().is_none(),
    );
    list.up();
    list.down();
    check(
        &mut failures,
        "3.2 无匹配时上下移动不越界",
        list.selected().is_none(),
    );

    let mut scroll = List::new(
        ["a", "b", "c", "d", "e", "f"]
            .iter()
            .map(|item| item.to_string())
            .collect(),
    );
    for _ in 0..4 {
        scroll.down();
    }
    let visible = scroll.visible(3);
    check(
        &mut failures,
        "3.2 可见窗口随选中项滚动",
        visible.len() == 3 && visible.contains(&"e") && scroll.selected() == Some(4),
    );
    check(
        &mut failures,
        "3.2 高度为零时无可见项",
        scroll.visible(0).is_empty(),
    );

    // 3.3 Esc 与浮层键位
    let mut create = open_create(&source(), "~/worktrees");
    check(
        &mut failures,
        "3.3 浮层种类正确",
        create.kind() == hertc::overlay::overlay::OverlayKind::WorktreeCreate,
    );
    check(
        &mut failures,
        "3.3 Esc 产出 Close",
        press(&mut create, KeyCode::Esc) == OverlayOutcome::Close,
    );

    // 3.4 新建浮层
    let mut create = open_create(&source(), "~/worktrees");
    type_text(&mut create, "feat/login");
    let body = create.body().join("\n");
    check(
        &mut failures,
        "3.4 路径预览随输入更新",
        body.contains("feat-login") && body.contains("~/worktrees"),
    );
    let outcome = press(&mut create, KeyCode::Enter);
    match outcome {
        OverlayOutcome::Exec(ExecRequest { kind, line, on }) => check(
            &mut failures,
            "3.4 合法分支名首次确认产出 Exec(BranchCheck)",
            kind == ExecKind::BranchCheck && !line.is_empty() && on.as_deref() == Some("host"),
        ),
        _ => check(
            &mut failures,
            "3.4 合法分支名首次确认产出 Exec(BranchCheck)",
            false,
        ),
    }
    match create.resolve_branch_exists(true) {
        OverlayOutcome::Exec(ExecRequest {
            kind: ExecKind::Create,
            line,
            ..
        }) => check(
            &mut failures,
            "3.4 已有分支产出检出形式的 Create",
            line.contains("worktree add") && !line.contains(" -b "),
        ),
        _ => check(&mut failures, "3.4 已有分支产出检出形式的 Create", false),
    }
    match create.resolve_branch_exists(false) {
        OverlayOutcome::Exec(ExecRequest {
            kind: ExecKind::Create,
            line,
            ..
        }) => check(
            &mut failures,
            "3.4 新分支产出带 -b 的 Create",
            line.contains(" -b "),
        ),
        _ => check(&mut failures, "3.4 新分支产出带 -b 的 Create", false),
    }

    let mut invalid = open_create(&source(), "~/worktrees");
    type_text(&mut invalid, "-bad");
    let outcome = press(&mut invalid, KeyCode::Enter);
    check(
        &mut failures,
        "3.4 非法分支名不产出 Exec 并就地报错",
        matches!(outcome, OverlayOutcome::None) && invalid.error().is_some(),
    );

    let mut existing = open_create(&source(), "~/worktrees");
    type_text(&mut existing, "feat/login");
    existing.set_create_options(true, Some("main".to_string()));
    let outcome = press(&mut existing, KeyCode::Enter);
    check(
        &mut failures,
        "3.4 设置已有分支与起点后首次确认仍先判分支",
        matches!(
            outcome,
            OverlayOutcome::Exec(ExecRequest {
                kind: ExecKind::BranchCheck,
                ..
            })
        ),
    );
    check(
        &mut failures,
        "3.4 设置已有分支与起点后回填仍产出 Exec(Create)",
        matches!(
            existing.resolve_branch_exists(true),
            OverlayOutcome::Exec(ExecRequest {
                kind: ExecKind::Create,
                ..
            })
        ),
    );

    // 3.4 打开浮层
    let entries = vec![
        WorktreeEntry {
            path: "/repo-link".into(),
            ..entry("/repo", Some("main"), false, None)
        },
        entry("/wt/feat", Some("feat/login"), true, Some("s1")),
        entry("/wt/dev", None, true, None),
    ];
    let mut open = open_list(&source(), entries.clone());
    match press(&mut open, KeyCode::Enter) {
        OverlayOutcome::Apply(ApplyRequest {
            kind: ApplyKind::Open,
            path,
            checkout_path,
            label,
            space,
            force,
        }) => check(
            &mut failures,
            "3.4 未打开项产出 Apply(Open)",
            path == "/repo-link" && checkout_path.as_deref() == Some("/repo")
                && label == "main" && space.is_none() && !force,
        ),
        _ => check(&mut failures, "3.4 未打开项产出 Apply(Open)", false),
    }
    press(&mut open, KeyCode::Down);
    match press(&mut open, KeyCode::Enter) {
        OverlayOutcome::Apply(ApplyRequest {
            kind: ApplyKind::Focus,
            path,
            label,
            space,
            ..
        }) => check(
            &mut failures,
            "3.4 已打开项产出 Apply(Focus) 并带 space 标识",
            path == "/wt/feat" && label == "feat/login" && space.as_deref() == Some("s1"),
        ),
        _ => check(
            &mut failures,
            "3.4 已打开项产出 Apply(Focus) 并带 space 标识",
            false,
        ),
    }
    press(&mut open, KeyCode::Down);
    match press(&mut open, KeyCode::Enter) {
        OverlayOutcome::Apply(ApplyRequest {
            kind: ApplyKind::Open,
            path,
            label,
            space,
            ..
        }) => check(
            &mut failures,
            "3.4 detached 项用路径末段作显示名",
            path == "/wt/dev" && label == "dev" && space.is_none(),
        ),
        _ => check(&mut failures, "3.4 detached 项用路径末段作显示名", false),
    }

    let mut filtered = open_list(&source(), entries.clone());
    press_char(&mut filtered, '/');
    type_text(&mut filtered, "fe");
    check(
        &mut failures,
        "3.4 输入框过滤列表",
        filtered.input().map(|input| input.value()) == Some("fe"),
    );
    match press(&mut filtered, KeyCode::Enter) {
        OverlayOutcome::Apply(ApplyRequest {
            kind: ApplyKind::Focus,
            path,
            space,
            ..
        }) => check(
            &mut failures,
            "3.4 过滤后确认命中选中项",
            path == "/wt/feat" && space.as_deref() == Some("s1"),
        ),
        _ => check(&mut failures, "3.4 过滤后确认命中选中项", false),
    }

    let mut no_match = open_list(&source(), entries.clone());
    press_char(&mut no_match, '/');
    type_text(&mut no_match, "zzz");
    check(
        &mut failures,
        "3.4 无匹配时提示且确认不产生请求",
        no_match.body().join("").contains("(no match)")
            && matches!(press(&mut no_match, KeyCode::Enter), OverlayOutcome::None),
    );

    // 3.4 删除浮层
    let feat = entry("/wt/feat", Some("feat/login"), true, None);
    let mut dirty = open_remove(&source(), &feat);
    match press(&mut dirty, KeyCode::Enter) {
        OverlayOutcome::Exec(ExecRequest { kind, line, on }) => check(
            &mut failures,
            "3.4 删除第一次确认产出 Exec(Dirty)",
            kind == ExecKind::Dirty && !line.is_empty() && on.as_deref() == Some("host"),
        ),
        _ => check(&mut failures, "3.4 删除第一次确认产出 Exec(Dirty)", false),
    }
    check(
        &mut failures,
        "3.4 脏结果进入二次确认",
        matches!(dirty.resolve_dirty(true), OverlayOutcome::None)
            && dirty.error().is_some()
            && dirty.body().join("").contains("force delete"),
    );
    match press(&mut dirty, KeyCode::Enter) {
        OverlayOutcome::Apply(ApplyRequest {
            kind: ApplyKind::Remove,
            path,
            force,
            space,
            ..
        }) => check(
            &mut failures,
            "3.4 脏时第二次确认产出 Apply(Remove{force:true})",
            path == "/wt/feat" && force && space.is_none(),
        ),
        _ => check(
            &mut failures,
            "3.4 脏时第二次确认产出 Apply(Remove{force:true})",
            false,
        ),
    }

    let mut clean = open_remove(&source(), &feat);
    assert!(matches!(
        press(&mut clean, KeyCode::Enter),
        OverlayOutcome::Exec(ExecRequest {
            kind: ExecKind::Dirty,
            ..
        })
    ));
    match clean.resolve_dirty(false) {
        OverlayOutcome::Apply(ApplyRequest {
            kind: ApplyKind::Remove,
            path,
            force,
            space,
            ..
        }) => check(
            &mut failures,
            "3.4 干净时直接产出 Apply(Remove{force:false})",
            path == "/wt/feat" && !force && space.is_none(),
        ),
        _ => check(
            &mut failures,
            "3.4 干净时直接产出 Apply(Remove{force:false})",
            false,
        ),
    }

    let main = entry("/repo", Some("main"), false, None);
    let mut reject = open_remove(&source(), &main);
    check(
        &mut failures,
        "3.4 主工作树就地拒绝",
        reject
            .error()
            .is_some_and(|error| error.contains("主工作树"))
            && matches!(press(&mut reject, KeyCode::Enter), OverlayOutcome::None),
    );

    // 3.5 浮层几何与边框
    let content = Rect {
        x: 5,
        y: 2,
        w: 40,
        h: 20,
    };
    let rect = centered(content, 20, 10);
    check(
        &mut failures,
        "3.5 居中且不越界",
        rect == Rect {
            x: 15,
            y: 7,
            w: 20,
            h: 10,
        },
    );
    let oversized = centered(content, 100, 100);
    check(
        &mut failures,
        "3.5 尺寸不超过内容区",
        oversized.w == content.w
            && oversized.h == content.h
            && oversized.x == content.x
            && oversized.y == content.y,
    );
    let tiny = centered(
        Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        },
        10,
        10,
    );
    check(
        &mut failures,
        "3.5 内容区为空时保持最小 1x1",
        tiny.w == 1 && tiny.h == 1,
    );

    let long = "abcdefghijklmnopqrstuvwxyz";
    let rows = frame("标题", &["hello".to_string(), long.to_string()], 20);
    check(
        &mut failures,
        "3.5 每行不超过宽度",
        rows.iter().all(|row| display_width(row) <= 20),
    );
    check(
        &mut failures,
        "3.5 上下边框",
        rows.first()
            .map(|row| row.starts_with('┌') && row.ends_with('┐'))
            == Some(true)
            && rows
                .last()
                .map(|row| row.starts_with('└') && row.ends_with('┘'))
                == Some(true),
    );
    check(
        &mut failures,
        "3.5 标题出现在上边框",
        rows.first().map(|row| row.contains("标题")) == Some(true),
    );
    check(
        &mut failures,
        "3.5 过长正文截断",
        rows.iter().any(|row| row.contains("abc")) && !rows.iter().any(|row| row.contains(long)),
    );
    check(
        &mut failures,
        "3.5 零宽度不产出行",
        frame("t", &["x".to_string()], 0).is_empty(),
    );
    check(
        &mut failures,
        "3.5 单列宽度不越界",
        frame("t", &["x".to_string()], 1)
            .iter()
            .all(|row| display_width(row) <= 1),
    );

    // 3.6 输入行的字段名与光标
    let mut create = open_create(&source(), "/tmp/wts");
    type_text(&mut create, "fe");
    press(&mut create, KeyCode::Left);
    let area = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 12,
    };
    let mut buf =
        ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(area.x, area.y, area.w, area.h));
    let hits = draw(&mut buf, &mut create, area, &KeyMap::defaults(), &Palette::default());
    let rows: Vec<String> = (0..area.h)
        .map(|y| {
            (0..area.w)
                .map(|x| buf[(x, y)].symbol())
                .collect::<Vec<&str>>()
                .join("")
        })
        .collect();
    check(
        &mut failures,
        "3.6 分支输入在当前帧给出实际光标",
        rows.iter().any(|row| row.contains("branch"))
            && hits.editor_cursor.is_some_and(|(x, y)| {
                x > 0 && buf[(x - 1, y)].symbol() == "f" && buf[(x, y)].symbol() == "e"
            }),
    );
    check(
        &mut failures,
        "3.6 浮层之外不改动",
        rows.iter()
            .all(|row| row.trim_matches(' ').is_empty() || row.contains('│') || row.contains('─')),
    );

    // 3.1 命名浮层的五种目标
    let new_space_target = RenameTarget::NewWorkspace {
        source: "sp-1".to_string(),
        cwd: Some("/tmp/repo".to_string()),
    };
    let new_space = Overlay::rename(new_space_target.clone(), "repo", true, "repo");
    check(
        &mut failures,
        "3.1 新建 space 的标题与预填态",
        new_space.title() == "new workspace"
            && new_space
                .input()
                .is_some_and(|input| input.value() == "repo" && input.replace_on_type()),
    );
    check(
        &mut failures,
        "3.1 新建 space 记住目标",
        new_space.rename_target() == Some(&new_space_target),
    );
    let space_target = RenameTarget::Workspace("sp-1".to_string());
    let space_overlay = Overlay::rename(space_target.clone(), "1", false, "");
    check(
        &mut failures,
        "3.1 重命名 space 的标题与光标在末尾",
        space_overlay.title() == "rename workspace"
            && space_overlay
                .input()
                .is_some_and(|input| input.value() == "1" && !input.replace_on_type()),
    );
    let new_tab = Overlay::rename(
        RenameTarget::NewTab(StructureTarget::Space("sp-1".to_string())),
        "2",
        true,
        "2",
    );
    check(
        &mut failures,
        "3.1 新建 tab 的标题",
        new_tab.title() == "new tab" && new_tab.input_label() == "name",
    );
    let tab_overlay = Overlay::rename(
        RenameTarget::Tab {
            space: "sp-1".to_string(),
            tab: "tab-1".to_string(),
        },
        "build",
        false,
        "",
    );
    check(
        &mut failures,
        "3.1 重命名 tab 的标题",
        tab_overlay.title() == "rename tab",
    );
    let pane_overlay = Overlay::rename(
        RenameTarget::Pane(StructureTarget::Pane {
            space: "sp-1".to_string(),
            tab: "tab-1".to_string(),
            pane: "pane-1".to_string(),
            terminal: "t1".to_string(),
            created_ms: Some(1),
        }),
        "",
        true,
        "",
    );
    check(
        &mut failures,
        "3.1 重命名 pane 的标题与无标签时的替换态",
        pane_overlay.title() == "rename pane"
            && pane_overlay
                .input()
                .is_some_and(|input| input.replace_on_type()),
    );

    // 3.2 确认与取消语义
    let mut confirmed = Overlay::rename(
        RenameTarget::Workspace("sp-1".to_string()),
        "1",
        false,
        "",
    );
    confirmed.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    for character in "dev".chars() {
        press_char(&mut confirmed, character);
    }
    match press(&mut confirmed, KeyCode::Enter) {
        OverlayOutcome::Rename(request) => check(
            &mut failures,
            "3.2 确认产出改名请求",
            request.target == space_target && request.label == "dev",
        ),
        _ => check(&mut failures, "3.2 确认产出改名请求", false),
    }
    let mut empty = Overlay::rename(
        RenameTarget::Tab {
            space: "sp-1".to_string(),
            tab: "tab-1".to_string(),
        },
        "",
        false,
        "",
    );
    match press(&mut empty, KeyCode::Enter) {
        OverlayOutcome::Rename(request) => check(
            &mut failures,
            "3.2 空名原样交给编排层（结构不变由结构层保证）",
            request.label.is_empty(),
        ),
        _ => check(&mut failures, "3.2 空名原样交给编排层", false),
    }
    let mut defaulted = Overlay::rename(
        RenameTarget::NewTab(StructureTarget::Space("sp-1".to_string())),
        "2",
        true,
        "2",
    );
    match press(&mut defaulted, KeyCode::Enter) {
        OverlayOutcome::Rename(request) => check(
            &mut failures,
            "3.2 新建 tab 直接确认时用默认名",
            request.label.is_empty(),
        ),
        _ => check(&mut failures, "3.2 新建 tab 直接确认时用默认名", false),
    }
    let mut empty_new = Overlay::rename(new_space_target.clone(), "repo", true, "repo");
    press(&mut empty_new, KeyCode::Backspace);
    check(
        &mut failures,
        "3.2 新建 space 清空预填名后用默认名",
        matches!(press(&mut empty_new, KeyCode::Enter), OverlayOutcome::Rename(request)
            if request.target == new_space_target && request.label.is_empty()),
    );
    let mut renamed = Overlay::rename(new_space_target.clone(), "repo", true, "repo");
    for character in "lab".chars() {
        press_char(&mut renamed, character);
    }
    match press(&mut renamed, KeyCode::Enter) {
        OverlayOutcome::Rename(request) => check(
            &mut failures,
            "3.2 新建 space 用输入的名字",
            request.label == "lab",
        ),
        _ => check(&mut failures, "3.2 新建 space 用输入的名字", false),
    }
    let mut trimmed = Overlay::rename(
        RenameTarget::Workspace("sp-1".to_string()),
        "  dev  ",
        false,
        "",
    );
    match press(&mut trimmed, KeyCode::Enter) {
        OverlayOutcome::Rename(request) => check(
            &mut failures,
            "3.2 确认前去掉首尾空白",
            request.label == "dev",
        ),
        _ => check(&mut failures, "3.2 确认前去掉首尾空白", false),
    }
    let mut escaped = Overlay::rename(new_space_target, "repo", true, "repo");
    check(
        &mut failures,
        "3.2 Esc 取消不留请求",
        press(&mut escaped, KeyCode::Esc) == OverlayOutcome::Close,
    );

    // 2.1 浮层单槽位
    let mut router = Router::new(KeyMap::defaults());
    let mut overlays = Overlays::new();
    check(
        &mut failures,
        "2.1 空槽位不持浮层",
        overlays.active().is_none() && router.stack().top() == Mode::Normal,
    );
    overlays.open(Overlay::new(OverlayKind::Rename), &mut router);
    check(
        &mut failures,
        "2.1 打开浮层进入浮层模式",
        overlays.active().map(Overlay::kind) == Some(OverlayKind::Rename)
            && router.stack().top() == Mode::Overlay,
    );
    overlays.open(Overlay::new(OverlayKind::WorktreeOpen), &mut router);
    check(
        &mut failures,
        "2.1 重复打开替换浮层且不叠加模式",
        overlays.active().map(Overlay::kind) == Some(OverlayKind::WorktreeOpen)
            && router.stack().top() == Mode::Overlay,
    );
    overlays
        .active_mut()
        .expect("槽位里应有浮层")
        .set_error(Some("原因".to_string()));
    check(
        &mut failures,
        "2.1 可变引用改到同一个浮层",
        overlays.active().and_then(Overlay::error) == Some("原因"),
    );
    let taken = overlays.close(&mut router);
    check(
        &mut failures,
        "2.1 关闭取走浮层并回到普通模式",
        taken.is_some() && overlays.active().is_none() && router.stack().top() == Mode::Normal,
    );
    check(
        &mut failures,
        "2.1 没有浮层时关闭是空操作",
        overlays.close(&mut router).is_none() && router.stack().top() == Mode::Normal,
    );

    // 4.2 关闭确认框
    let mut workspace = Workspace::with_terminal("t1");
    let space = workspace.spaces[0].id.clone();
    let tab = workspace.spaces[0].tabs[0].id.clone();
    workspace.split(&space, &tab, Dir::H, "t2").unwrap();
    workspace.split(&space, &tab, Dir::V, "t3").unwrap();
    let request = CloseRequest::from_workspace(&workspace, StructureTarget::Space(space.clone())).unwrap();
    let mut confirm = Overlay::confirm_close(request.clone(), "herdr");
    check(
        &mut failures,
        "4.2 关闭确认标题与内容",
        confirm.kind() == OverlayKind::ConfirmClose
            && confirm.title() == "Close workspace?"
            && confirm.body_visible(1).first().map(String::as_str) == Some("herdr — 3 panes"),
    );
    check(
        &mut failures,
        "4.2 关闭确认吞掉无关按键",
        press_char(&mut confirm, 'x') == OverlayOutcome::None
            && press(&mut confirm, KeyCode::Down) == OverlayOutcome::None,
    );
    check(
        &mut failures,
        "4.2 esc 取消关闭确认",
        press(&mut confirm, KeyCode::Esc) == OverlayOutcome::Close,
    );
    check(
        &mut failures,
        "4.2 enter 交出要关的目标",
        press(&mut confirm, KeyCode::Enter) == OverlayOutcome::Confirm(request),
    );
    let target = StructureTarget::pane(&workspace, &space, &tab, "pane-1").unwrap();
    let request = CloseRequest::from_workspace(&workspace, target).unwrap();
    let confirm = Overlay::confirm_close(request.clone(), "herdr");
    check(
        &mut failures,
        "4.2 关闭确认携带 tab 与 pane 标识",
        confirm.close_request() == Some(&request),
    );

    // 5.1 worktree 浮层与命名浮层接入同一套鼠标规则
    {
        let area = Rect {
            x: 0,
            y: 0,
            w: 90,
            h: 30,
        };
        let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(
            0, 0, area.w, area.h,
        ));
        let mut overlay = open_list(&source(), entries.clone());
        let hits = draw(&mut buf, &mut overlay, area, &KeyMap::defaults(), &Palette::default());
        check(
            &mut failures,
            "5.1 worktree 浮层不参与滚动条命中",
            hits.scrollbar.is_none() && hits.popup.w > 0 && hits.popup.h > 0,
        );
        check(
            &mut failures,
            "5.1 浮层外点击判定为框外",
            hits.hit(0, 0) == OverlayHit::Outside
                && hits.hit(area.w - 1, area.h - 1) == OverlayHit::Outside,
        );
        check(
            &mut failures,
            "5.1 框体命中归浮层所有",
            hits.hit(hits.popup.x + 2, hits.popup.y + 1) == OverlayHit::Body
                && hits.hit(hits.popup.x, hits.popup.y + hits.popup.h - 1) == OverlayHit::Body,
        );
    }

    // integration 4.1/4.2/4.3 integrations 浮层的键位与状态写回
    {
        use hertc::integration::{Status, Target};
        use hertc::overlay::integration::Row;
        use hertc::overlay::overlay::IntegrationAction;

        let rows = Target::ALL.map(|target| Row {
            target,
            status: Status::NotInstalled,
            available: true,
        });
        let mut overlay = Overlay::integrations(rows);
        check(
            &mut failures,
            "4.1 Settings 的 Integrations 节默认选中首个 target",
            overlay.kind() == OverlayKind::Settings
                && overlay.title() == "Settings"
                && overlay.selected_integration() == Some(Target::Pi),
        );
        let body = overlay.body().join("\n");
        check(
            &mut failures,
            "4.1 四行 target 与底部提示",
            overlay
                .integration_state()
                .map(|state| {
                    state.rows().iter().map(|row| row.target).collect::<Vec<_>>()
                        == Target::ALL.to_vec()
                })
                .unwrap_or(false)
                && body.contains("↑↓ select  tab section")
                && !body.contains("esc close"),
        );

        check(
            &mut failures,
            "4.2 j 下移一行",
            press_char(&mut overlay, 'j') == OverlayOutcome::None
                && overlay.selected_integration() == Some(Target::Omp),
        );
        check(
            &mut failures,
            "4.2 k 上移一行",
            press_char(&mut overlay, 'k') == OverlayOutcome::None
                && overlay.selected_integration() == Some(Target::Pi),
        );
        check(
            &mut failures,
            "4.2 下方向键下移",
            press(&mut overlay, KeyCode::Down) == OverlayOutcome::None
                && overlay.selected_integration() == Some(Target::Omp),
        );
        check(
            &mut failures,
            "4.2 上方向键上移",
            press(&mut overlay, KeyCode::Up) == OverlayOutcome::None
                && overlay.selected_integration() == Some(Target::Pi),
        );
        press(&mut overlay, KeyCode::Up);
        check(
            &mut failures,
            "4.2 首行继续上移不越界",
            overlay.selected_integration() == Some(Target::Pi),
        );
        for _ in 0..Target::ALL.len() {
            press_char(&mut overlay, 'j');
        }
        check(
            &mut failures,
            "4.2 末行继续下移不越界",
            overlay.selected_integration() == Some(Target::Grok),
        );

        press_char(&mut overlay, 'k');
        check(
            &mut failures,
            "4.2 enter 产出安装或更新推荐 targets 的意图",
            press(&mut overlay, KeyCode::Enter)
                == OverlayOutcome::Integration(IntegrationAction::InstallRecommended)
                && overlay.integration_state().is_some_and(|state| state.recommended() == Target::ALL),
        );
        check(
            &mut failures,
            "4.2 u 先进入卸载确认且不产出卸载",
            press_char(&mut overlay, 'u') == OverlayOutcome::None
                && overlay.integration_confirming() == Some(Target::AntigravityCli),
        );
        check(
            &mut failures,
            "4.2 卸载确认取消不动",
            press(&mut overlay, KeyCode::Esc) == OverlayOutcome::None
                && overlay.integration_confirming().is_none()
                && overlay.selected_integration() == Some(Target::AntigravityCli),
        );
        press_char(&mut overlay, 'u');
        check(
            &mut failures,
            "4.2 卸载确认后产出卸载意图",
            press(&mut overlay, KeyCode::Enter)
                == OverlayOutcome::Integration(IntegrationAction::Uninstall(Target::AntigravityCli))
                && overlay.integration_confirming().is_none(),
        );
        check(
            &mut failures,
            "4.2 esc 关闭浮层",
            press(&mut overlay, KeyCode::Esc) == OverlayOutcome::Close,
        );

        let rows = Target::ALL.map(|target| Row {
            target,
            status: Status::NotInstalled,
            available: true,
        });
        let mut overlay = Overlay::integrations(rows.clone());
        press_char(&mut overlay, 'j');
        press_char(&mut overlay, 'j');
        overlay.set_integration_status(Target::Pi, Status::Current);
        overlay.set_integration_available(Target::Codex, false);
        check(
            &mut failures,
            "4.3 状态与可用性写回后选中行不变",
            overlay.selected_integration() == Some(Target::Claude)
                && overlay
                    .integration_state()
                    .map(|state| {
                        state.rows()[Target::Pi.index()].status == Status::Current
                            && !state.rows()[Target::Codex.index()].available
                    })
                    .unwrap_or(false),
        );
        overlay.set_integration_rows(rows);
        check(
            &mut failures,
            "0.5 刷新整表后选中行不变",
            overlay.selected_integration() == Some(Target::Claude),
        );
    }

    // 4.1 全局菜单
    let menu = global_menu::GlobalMenu::default();
    let items: Vec<_> = menu.items().collect();
    check(
        &mut failures,
        "4.1 全局菜单四项顺序",
        items.iter().map(|item| item.label).collect::<Vec<_>>()
            == vec!["settings", "keybinds", "reload config", "detach"],
    );
    check(
        &mut failures,
        "4.1 全局菜单确认后派发既有动作",
        [Action::Settings, Action::Help, Action::ReloadConfig, Action::Detach]
            .into_iter().enumerate().all(|(i, action)| menu.activate(i) == OverlayOutcome::Action(action))
            && menu.activate(4) == OverlayOutcome::None,
    );
    check(
        &mut failures,
        "4.1 全局菜单选中夹取在首尾",
        menu.moved(0, -1) == 0
            && menu.moved(3, 1) == 3
            && menu.moved(1, 1) == 2,
    );
    let rows = menu.rows(1);
    check(
        &mut failures,
        "4.1 绘制条目只标出选中下标",
        rows.iter().map(|(label, _)| *label).collect::<Vec<_>>()
            == vec!["settings", "keybinds", "reload config", "detach"]
            && rows.iter().filter(|(_, selected)| *selected).count() == 1
            && rows[1].1,
    );

    // 4.2 右键菜单三类目标
    let space = context_menu::items(context_menu::Target::Space);
    check(
        &mut failures,
        "4.2 space 与 worktree group 目标条目顺序",
        context_menu::items(context_menu::Target::GitSpace {
            linked: false, close_group: true, collapsed: Some(false),
        }) == vec![
            ("Rename", context_menu::Item::RenameSpace),
            ("Close group", context_menu::Item::CloseGroup),
            ("New worktree", context_menu::Item::NewWorktree),
            ("Open worktree...", context_menu::Item::OpenWorktree),
            ("Collapse", context_menu::Item::ToggleGroup),
        ] && context_menu::items(context_menu::Target::GitSpace {
            linked: true, close_group: false, collapsed: None,
        }) == vec![
            ("Rename", context_menu::Item::RenameSpace),
            ("Close", context_menu::Item::CloseSpace),
            ("Delete worktree checkout...", context_menu::Item::RemoveWorktree),
        ] && space
            == vec![
                ("Rename", context_menu::Item::RenameSpace),
                ("Close", context_menu::Item::CloseSpace),
            ],
    );
    let tab = context_menu::items(context_menu::Target::Tab);
    check(
        &mut failures,
        "4.2 tab 目标条目顺序",
        tab == vec![
            ("New tab", context_menu::Item::NewTab),
            ("Rename", context_menu::Item::RenameTab),
            ("Close", context_menu::Item::CloseTab),
        ],
    );
    let pane_plain = context_menu::items(context_menu::Target::Pane {
        has_label: false,
        can_swap: false,
        right_click_passthrough: false,
    });
    check(
        &mut failures,
        "4.2 pane 目标无标签无交换时条目顺序",
        pane_plain
            == vec![
                ("Rename pane", context_menu::Item::RenamePane),
                ("Split right", context_menu::Item::SplitRight),
                ("Split down", context_menu::Item::SplitDown),
                ("Zoom", context_menu::Item::Zoom),
                (
                    "Send right-clicks to pane",
                    context_menu::Item::ToggleRightClickPassthrough { enabled: true },
                ),
                ("Close pane", context_menu::Item::ClosePane),
            ],
    );
    let pane_full = context_menu::items(context_menu::Target::Pane {
        has_label: true,
        can_swap: true,
        right_click_passthrough: true,
    });
    check(
        &mut failures,
        "4.2 pane 目标按标签与交换增减条目",
        pane_full
            == vec![
                ("Rename pane", context_menu::Item::RenamePane),
                ("Clear pane name", context_menu::Item::ClearPaneLabel),
                (
                    "Swap with focused pane",
                    context_menu::Item::SwapWithFocusedPane,
                ),
                ("Split right", context_menu::Item::SplitRight),
                ("Split down", context_menu::Item::SplitDown),
                ("Zoom", context_menu::Item::Zoom),
                (
                    "Use Herdr right-click menu",
                    context_menu::Item::ToggleRightClickPassthrough { enabled: false },
                ),
                ("Close pane", context_menu::Item::ClosePane),
            ],
    );
    check(
        &mut failures,
        "4.2 条目派发对应动作且夹取选中",
        context_menu::action(context_menu::Target::Space, 1)
            == Some(context_menu::Item::CloseSpace)
            && context_menu::action(context_menu::Target::Space, 2).is_none()
            && context_menu::moved(0, -1, 6) == 0
            && context_menu::moved(5, 1, 6) == 5
            && context_menu::moved(2, 2, 6) == 4,
    );
    let pane_rows = context_menu::rows(
        context_menu::Target::Pane {
            has_label: true,
            can_swap: true,
            right_click_passthrough: false,
        },
        2,
    );
    check(
        &mut failures,
        "4.2 绘制条目只标出选中下标",
        pane_rows.len() == 8
            && pane_rows.iter().filter(|(_, selected)| *selected).count() == 1
            && pane_rows[2].1
            && pane_rows[2].0 == "Swap with focused pane",
    );

    // 4.3 两个菜单的呈现几何
    let content = Rect {
        x: 5,
        y: 2,
        w: 40,
        h: 20,
    };
    let mut buf =
        ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 50, 24));
    let theme = Palette::default();
    let mut global = Overlay::global_menu();
    global.menu_launcher = Some(Rect { x: 11, y: 19, w: 12, h: 1 });
    let hits = draw(&mut buf, &mut global, content, &KeyMap::defaults(), &theme);
    check(
        &mut failures,
        "4.3 全局菜单右侧与 sidebar 按钮对齐，条目按绘制位置命中",
        hits.popup == Rect { x: 6, y: 13, w: 17, h: 6 }
            && hits.menu_action(7, 14) == Some(global_menu::GlobalMenuAction::Binding(Action::Settings))
            && hits.menu_action(7, 17) == Some(global_menu::GlobalMenuAction::Binding(Action::Detach))
            && hits.menu_action(7, 13).is_none(),
    );
    check(
        &mut failures,
        "4.3 全局菜单选中行使用主题强调色",
        buf[(7, 14)].bg == theme.accent && buf[(7, 15)].bg == theme.panel_bg,
    );
    let pane_full_rows = context_menu::rows(
        context_menu::Target::Pane {
            has_label: true,
            can_swap: true,
            right_click_passthrough: false,
        },
        0,
    );
    let hits = draw_context_menu(&mut buf, (44, 21), &pane_full_rows, &theme);
    check(
        &mut failures,
        "4.3 右键菜单贴住屏幕右下角，边框和条目按实际绘制命中",
        hits.popup == Rect { x: 21, y: 14, w: 29, h: 10 }
            && hits.context_row(22, 15) == Some(0)
            && hits.context_row(48, 22) == Some(7)
            && hits.context_row(49, 22).is_none()
            && hits.context_row(22, 14).is_none()
            && buf[(22, 15)].bg == theme.accent
            && buf[(22, 15)].symbol() == "R",
    );
    let hits = draw_context_menu(&mut buf, (0, 0), &pane_full_rows, &theme);
    check(
        &mut failures,
        "4.3 右键菜单贴住屏幕左上角落点",
        hits.popup == Rect { x: 0, y: 0, w: 29, h: 10 },
    );
    let mut short = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 15, 3));
    let hits = draw_context_menu(&mut short, (0, 0), &pane_full_rows, &theme);
    check(
        &mut failures,
        "4.3 短屏幕只命中可见的菜单条目",
        hits.context_row(1, 1) == Some(0) && hits.context_row(1, 2).is_none(),
    );

    {
        use hertc::config::{Config, ConfigEdit, StatusIndicatorStyle};
        use hertc::overlay::settings::SettingsSection;

        let mut config = Config::default();
        config.theme.name = Some("nord".into());
        let mut settings = Overlay::settings(&config);
        let theme = settings.settings_state().unwrap();
        let original = theme.current_index();
        let selected = theme.selected_index();
        let _ = press_char(&mut settings, 'j');
        let theme = settings.settings_state().unwrap();
        check(
            &mut failures,
            "7.1 Theme 导航只预览选项，Esc 关闭浮层",
            original == selected
                && theme.current_index() == original
                && theme.preview_theme() == Some("gruvbox")
                && press(&mut settings, KeyCode::Esc) == OverlayOutcome::Close,
        );

        let mut settings = Overlay::settings(&config);
        let forward = press_char(&mut settings, 'l');
        let forward_indicators = press_char(&mut settings, 'l');
        let choice = usize::from(config.ui.status_indicators == StatusIndicatorStyle::Dots);
        let edit = if choice == 1 {
            ConfigEdit::StatusIndicators(StatusIndicatorStyle::Symbols)
        } else {
            ConfigEdit::StatusIndicators(StatusIndicatorStyle::Dots)
        };
        let key = if choice == 1 { 'j' } else { 'k' };
        let _ = press_char(&mut settings, key);
        let save = press_char(&mut settings, ' ');
        settings.mark_settings_saved();
        let state = settings.settings_state().unwrap();
        check(
            &mut failures,
            "7.1 Indicators 应用后保留分节与选中项",
            forward == OverlayOutcome::SettingsSectionChanged
                && forward_indicators == OverlayOutcome::SettingsSectionChanged
                && save == OverlayOutcome::SettingsEdit(edit)
                && state.section() == SettingsSection::Indicators
                && state.current_index() == choice
                && state.selected_index() == choice,
        );
        let previous = settings.handle_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        let previous_theme = settings.handle_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        let preview = settings.select_settings_row(original + 1);
        check(
            &mut failures,
            "7.1 BackTab 切回 Theme，点击预览后按 Enter 应用",
            previous == OverlayOutcome::SettingsSectionChanged
                && previous_theme == OverlayOutcome::SettingsSectionChanged
                && preview == OverlayOutcome::None
                && settings.settings_state().unwrap().preview_theme() == Some("gruvbox")
                && press(&mut settings, KeyCode::Enter)
                    == OverlayOutcome::SettingsEdit(ConfigEdit::Theme("gruvbox")),
        );
    }

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
