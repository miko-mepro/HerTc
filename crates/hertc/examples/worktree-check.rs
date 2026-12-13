//! 验证 worktree 事实层：slug、默认路径、porcelain 解析、分支闸门、shell 行与失败分类。

use hc_proto::client::CallError;
use hertc::worktree::model::{CreatePlan, RawEntry, branch_slug, default_path};
use hertc::worktree::probe::{self, WorktreeError};
use hertc_engine::terminal::{ExecError, ExecResult};

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn exec(stdout: &str, code: i32) -> ExecResult {
    ExecResult {
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
        code: Some(code),
        signal: None,
        timed_out: false,
        truncated: false,
        ms: 10,
    }
}

fn entry(path: &str) -> RawEntry {
    RawEntry {
        path: path.to_string(),
        ..RawEntry::default()
    }
}

fn plan(path: &str, branch: &str, base: Option<&str>, existing_branch: bool) -> CreatePlan {
    CreatePlan {
        repo_root: "/repo".to_string(),
        branch: branch.to_string(),
        base: base.map(str::to_string),
        path: path.to_string(),
        label: branch_slug(branch),
        existing_branch,
    }
}

fn main() {
    let mut failures = 0;

    // ---- 2.1 branch_slug ----
    check(
        &mut failures,
        "2.1 feat/login 折叠为 feat-login",
        branch_slug("feat/login") == "feat-login",
    );
    check(
        &mut failures,
        "2.1 连续分隔符折叠为一个 -",
        branch_slug("feat//log__in") == "feat-log-in",
    );
    check(
        &mut failures,
        "2.1 去首尾 -",
        branch_slug("/feat-login/") == "feat-login",
    );
    let blank = branch_slug("  /  ");
    check(
        &mut failures,
        "2.1 全非字母数字得到非空兜底",
        !blank.is_empty() && blank == "worktree",
    );
    let long = "A".repeat(80);
    check(&mut failures, "2.1 路径保留完整 ASCII 分支并转为小写", branch_slug(&long) == long.to_ascii_lowercase());

    // ---- 2.2 default_path ----
    check(
        &mut failures,
        "2.2 默认路径保留 ~ 并拼接仓库名与 slug",
        default_path("~/worktrees", "herdr", "feat/login") == "~/worktrees/herdr/feat-login",
    );
    check(
        &mut failures,
        "2.2 目录尾斜杠不产生双斜杠",
        default_path("/srv/wt/", "herdr", "feat/login") == "/srv/wt/herdr/feat-login",
    );

    // ---- 2.2 parse_list：单块 ----
    let single = "worktree /repo\nHEAD abc1234\nbranch refs/heads/main\n";
    let mut want = entry("/repo");
    want.branch = Some("refs/heads/main".to_string());
    check(
        &mut failures,
        "2.2 单块解析 path 与 branch",
        probe::parse_list(single) == vec![want],
    );

    // ---- 2.2 parse_list：多块（末块无空行） ----
    let multi = "\
worktree /repo
HEAD abc1234
branch refs/heads/main

worktree /wt/feat
HEAD def5678
branch refs/heads/feat";
    let mut want_a = entry("/repo");
    want_a.branch = Some("refs/heads/main".to_string());
    let mut want_b = entry("/wt/feat");
    want_b.branch = Some("refs/heads/feat".to_string());
    check(
        &mut failures,
        "2.2 多块且末块无空行",
        probe::parse_list(multi) == vec![want_a, want_b],
    );

    // ---- 2.2 parse_list：detached ----
    let detached = "worktree /wt/detached\nHEAD abc1234\ndetached\n";
    let mut want = entry("/wt/detached");
    want.is_detached = true;
    check(
        &mut failures,
        "2.2 detached 记录且不丢条目",
        probe::parse_list(detached) == vec![want],
    );

    // ---- 2.2 parse_list：bare + prunable + locked ----
    let odd = "\
worktree /bare
bare

worktree /gone
HEAD abc1234
detached
prunable gitdir file points to non-existent location
locked 手工锁定
";
    let mut want_bare = entry("/bare");
    want_bare.is_bare = true;
    let mut want_gone = entry("/gone");
    want_gone.is_detached = true;
    want_gone.is_prunable = true;
    want_gone.is_locked = true;
    check(
        &mut failures,
        "2.2 bare、prunable、locked 原样记录",
        probe::parse_list(odd) == vec![want_bare, want_gone],
    );

    // ---- 2.2 parse_list：CRLF、路径含空格与中文 ----
    let crlf = "\
worktree /tmp/我的 仓库/main\r
HEAD abc1234\r
branch refs/heads/main\r
\r
worktree /tmp/另一个 目录/feat\r
HEAD def5678\r
branch refs/heads/feat";
    let mut want_a = entry("/tmp/我的 仓库/main");
    want_a.branch = Some("refs/heads/main".to_string());
    let mut want_b = entry("/tmp/另一个 目录/feat");
    want_b.branch = Some("refs/heads/feat".to_string());
    check(
        &mut failures,
        "2.2 CRLF 且路径含空格与中文",
        probe::parse_list(crlf) == vec![want_a, want_b],
    );

    // ---- 2.3 validate_branch：每类拒绝 ----
    for (what, branch) in [
        ("空串", String::new()),
        ("- 开头", "-bad".to_string()),
        ("含空格", "has space".to_string()),
        ("含 tab", "has\ttab".to_string()),
        ("含 ..", "a..b".to_string()),
        ("含控制字符", "a\u{7}b".to_string()),
        ("超长", "a".repeat(201)),
    ] {
        check(
            &mut failures,
            &format!("2.3 拒绝{what}"),
            matches!(
                probe::validate_branch(&branch),
                Err(WorktreeError::Invalid(_))
            ),
        );
    }
    for ch in [
        '\'', '"', '`', '$', ';', '|', '&', '<', '>', '(', ')', '\\', '*', '?', '~', '#',
    ] {
        let branch = format!("a{ch}b");
        check(
            &mut failures,
            &format!("2.3 拒绝 shell 元字符 {ch:?}"),
            matches!(
                probe::validate_branch(&branch),
                Err(WorktreeError::Invalid(_))
            ),
        );
    }
    check(
        &mut failures,
        "2.3 feat/login-2 通过",
        probe::validate_branch("feat/login-2") == Ok(()),
    );

    // ---- 2.4 只读命令的环境变量 ----
    let list = probe::list_line();
    check(
        &mut failures,
        "2.4 list 带只读环境变量",
        list.contains("GIT_TERMINAL_PROMPT=0")
            && list.contains("GIT_OPTIONAL_LOCKS=0")
            && list.contains("git worktree list --porcelain"),
    );
    let exists = probe::branch_exists_line("feat/login");
    check(
        &mut failures,
        "2.4 branch_exists 带只读环境变量并转义 ref",
        exists.contains("GIT_TERMINAL_PROMPT=0")
            && exists.contains("GIT_OPTIONAL_LOCKS=0")
            && exists.contains("show-ref --verify --quiet")
            && exists.contains("'refs/heads/feat/login'"),
    );

    // ---- 2.4 引号转义：值不构成独立命令 ----
    let evil = "/tmp/it's/; touch pwned";
    let dirty = probe::dirty_line(evil);
    check(
        &mut failures,
        "2.4 含 ' 的路径按 '\\'' 转义",
        dirty.contains("'/tmp/it'\\''s/; touch pwned'"),
    );
    check(
        &mut failures,
        "2.4 ; 落在单引号内且 dirty 无 --force",
        dirty.contains("GIT_OPTIONAL_LOCKS=0") && !dirty.contains("--force"),
    );
    check(
        &mut failures,
        "2.4 git status 显式列出全部未跟踪文件",
        dirty.ends_with(" status --porcelain --untracked-files=all") && dirty.contains("git -C "),
    );
    let evil_plan = plan(evil, "feat/login", None, false);
    let evil_line = probe::create_line(&evil_plan).expect("line");
    check(
        &mut failures,
        "2.4 create 的路径同样被转义",
        evil_line.contains("'/tmp/it'\\''s/; touch pwned'"),
    );

    // ---- 2.4 create_line：新建分支（无/有 base） ----
    let fresh = plan("~/worktrees/herdr/feat-login", "feat/login", None, false);
    let line = probe::create_line(&fresh).expect("line");
    let home = std::env::var("HOME").unwrap_or_default();
    check(
        &mut failures,
        "2.4 新建分支以 git -C '<repo_root>' worktree add 开头",
        line.starts_with("git -C '/repo' worktree add"),
    );
    check(
        &mut failures,
        "2.4 新建分支用 -b 且默认目录走 \"$HOME\"",
        line.contains("-b 'feat/login'")
            && line.contains("\"$HOME\"/'worktrees/herdr/feat-login'")
            && (home.is_empty() || !line.contains(&home)),
    );
    check(
        &mut failures,
        "2.4 新建分支不带 base 时不追加起点",
        !line.contains("origin/main") && !line.contains("HEAD"),
    );
    let based = plan(
        "~/worktrees/herdr/feat-login",
        "feat/login",
        Some("origin/main"),
        false,
    );
    let line = probe::create_line(&based).expect("line");
    check(
        &mut failures,
        "2.4 有 base 时追加为末参数",
        line.ends_with(" 'origin/main'") && line.contains("-b 'feat/login'"),
    );

    // ---- 2.4 create_line：检出已有分支 ----
    let existing = plan("/srv/wt/herdr/feat-login", "feat/login", None, true);
    let line = probe::create_line(&existing).expect("line");
    check(
        &mut failures,
        "2.4 已有分支形式为 <path> <branch> 且无 -b",
        line == "git -C '/repo' worktree add '/srv/wt/herdr/feat-login' 'feat/login'",
    );

    // ---- 2.4 create_line：非法分支拒绝 ----
    let bad = plan("/srv/wt/herdr/x", "bad branch", None, false);
    check(
        &mut failures,
        "2.4 非法分支不生成命令",
        matches!(probe::create_line(&bad), Err(WorktreeError::Invalid(_))),
    );

    // ---- 2.4 remove_line：--force 只在强制时出现 ----
    let plain = probe::remove_line("/srv/herdr", "/srv/wt/herdr/feat", false);
    check(
        &mut failures,
        "2.4 非强制删除不带 --force",
        plain == "git -C '/srv/herdr' worktree remove '/srv/wt/herdr/feat'"
            && !plain.contains("--force"),
    );
    let forced = probe::remove_line("/srv/herdr", "/srv/wt/herdr/feat", true);
    check(
        &mut failures,
        "2.4 强制删除带 --force",
        forced == "git -C '/srv/herdr' worktree remove --force '/srv/wt/herdr/feat'",
    );

    // ---- 2.5 is_dirty ----
    check(
        &mut failures,
        "2.5 完整的空输出确认 checkout 干净",
        probe::checkout_has_dirty_files(&exec("", 0)) == Ok(false),
    );
    check(
        &mut failures,
        "2.5 仅空白的输出不算脏",
        probe::checkout_has_dirty_files(&exec("  \n\t\n", 0)) == Ok(false)
            && probe::checkout_has_dirty_files(&ExecResult { truncated: true, ..exec("", 0) }).is_err(),
    );
    check(
        &mut failures,
        "2.5 有改动或未跟踪文件即脏",
        probe::checkout_has_dirty_files(&exec(" M file\n?? new\n", 0)) == Ok(true)
            && probe::checkout_has_dirty_files(&ExecResult { truncated: true, ..exec("?? new", 0) }) == Ok(true)
            && probe::checkout_has_dirty_files(&exec("?? new", 128)).is_err(),
    );

    // ---- 2.5 output_text：成功与失败分类 ----
    check(
        &mut failures,
        "2.5 空输出成功不算失败",
        probe::output_text(&exec("", 0)) == Ok(String::new()),
    );
    check(
        &mut failures,
        "2.5 正常输出原样返回",
        probe::output_text(&exec("worktree /repo\n", 0)) == Ok("worktree /repo\n".to_string()),
    );

    let mut failed = exec("", 128);
    failed.stderr = b"fatal: detected dubious ownership\n".to_vec();
    check(
        &mut failures,
        "2.5 非零退出保留 git 原始 stderr",
        probe::output_text(&failed)
            == Err(WorktreeError::Call(
                "fatal: detected dubious ownership".to_string(),
            )),
    );

    let mut failed = exec("", 129);
    failed.stderr.clear();
    check(
        &mut failures,
        "2.5 非零退出没有 stderr 时带退出码",
        probe::output_text(&failed)
            == Err(WorktreeError::Call("worktree 命令退出码 129".to_string())),
    );

    let mut signalled = exec("", 0);
    signalled.code = None;
    signalled.signal = Some(9);
    check(
        &mut failures,
        "2.5 code 为 None 且有信号时归入 Call",
        probe::output_text(&signalled)
            == Err(WorktreeError::Call(
                "worktree 命令被信号 9 结束".to_string(),
            )),
    );

    let mut silent = exec("", 0);
    silent.code = None;
    check(
        &mut failures,
        "2.5 code 与信号都缺时归入 Call",
        probe::output_text(&silent)
            == Err(WorktreeError::Call("worktree 命令没有正常结束".to_string())),
    );

    let mut timed_out = exec("", 0);
    timed_out.timed_out = true;
    check(
        &mut failures,
        "2.5 超时归入 Call",
        matches!(probe::output_text(&timed_out), Err(WorktreeError::Call(_))),
    );

    let mut garbled = exec("", 0);
    garbled.stdout = vec![0xff, 0xfe];
    check(
        &mut failures,
        "2.5 非 UTF-8 输出归入 Reply",
        matches!(probe::output_text(&garbled), Err(WorktreeError::Reply(_))),
    );

    // ---- 2.5 From<ExecError> ----
    check(
        &mut failures,
        "2.5 Base64 归入 Reply",
        matches!(
            WorktreeError::from(ExecError::Base64("stdout")),
            WorktreeError::Reply(_)
        ),
    );
    check(
        &mut failures,
        "2.5 Unsupported 归入 Unsupported",
        matches!(
            WorktreeError::from(ExecError::Call(CallError::Unsupported {
                method: "machine.exec".to_string(),
                reason: "不可用".to_string(),
            })),
            WorktreeError::Unsupported(_)
        ),
    );
    check(
        &mut failures,
        "2.5 调用失败归入 Call",
        matches!(
            WorktreeError::from(ExecError::Call(CallError::Timeout)),
            WorktreeError::Call(_)
        ),
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
