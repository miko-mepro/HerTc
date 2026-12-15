//! 在独立会话里跑完整流程：开终端、分屏、切 tab、重启后恢复结构。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hertc::worktree::model::WorktreeSpaceMembership;
use hertc::app::App;
use hertc::input::keys::KeyMap;
use hertc::input::modes::Mode;
use hertc::input::route::Router;
use hertc::integration::{Status, Target};
use hertc::overlay::integration::Row;
use hertc::overlay::overlay::{Overlay, OverlayOutcome};
use hertc::overlay::slot::Overlays;
use hertc::workspace::adopt::is_app_space_id;
use hertc::workspace::model::{Dir, Leaf, Nav, Node, Rect, Space, Tab, Workspace};
use hertc::workspace::state::DOC;
use hertc_engine::document::Documents;
use hertc_engine::session;
use hertc_engine::terminal::Terminals;
use serde_json::Value;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn panes(app: &App) -> usize {
    let mut out = Vec::new();
    app.workspace()
        .tab(app.space(), app.tab())
        .expect("tab")
        .tree
        .panes(&mut out);
    out.len()
}

/// 与 `App::derive_space_label` 同源的期望值：仓库根目录名，否则 cwd 末段；
/// home 为 `~`，空路径为 `workspace`。
fn repo_label(cwd: &str) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .output();
    let path = match output {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => cwd.to_string(),
    };
    let trimmed = path.trim_end_matches('/');
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy();
        let home = home.trim_end_matches('/');
        if !home.is_empty() && trimmed == home {
            return "~".to_string();
        }
    }
    if trimmed.is_empty() {
        return "workspace".to_string();
    }
    match trimmed.rsplit('/').next() {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => trimmed.to_string(),
    }
}

