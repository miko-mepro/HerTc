//! 在真实 core 上验证 worktree 的列表、创建、打开、脏拒绝、强制删除与主工作树拒绝。

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hertc::app::App;
use hertc::git::probe::{self as git_probe, probe_env};
use hertc::overlay::overlay::{ApplyKind, ExecKind, ExecRequest, OverlayOutcome};
use hertc::overlay::worktree::open_remove;
use hertc::workspace::{state::DOC, worktree};
use hertc::worktree::model::{CreatePlan, RawEntry, Source, WorktreeEntry, WorktreeSpaceMembership, default_path};
use hertc::worktree::probe;
use hertc_engine::document::Documents;
use hertc_engine::session;
use hertc_engine::terminal::Terminals;
use serde_json::Value;

const TIMEOUT: Duration = Duration::from_secs(30);

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .envs(probe_env())
        .args(args)
        .output()
        .expect("运行 git");
    assert!(
        output.status.success(),
        "git {}：{}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

async fn snapshot_state(
    docs: &Documents<'_>,
    terminals: &Terminals<'_>,
    app: &App<'_>,
) -> (u64, Vec<String>, Vec<String>) {
    let version = docs.read(DOC).await.expect("读取结构版本").version;
    let spaces = app
        .workspace()
        .spaces
        .iter()
        .map(|space| space.id.clone())
        .collect();
    let mut terms: Vec<String> = terminals
        .list(true)
        .await
        .expect("列出 terminal")
        .terminals
        .into_iter()
        .map(|term| format!("{}:{}", term.address, term.state))
        .collect();
    terms.sort();
    (version, spaces, terms)
}

async fn entries(app: &App<'_>, source: &Source, raw: &[RawEntry]) -> Vec<WorktreeEntry> {
    let memberships = app.worktree_memberships(source.machine.as_deref()).await.expect("checkout 归属");
    worktree::entries(app.workspace(), &memberships, source, raw.to_vec())
}

fn enter() -> KeyEvent {
    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
}

async fn list(terminals: &Terminals<'_>, repo_root: &str) -> Vec<RawEntry> {
    probe::list(terminals, repo_root, None, TIMEOUT).await.expect("列出 worktree")
}

#[tokio::main]
async fn main() {
    let mut failures = 0;
    let name = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("HC_SESSION").ok());
    let connection = session::connect(name.as_deref(), None)
        .await
        .expect("连接 core");
    let terminals = Terminals::new(connection.client());

    let base = std::env::temp_dir().join(format!("hertc-wtflow-{}", std::process::id()));
    let repo = base.join("repo");
    let directory = base.join("worktrees");
    fs::create_dir_all(&repo).expect("仓库目录");
    fs::create_dir_all(&directory).expect("worktree 目录");
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "user.email", "flow@example.com"]);
    git(&repo, &["config", "user.name", "flow"]);
    fs::write(repo.join("README.md"), "flow\n").expect("写入文件");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    let repo_root = git(&repo, &["rev-parse", "--show-toplevel"]);

    // 本检查独占会话：先清空结构文档，保证从单 space 起步。
    let docs = Documents::new(connection.client());
    let current = docs.read(DOC).await.expect("读取结构");
    docs.write(DOC, Value::Null, current.version)
        .await
        .expect("清空结构");
    let mut app = App::open(
        Terminals::new(connection.client()),
        Documents::new(connection.client()),
    )
    .await
    .expect("打开结构");

    let source = Source {
        repo_key: format!("{repo_root}/.git"),
        repo_root: repo_root.clone(),
        repo_name: "repo".to_string(),
        machine: None,
    };

    // 列表：主工作树在首位，且只有它 is_linked 为假。
    let raw = list(&terminals, &repo_root).await;
    let listed = entries(&app, &source, &raw).await;
    check(
        &mut failures,
        "列表含主工作树且 is_linked 正确",
        listed.first().map(|entry| entry.path.as_str()) == Some(repo_root.as_str())
            && !listed[0].is_linked,
    );

    // 创建新分支 worktree。
    let branch = "feat/flow";
    let preview = default_path(&directory.to_string_lossy(), "repo", branch);
    let plan = CreatePlan {
        repo_root: repo_root.clone(),
        branch: branch.to_string(),
        base: None,
        path: preview.clone(),
        label: branch.to_string(),
        existing_branch: false,
    };
    let line = probe::create_line(&plan).expect("创建命令");
    let created = terminals
        .exec(&line, Some(&repo_root), probe_env(), None, TIMEOUT)
        .await
        .expect("创建 worktree");
    check(
        &mut failures,
        "创建新分支 worktree 成功",
        created.code == Some(0),
    );
    let top = terminals
        .exec(
            hertc::git::probe::PROBE_LINE,
            Some(&preview),
            probe_env(),
            None,
            TIMEOUT,
        )
        .await
        .expect("取 checkout 真实路径");
    let facts = hertc::git::probe::from_exec(&top).expect("checkout 事实");
    let checkout = facts.repo_root.clone();
    check(
        &mut failures,
        "checkout 真实路径可用",
        checkout == preview && Path::new(&checkout).is_dir(),
    );

    // 打开：新 space 的 cwd 等于真实路径；再次打开只切焦点。
    let facts = git_probe::query(&terminals, &checkout, None).await.expect("checkout 事实");
    let membership = WorktreeSpaceMembership::from_facts(&facts, None);
    let before = app.workspace().spaces.len();
    app.open_checkout(&membership, branch)
        .await
        .expect("打开 checkout");
    let opened = app.space().to_string();
    check(
        &mut failures,
        "open_checkout 后 space 的 cwd 等于 checkout 真实路径",
        app.workspace()
            .space(&opened)
            .and_then(|space| space.cwd.clone())
            .as_deref()
            == Some(checkout.as_str()),
    );
    app.new_space().await.expect("默认 space");
    let spaces = app.workspace().spaces.len();
    app.open_checkout(&membership, branch)
        .await
        .expect("再次打开 checkout");
    check(
        &mut failures,
        "已打开的 path 再次 open 只切焦点不新建 space",
        app.space() == opened && app.workspace().spaces.len() == spaces && spaces == before + 2,
    );

    // 列表回填已打开项。
    let raw = list(&terminals, &repo_root).await;
    let listed = entries(&app, &source, &raw).await;
    let linked = listed
        .iter()
        .find(|entry| entry.path == checkout)
        .cloned()
        .expect("linked worktree 在列表里");
    check(
        &mut failures,
        "列表的 linked 项带分支与已打开 space",
        linked.is_linked
            && linked.branch.as_deref() == Some(branch)
            && linked.open_space.as_deref() == Some(opened.as_str()),
    );

    // 真实 Git 创建失败 1：目标目录已占用。
    let occupied_path = directory.join("occupied-dir");
    fs::create_dir_all(&occupied_path).expect("占用目录");
    fs::write(occupied_path.join("keep.txt"), "occupied\n").expect("占用文件");
    let before_occupied = snapshot_state(&docs, &terminals, &app).await;
    let occupied_plan = CreatePlan {
        repo_root: repo_root.clone(),
        branch: "feat/occupied".to_string(),
        base: None,
        path: occupied_path.to_string_lossy().to_string(),
        label: "feat/occupied".to_string(),
        existing_branch: false,
    };
    let occupied_line = probe::create_line(&occupied_plan).expect("占用目录创建命令");
    let occupied_out = terminals
        .exec(&occupied_line, Some(&repo_root), probe_env(), None, TIMEOUT)
        .await
        .expect("执行占用目录创建");
    let occupied_stderr = String::from_utf8_lossy(&occupied_out.stderr);
    app.reload().await.expect("重载结构");
    let after_occupied = snapshot_state(&docs, &terminals, &app).await;
    check(
        &mut failures,
        "目标目录已占用创建失败且 doc_version/spaces/terminals 不变",
        occupied_out.code.is_some_and(|code| code != 0)
            && (occupied_stderr.contains("already exists")
                || occupied_stderr.contains("已经存在")
                || occupied_stderr.contains("已存在"))
            && before_occupied == after_occupied,
    );

    // 真实 Git 创建失败 2：分支已在另一 worktree 检出。
    let dup_path = default_path(&directory.to_string_lossy(), "repo", "feat/dup-checkout");
    let before_dup = snapshot_state(&docs, &terminals, &app).await;
    let dup_plan = CreatePlan {
        repo_root: repo_root.clone(),
        branch: branch.to_string(),
        base: None,
        path: dup_path.clone(),
        label: branch.to_string(),
        existing_branch: true,
    };
    let dup_line = probe::create_line(&dup_plan).expect("已检出分支创建命令");
    let dup_out = terminals
        .exec(&dup_line, Some(&repo_root), probe_env(), None, TIMEOUT)
        .await
        .expect("执行已检出分支创建");
    let dup_stderr = String::from_utf8_lossy(&dup_out.stderr);
    app.reload().await.expect("重载结构");
    let after_dup = snapshot_state(&docs, &terminals, &app).await;
    check(
        &mut failures,
        "已检出分支创建失败且 doc_version/spaces/terminals 不变",
        dup_out.code.is_some_and(|code| code != 0)
            && (dup_stderr.contains("already used by worktree")
                || dup_stderr.contains("already checked out")
                || dup_stderr.contains("已被工作树")
                || dup_stderr.contains("工作树"))
            && !Path::new(&dup_path).exists()
            && before_dup == after_dup,
    );

    // 脏 + git worktree lock 强制删除失败原位重建与解锁后删除。
    let locked_branch = "feat/locked";
    let locked_preview = default_path(&directory.to_string_lossy(), "repo", locked_branch);
    let locked_plan = CreatePlan {
        repo_root: repo_root.clone(),
        branch: locked_branch.to_string(),
        base: None,
        path: locked_preview.clone(),
        label: locked_branch.to_string(),
        existing_branch: false,
    };
    let locked_create_line = probe::create_line(&locked_plan).expect("创建 locked worktree 命令");
    let locked_created = terminals
        .exec(
            &locked_create_line,
            Some(&repo_root),
            probe_env(),
            None,
            TIMEOUT,
        )
        .await
        .expect("创建 locked worktree");
    check(
        &mut failures,
        "创建 locked 测试用 worktree 成功",
        locked_created.code == Some(0),
    );
    let locked_facts = git_probe::query(&terminals, &locked_preview, None)
        .await
        .expect("locked checkout 事实");
    let locked_checkout = locked_facts.repo_root.clone();
    let locked_membership = WorktreeSpaceMembership::from_facts(&locked_facts, None);
    app.open_checkout(&locked_membership, locked_branch)
        .await
        .expect("打开 locked checkout");
    let locked_space = app.space().to_string();
    let locked_pane = app
        .workspace()
        .ordered_panes()
        .into_iter()
        .find(|entry| entry.space == locked_space)
        .expect("locked space 下存在 pane");
    let locked_pane_id = locked_pane.pane.to_string();
    let t_old = locked_pane.terminal.to_string();
    fs::write(Path::new(&locked_checkout).join("locked-dirty.txt"), "dirty\n")
        .expect("写 locked 脏文件");
    git(
        &repo,
        &[
            "worktree",
            "lock",
            "--reason",
            "verify-rebuild",
            &locked_checkout,
        ],
    );
    let locked_dirty_out = terminals
        .exec(
            &probe::dirty_line(&locked_checkout),
            Some(&repo_root),
            probe_env(),
            None,
            TIMEOUT,
        )
        .await
        .expect("locked 判脏");
    check(
        &mut failures,
        "locked 脏文件让判脏为真",
        probe::checkout_has_dirty_files(&locked_dirty_out).expect("locked 判脏输出"),
    );
    let locked_remove_err =
        worktree::remove::execute(&docs, &terminals, &locked_space, &locked_membership, true)
            .await
            .err();
    app.reload().await.expect("重载 locked 删除失败后结构");
    let t_old_not_live = match terminals.get(&t_old).await {
        Ok(rec) => rec.state != "live",
        Err(err) if err.is_not_found() => true,
        Err(err) => panic!("读取 t_old 状态: {err}"),
    };
    let live_terms = terminals
        .list(false)
        .await
        .expect("列出 live terminals")
        .terminals;
    let t_old_absent_live = !live_terms.iter().any(|rec| rec.address == t_old);
    let rebuilt_entry = app
        .workspace()
        .ordered_panes()
        .into_iter()
        .find(|entry| entry.pane == locked_pane_id);
    let t_new = rebuilt_entry
        .map(|entry| entry.terminal.to_string())
        .unwrap_or_default();
    let t_new_rec = if !t_new.is_empty() {
        terminals.get(&t_new).await.ok()
    } else {
        None
    };
    check(
        &mut failures,
        "脏 + locked 强制删除失败原位重建 terminal 且清空 pending_worktree_remove",
        locked_remove_err.as_deref().is_some_and(|msg| {
            msg.contains("locked")
                || msg.contains("cannot remove")
                || msg.contains("锁定")
                || msg.contains("无法删除")
        }) && t_old_not_live
            && t_old_absent_live
            && Path::new(&locked_checkout).is_dir()
            && app.workspace().space(&locked_space).is_some()
            && rebuilt_entry.is_some_and(|entry| entry.space == locked_space)
            && t_new != t_old
            && t_new_rec.as_ref().is_some_and(|rec| {
                rec.state == "live" && rec.cwd == locked_checkout
            })
            && app.workspace().pending_worktree_remove.is_empty(),
    );
    git(&repo, &["worktree", "unlock", &locked_checkout]);
    let unlocked_remove =
        worktree::remove::execute(&docs, &terminals, &locked_space, &locked_membership, true)
            .await;
    app.reload().await.expect("重载解锁删除后结构");
    let raw_after_unlock = list(&terminals, &repo_root).await;
    check(
        &mut failures,
        "解锁后强制删除成功且清理 space 与列表项",
        unlocked_remove.is_ok()
            && !Path::new(&locked_checkout).exists()
            && app.workspace().space(&locked_space).is_none()
            && !entries(&app, &source, &raw_after_unlock)
                .await
                .iter()
                .any(|entry| entry.path == locked_checkout),
    );

    // 脏 checkout 删除被拒；强制删除成功且 space 已关。
    fs::write(Path::new(&checkout).join("dirty.txt"), "dirty\n").expect("写脏文件");
    let dirty_out = terminals
        .exec(
            &probe::dirty_line(&checkout),
            Some(&repo_root),
            probe_env(),
            None,
            TIMEOUT,
        )
        .await
        .expect("判脏");
    let dirty = probe::checkout_has_dirty_files(&dirty_out).expect("判脏输出");
    check(&mut failures, "脏文件让判脏为真", dirty);
    let mut remove = open_remove(&source, &linked);
    check(
        &mut failures,
        "删除首次确认先判脏",
        matches!(
            remove.handle_key(enter()),
            OverlayOutcome::Exec(ExecRequest {
                kind: ExecKind::Dirty,
                ..
            })
        ),
    );
    check(
        &mut failures,
        "脏 checkout 删除被拒",
        matches!(remove.resolve_dirty(dirty), OverlayOutcome::None) && remove.error().is_some(),
    );
    match remove.handle_key(enter()) {
        OverlayOutcome::Apply(request)
            if request.kind == ApplyKind::Remove && request.path == checkout && request.force =>
        {
            check(&mut failures, "脏 checkout 第二次确认带 --force", true);
        }
        _ => check(&mut failures, "脏 checkout 第二次确认带 --force", false),
    }
    worktree::remove::execute(&docs, &terminals, &opened, &membership, true)
        .await
        .expect("强制删除 worktree");
    app.reload().await.expect("重新读取结构");
    check(
        &mut failures,
        "强制删除成功后关闭对应 space",
        !Path::new(&checkout).exists() && app.workspace().space(&opened).is_none(),
    );
    let raw = list(&terminals, &repo_root).await;
    check(
        &mut failures,
        "删除后列表不再出现该项",
        !entries(&app, &source, &raw).await
            .iter()
            .any(|entry| entry.path == checkout),
    );

    // 主工作树删除被拒。
    let listed = entries(&app, &source, &raw).await;
    let main = listed
        .iter()
        .find(|entry| entry.path == repo_root)
        .cloned()
        .expect("主工作树在列表里");
    let mut main_remove = open_remove(&source, &main);
    check(
        &mut failures,
        "主工作树删除被拒",
        matches!(main_remove.handle_key(enter()), OverlayOutcome::None)
            && main_remove
                .error()
                .is_some_and(|error| error.contains("主工作树")),
    );

    let _ = fs::remove_dir_all(&base);
    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