#[tokio::main]
async fn main() {
    let mut failures = 0;
    let name = std::env::var("HC_SESSION").ok();
    let first = session::connect(name.as_deref(), None)
        .await
        .expect("连接 core");
    // 本检查独占该会话：先清空结构文档，保证每次都从单 space 起步。
    let docs = Documents::new(first.client());
    let current = docs.read(DOC).await.expect("读取结构");
    docs.write(DOC, Value::Null, current.version)
        .await
        .expect("清空结构");
    let mut app = App::open(
        Terminals::new(first.client()),
        Documents::new(first.client()),
    )
    .await
    .expect("打开结构");

    check(
        &mut failures,
        "7.1 初始结构有一个 space 与一个 tab",
        app.workspace().spaces.len() == 1
            && app.workspace().spaces[0].tabs.len() == 1,
    );
    check(
        &mut failures,
        "7.1 初始 tab 有一个终端",
        app.terminals_of_tab().len() == 1 && panes(&app) == 1,
    );

    let left = app.split(Dir::H).await.expect("横向分屏");
    let bottom = app.split(Dir::V).await.expect("纵向分屏");
    check(
        &mut failures,
        "7.1 两次分屏后有 3 个 pane",
        panes(&app) == 3,
    );
    let focused = app
        .workspace()
        .tab(app.space(), app.tab())
        .expect("tab")
        .focus
        .clone();
    check(
        &mut failures,
        "7.1 焦点落在新 pane",
        focused == bottom && focused != left,
    );

    let first_tab = app.tab().to_string();
    let second_tab = app.new_tab().await.expect("新建 tab");
    check(
        &mut failures,
        "7.1 新建 tab 后切换到新 tab",
        app.tab() == second_tab && app.workspace().spaces[0].tabs.len() == 2,
    );
    app.cycle_tab(true).expect("下一个 tab");
    check(
        &mut failures,
        "7.1 cycle_tab 从最后一个回到第一个",
        app.tab() == first_tab,
    );
    app.cycle_tab(true).expect("下一个 tab");
    check(
        &mut failures,
        "7.1 cycle_tab 前进到下一个 tab",
        app.tab() == second_tab,
    );
    app.select_tab(&first_tab).expect("切回第一个 tab");
    // 2.2 / 2.3 调整比例写进结构文档；4.3 焦点历史与 last_pane
    let area = Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 24,
    };
    let ratio = |app: &App, path: &[bool]| {
        app.workspace()
            .tab(app.space(), app.tab())
            .and_then(|tab| tab.tree.ratio_at(path))
            .expect("分割比例")
    };
    let start_pane = app.focus().expect("焦点");
    check(
        &mut failures,
        "2.2 初始纵向分割比例为 0.5",
        (ratio(&app, &[true]) - 0.5).abs() < 1e-6,
    );
    let version_before = app.doc_version();
    app.resize(Nav::Up, area).await.expect("向上调整");
    check(
        &mut failures,
        "2.2 向上调整把相邻分割比例减 0.05",
        (ratio(&app, &[true]) - 0.45).abs() < 1e-6,
    );
    check(
        &mut failures,
        "2.2 比例变化写入结构文档",
        app.doc_version() > version_before,
    );
    for _ in 0..20 {
        app.resize(Nav::Up, area).await.expect("向上调整");
    }
    let clamped = ratio(&app, &[true]);
    let version_at_clamp = app.doc_version();
    app.resize(Nav::Up, area).await.expect("到底再调");
    check(
        &mut failures,
        "2.2 比例限制在 0.1，到底后再调不写文档",
        (clamped - 0.1).abs() < 1e-6 && app.doc_version() == version_at_clamp,
    );
    app.resize(Nav::Left, area).await.expect("向左调整");
    check(
        &mut failures,
        "2.2 向左调整改的是横向分割线",
        (ratio(&app, &[]) - 0.45).abs() < 1e-6 && (ratio(&app, &[true]) - 0.1).abs() < 1e-6,
    );
    let kept_ratio = ratio(&app, &[]);

    app.observe_focus();
    check(
        &mut failures,
        "4.3 首次观察没有上一个焦点",
        app.previous_focus().is_none(),
    );
    app.last_pane().await.expect("无历史");
    check(
        &mut failures,
        "4.3 无历史时 last_pane 不动",
        app.focus().as_deref() == Some(start_pane.as_str()),
    );
    app.focus_pane(&left).await.expect("切到另一个 pane");
    app.observe_focus();
    check(
        &mut failures,
        "4.3 焦点变化后记住上一个 pane",
        app.previous_focus().map(|target| target.pane.clone()).as_deref()
            == Some(start_pane.as_str()),
    );
    app.last_pane().await.expect("跳回上一个 pane");
    check(
        &mut failures,
        "4.3 last_pane 跳回上一个 pane",
        app.focus().as_deref() == Some(start_pane.as_str()),
    );
    app.observe_focus();
    app.last_pane().await.expect("再跳一次");
    check(
        &mut failures,
        "4.3 再按一次回到刚离开的 pane",
        app.focus().as_deref() == Some(left.as_str()),
    );

    app.save().await.expect("保存结构");
    let before: Vec<String> = app.terminals_of_tab();
    check(
        &mut failures,
        "7.1 切回后第一个 tab 仍是 3 个终端",
        before.len() == 3,
    );

    // 重启 TUI：新建连接，重新读取结构。
    drop(app);
    drop(first);
    let second = session::connect(name.as_deref(), None)
        .await
        .expect("重新连接 core");
    let mut reopened = App::open(
        Terminals::new(second.client()),
        Documents::new(second.client()),
    )
    .await
    .expect("重开结构");
    reopened.select_tab(&first_tab).expect("切回第一个 tab");
    check(
        &mut failures,
        "7.1 重启后恢复两个 tab",
        reopened.workspace().spaces.len() == 1
            && reopened.workspace().spaces[0].tabs.len() == 2,
    );
    check(
        &mut failures,
        "7.1 重启后恢复 3 个 pane 与终端地址",
        panes(&reopened) == 3 && reopened.terminals_of_tab() == before,
    );
    check(
        &mut failures,
        "2.2 重启后分割比例仍在",
        reopened
            .workspace()
            .tab(reopened.space(), reopened.tab())
            .and_then(|tab| tab.tree.ratio_at(&[]))
            .is_some_and(|ratio| (ratio - kept_ratio).abs() < 1e-6),
    );

    // 4.3 带 cwd 起终端；4.4 打开与关闭 checkout 的编排
    let base = std::env::temp_dir().join(format!("hertc-app-{}", std::process::id()));
    let dir_a = base.join("a");
    let dir_b = base.join("b");
    std::fs::create_dir_all(&dir_a).expect("目录 a");
    std::fs::create_dir_all(&dir_b).expect("目录 b");
    let path_a = dir_a.to_string_lossy().to_string();
    let path_b = dir_b.to_string_lossy().to_string();
    let checkout = |path: &str| WorktreeSpaceMembership {
        key: format!("{}/repo/.git", base.display()),
        label: "repo".to_owned(),
        checkout_path: path.to_owned(),
        is_linked_worktree: true,
        machine: None,
    };
    let checkout_a = checkout(&path_a);
    let checkout_b = checkout(&path_b);
    let records = Terminals::new(second.client());
    let before_spaces = reopened.workspace().spaces.len();

    reopened
        .open_checkout(&checkout_a, "wt-a")
        .await
        .expect("新建带 cwd 的 space");
    let space_a = reopened.space().to_string();
    check(
        &mut failures,
        "4.3 新 space 记录 cwd",
        reopened
            .workspace()
            .space(&space_a)
            .and_then(|space| space.cwd.clone())
            .as_deref()
            == Some(path_a.as_str()),
    );
    let terminal_a = reopened.terminals_of_tab()[0].clone();
    let record_a = records.get(&terminal_a).await.expect("终端 a 记录");
    check(
        &mut failures,
        "4.3 首个 pane 的终端 cwd 等于给定目录",
        record_a.cwd == path_a,
    );

    let dir_c = base.join("c");
    std::fs::create_dir_all(&dir_c).expect("目录 c");
    let path_c = dir_c.to_string_lossy().to_string();
    reopened
        .new_space_at(Some(&path_c), "wt-c")
        .await
        .expect("另一个 space");
    check(
        &mut failures,
        "4.4 打开前焦点在另一个 space",
        reopened.space() != space_a && reopened.workspace().spaces.len() == before_spaces + 2,
    );
    reopened
        .open_checkout(&checkout_a, "wt-a")
        .await
        .expect("打开已存在的 checkout");
    check(
        &mut failures,
        "4.4 已在场时只切焦点、不新建 space",
        reopened.space() == space_a && reopened.workspace().spaces.len() == before_spaces + 2,
    );

    reopened
        .open_checkout(&checkout_b, "wt-b")
        .await
        .expect("打开新的 checkout");
    let space_b = reopened.space().to_string();
    check(
        &mut failures,
        "4.4 不在场时新建 space 且 cwd 正确",
        space_b != space_a
            && reopened.workspace().spaces.len() == before_spaces + 3
            && reopened
                .workspace()
                .space(&space_b)
                .and_then(|space| space.cwd.clone())
                .as_deref()
                == Some(path_b.as_str()),
    );
    let terminal_b = reopened.terminals_of_tab()[0].clone();
    let record_b = records.get(&terminal_b).await.expect("终端 b 记录");
    check(
        &mut failures,
        "4.4 新 checkout 的终端 cwd 正确",
        record_b.cwd == path_b,
    );

    reopened
        .close_space_at(&space_a)
        .await
        .expect("关闭 checkout 的 space");
    check(
        &mut failures,
        "4.4 关闭 linked checkout 的 space 后保留其他 space 和 checkout",
        reopened.workspace().space(&space_a).is_none()
            && reopened.workspace().space(&space_b).is_some()
            && std::path::Path::new(&path_a).is_dir()
            && reopened.workspace().spaces.len() == before_spaces + 2,
    );
    let stable = reopened.workspace().spaces.len();

    // 1.4 新 space 沿用当前 space 的 cwd
    let focused_cwd = reopened.space_cwd();
    reopened.new_space().await.expect("沿用的 space");
    let inherited = reopened.space().to_string();
    check(
        &mut failures,
        "1.4 新 space 沿用当前 space 的 cwd",
        reopened
            .workspace()
            .space(&inherited)
            .and_then(|space| space.cwd.clone())
            .as_deref()
            == focused_cwd.as_deref(),
    );
    reopened.close_space().await.expect("关掉沿用的 space");
    check(
        &mut failures,
        "1.4 关掉沿用的 space 后结构回到原样",
        reopened.workspace().spaces.len() == stable,
    );

    // 4.3 按标识关闭 space、tab 与 pane
    let home_space = reopened.space().to_string();
    let home_tab = reopened.tab().to_string();
    reopened.new_space().await.expect("新建 space");
    let extra_space = reopened.space().to_string();
    reopened
        .close_space_at(&extra_space)
        .await
        .expect("关闭指定 space");
    check(
        &mut failures,
        "4.3 close_space_at 关掉指定 space 并重选焦点",
        reopened.workspace().space(&extra_space).is_none()
            && reopened.workspace().space(&home_space).is_some()
            && reopened.space() == home_space,
    );
    check(
        &mut failures,
        "4.3 close_space_at 拒绝已不存在的 space",
        reopened.close_space_at(&extra_space).await.is_err(),
    );

    let extra_tab = reopened.new_tab().await.expect("新建 tab");
    reopened
        .close_tab_at(&home_space, &extra_tab)
        .await
        .expect("关闭指定 tab");
    check(
        &mut failures,
        "4.3 close_tab_at 关掉指定 tab 并重选焦点",
        reopened.workspace().tab(&home_space, &extra_tab).is_none()
            && reopened.tab() == home_tab,
    );
    check(
        &mut failures,
        "4.3 close_tab_at 拒绝已不存在的 tab",
        reopened.close_tab_at(&home_space, &extra_tab).await.is_err(),
    );

    let panes_before = panes(&reopened);
    let extra_pane = reopened.split(Dir::H).await.expect("分屏");
    reopened
        .close_pane_at(&home_space, &home_tab, &extra_pane)
        .await
        .expect("关闭指定 pane");
    check(
        &mut failures,
        "4.3 close_pane_at 只关掉指定 pane 并保持焦点",
        panes(&reopened) == panes_before && reopened.focus().is_some(),
    );
    check(
        &mut failures,
        "4.3 close_pane_at 拒绝已不存在的 pane",
        reopened
            .close_pane_at(&home_space, &home_tab, &extra_pane)
            .await
            .is_err(),
    );

    reopened.save().await.expect("保存结构");
    drop(records);
    drop(reopened);
    drop(second);
    let third = session::connect(name.as_deref(), None)
        .await
        .expect("第三次连接 core");
    let mut reopened = App::open(
        Terminals::new(third.client()),
        Documents::new(third.client()),
    )
    .await
    .expect("重开结构");
    check(
        &mut failures,
        "4.3 重启后 Space.cwd 仍在",
        reopened
            .workspace()
            .spaces
            .iter()
            .any(|space| space.cwd.as_deref() == Some(path_b.as_str())),
    );
    // 1.4 新 space 的默认名取仓库根目录名
    let cwd = reopened.space_cwd().expect("space 有 cwd");
    let suggested = reopened.suggested_space_label().await;
    check(
        &mut failures,
        "1.4 新 space 默认名取仓库根目录名",
        suggested == repo_label(&cwd),
    );

    // 6.1 按索引切换 space 与 tab
    let spaces: Vec<String> = reopened
        .workspace()
        .spaces
        .iter()
        .map(|space| space.id.clone())
        .collect();
    reopened.select_space_index(spaces.len()).expect("切 space");
    check(
        &mut failures,
        "6.1 switch_workspace 按索引选中",
        reopened.space() == spaces[spaces.len() - 1],
    );
    let space_before = reopened.space().to_string();
    reopened
        .select_space_index(spaces.len() + 5)
        .expect("越界切 space");
    check(
        &mut failures,
        "6.1 switch_workspace 越界不改选择",
        reopened.space() == space_before && reopened.space() == spaces[spaces.len() - 1],
    );
    let tabs: Vec<String> = reopened
        .workspace()
        .space(reopened.space())
        .expect("space")
        .tabs
        .iter()
        .map(|tab| tab.id.clone())
        .collect();
    reopened.select_tab_index(tabs.len()).expect("切 tab");
    check(
        &mut failures,
        "6.1 switch_tab 按索引选中",
        reopened.tab() == tabs[tabs.len() - 1],
    );
    let tab_before = reopened.tab().to_string();
    reopened
        .select_tab_index(tabs.len() + 5)
        .expect("越界切 tab");
    check(
        &mut failures,
        "6.1 switch_tab 越界不改选择",
        reopened.tab() == tab_before && reopened.tab() == tabs[tabs.len() - 1],
    );

    // 5.2 按 pane 标识跨 space 与 tab 聚焦
    let current_space = reopened.space().to_string();
    let target = reopened
        .workspace()
        .spaces
        .iter()
        .find(|space| space.id != current_space && !space.tabs.is_empty())
        .and_then(|space| {
            space.tabs.iter().find_map(|tab| {
                let mut found = Vec::new();
                tab.tree.panes(&mut found);
                found
                    .first()
                    .map(|(pane, _)| (space.id.clone(), tab.id.clone(), pane.to_string()))
            })
        });
    check(
        &mut failures,
        "5.2 结构里存在另一个 space 的 pane 可供跨 space 聚焦",
        target.is_some(),
    );
    if let Some((space, tab, pane)) = target {
        let moved = reopened
            .focus_pane_anywhere(&pane)
            .await
            .expect("跨 space 聚焦");
        check(
            &mut failures,
            "5.2 跨 space 聚焦后 space/tab/focus 与结构文档一致",
            moved
                && reopened.space() == space
                && reopened.tab() == tab
                && reopened.focus().as_deref() == Some(pane.as_str()),
        );
    }
    let focus_before = reopened.focus();
    let missing = reopened
        .focus_pane_anywhere("no-such-pane")
        .await
        .expect("不存在");
    check(
        &mut failures,
        "5.2 不存在的 pane 不改变焦点",
        !missing && reopened.focus() == focus_before,
    );

    // 4.3 目标 pane 已不在结构里时 last_pane 不动
    let home_tab = reopened.tab().to_string();
    let other_tab = reopened.new_tab().await.expect("新建 tab");
    let origin = reopened.focus().expect("焦点");
    reopened.observe_focus();
    reopened.select_tab(&home_tab).expect("回原 tab");
    reopened.observe_focus();
    reopened.select_tab(&other_tab).expect("回新 tab");
    reopened.observe_focus();
    reopened.close_tab().await.expect("关掉新 tab");
    reopened.observe_focus();
    let focused_now = reopened.focus().expect("焦点");
    reopened.last_pane().await.expect("目标已删除");
    check(
        &mut failures,
        "4.3 目标 pane 已不在结构里时 last_pane 不动",
        reopened.focus().as_deref() == Some(focused_now.as_str()) && origin != focused_now,
    );

    reopened.save().await.expect("保存结构");
    let _ = std::fs::remove_dir_all(&base);

    // 2.5 重命名 app 拥有的对象写 adoptions，不改 label 来源
    let terminal = reopened
        .terminals_of_tab()
        .first()
        .cloned()
        .expect("真实终端地址");
    let docs_after = Documents::new(third.client());
    let current = docs_after.read(DOC).await.expect("读取结构");
    let mut structure: Workspace =
        serde_json::from_value(current.value.clone()).expect("结构内容");
    let app_space_id = format!("sp{:032x}", 0x51a1);
    let app_tab_id = format!("tb{:032x}", 0x51a2);
    let app_pane_id = format!("pf{:031x}", 0x51a3);
    structure.spaces.push(Space {
        id: app_space_id.clone(),
        order: structure.spaces.len() as u32,
        label: "app-origin".to_string(),
        custom_label: true,
        cwd: None,
        worktree: None,
        tabs: vec![Tab {
            id: app_tab_id.clone(),
            order: 0,
            label: "app-tab".to_string(),
            custom_label: false,
            zoomed: false,
            tree: Node::Leaf(Leaf {
                pane: app_pane_id.clone(),
                terminal,
                label: None,
                right_click_passthrough: false,
                overlay: None,
            }),
            focus: app_pane_id,
        }],
    });
    docs_after
        .write(
            DOC,
            serde_json::to_value(&structure).expect("结构序列化"),
            current.version,
        )
        .await
        .expect("写入 app space");
    let mut renaming = App::open(
        Terminals::new(third.client()),
        Documents::new(third.client()),
    )
    .await
    .expect("重开结构");
    renaming
        .rename_space_at(&app_space_id, "renamed-app-space")
        .await
        .expect("重命名 app space");
    renaming
        .rename_tab_at(&app_space_id, &app_tab_id, "renamed-app-tab")
        .await
        .expect("重命名 app tab");
    let space = renaming.workspace().space(&app_space_id).expect("space");
    let tab = renaming
        .workspace()
        .tab(&app_space_id, &app_tab_id)
        .expect("tab");
    check(
        &mut failures,
        "2.5 重命名后 space/tab 的 label 来自新名且 tab 为用户命名",
        space.label == "renamed-app-space"
            && tab.label == "renamed-app-tab"
            && tab.custom_label,
    );
    let saved = docs_after.read(DOC).await.expect("读取重命名后的结构");
    let saved_structure: Workspace =
        serde_json::from_value(saved.value).expect("结构内容");
    check(
        &mut failures,
        "2.5 显式改名清除旧 adoptions 并入队共享改名",
        !saved_structure.adoptions.contains_key(&app_space_id)
            && !saved_structure.adoptions.contains_key(&app_tab_id)
            && saved_structure.pending_shared.iter().any(|op| {
                matches!(&op.kind, hertc::workspace::sync::SharedOpKind::RenameSpace { space, name, .. }
                    if space == &app_space_id && name == "renamed-app-space")
            })
            && saved_structure.pending_shared.iter().any(|op| {
                matches!(&op.kind, hertc::workspace::sync::SharedOpKind::RenameTab { tab, name, .. }
                    if tab == &app_tab_id && name == "renamed-app-tab")
            }),
    );
    check(
        &mut failures,
        "2.5 旧 adoptions 不再记录 app 改名",
        saved_structure.adoptions.is_empty(),
    );
    let local_space = saved_structure
        .spaces
        .iter()
        .find(|space| !is_app_space_id(&space.id))
        .map(|space| space.id.clone())
        .expect("本地 space");
    renaming
        .rename_space_at(&local_space, "renamed-local")
        .await
        .expect("重命名本地 space");
    let after_local = docs_after.read(DOC).await.expect("读取本地重命名");
    let after_local: Workspace =
        serde_json::from_value(after_local.value).expect("结构内容");
    check(
        &mut failures,
        "2.5 重命名本地对象不写 adoptions",
        !after_local.adoptions.contains_key(&local_space),
    );

    // 5.2 打开 integrations 浮层后 esc 关闭并回到普通模式
    let rows = Target::ALL.map(|target| Row {
        target,
        status: Status::NotInstalled,
        available: true,
    });
    let mut router = Router::new(KeyMap::defaults());
    let mut overlays = Overlays::new();
    overlays.open(Overlay::integrations(rows), &mut router);
    let opened = router.stack().top() == Mode::Overlay;
    let outcome = overlays
        .active_mut()
        .map(|overlay| overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
        .unwrap_or(OverlayOutcome::None);
    overlays.close(&mut router);
    check(
        &mut failures,
        "5.2 esc 关闭 integrations 浮层回到普通模式",
        opened && outcome == OverlayOutcome::Close && router.stack().top() == Mode::Normal,
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
