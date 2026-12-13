//! 验证 git 探针：命令结果解析、缺失语义与事实板的触发模型（无需 core）。

use std::time::{Duration, Instant};

use hertc::git::board::{GitBoard, PanePlace};
use hertc::git::probe::{self, ProbeError, RepoFacts};
use hertc_engine::terminal::ExecResult;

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

fn place(cwd: &str) -> PanePlace {
    PanePlace {
        cwd: cwd.to_string(),
        machine: None,
    }
}

fn facts(
    root: &str,
    branch: Option<&str>,
    sha: Option<&str>,
    ahead: Option<u32>,
    behind: Option<u32>,
) -> RepoFacts {
    RepoFacts {
        repo_root: root.to_string(),
        common_dir: format!("{root}/.git"),
        git_dir: format!("{root}/.git"),
        branch: branch.map(str::to_string),
        short_sha: sha.map(str::to_string),
        ahead,
        behind,
    }
}

fn main() {
    let mut failures = 0;

    // 2.1 普通分支：四段输出齐全
    let normal = exec(
        "root\t/home/u/repo\ncommon_dir\t/home/u/repo/.git\ngit_dir\t/home/u/repo/.git\nbranch\tmain\nsha\tabc1234\ncount\t1\t2\n",
        0,
    );
    check(
        &mut failures,
        "2.1 普通分支解析出全部字段",
        probe::from_exec(&normal)
            == Ok(facts(
                "/home/u/repo",
                Some("main"),
                Some("abc1234"),
                Some(2),
                Some(1),
            )),
    );

    // 2.1 detached HEAD：没有分支名，靠短 sha
    let detached = exec(
        "root\t/home/u/repo\ncommon_dir\t/home/u/repo/.git\ngit_dir\t/home/u/repo/.git\nbranch\tHEAD\nsha\tabc1234\ncount\t0\t0\n",
        0,
    );
    check(
        &mut failures,
        "2.1 detached 只留短 sha",
        probe::from_exec(&detached)
            == Ok(facts(
                "/home/u/repo",
                None,
                Some("abc1234"),
                Some(0),
                Some(0),
            )),
    );

    // 2.1/2.2 无上游：分支与 sha 保留，计数为空
    let no_upstream = exec(
        "root\t/home/u/repo\ncommon_dir\t/home/u/repo/.git\ngit_dir\t/home/u/repo/.git\nbranch\ttopic\nsha\tabc1234\ncount\t\n",
        0,
    );
    check(
        &mut failures,
        "2.2 无上游保留分支与短 sha，计数为 None",
        probe::from_exec(&no_upstream)
            == Ok(facts(
                "/home/u/repo",
                Some("topic"),
                Some("abc1234"),
                None,
                None,
            )),
    );

    // 2.1 rev-list 失败：输出不是两个数字，计数同样为 None
    let bad_count = exec(
        "root\t/home/u/repo\ncommon_dir\t/home/u/repo/.git\ngit_dir\t/home/u/repo/.git\nbranch\tmain\nsha\tabc1234\ncount\t0 0 incomplete\n",
        0,
    );
    check(
        &mut failures,
        "2.1 计数解析失败只丢计数",
        probe::from_exec(&bad_count)
            == Ok(facts(
                "/home/u/repo",
                Some("main"),
                Some("abc1234"),
                None,
                None,
            )),
    );

    // 2.1/2.2 非仓库：空输出判为无事实
    check(
        &mut failures,
        "2.2 非仓库不产生事实",
        probe::from_exec(&exec("", 0)) == Err(ProbeError::NotRepository),
    );

    // 2.2 目标机器没有 git
    check(
        &mut failures,
        "2.2 没有 git 可执行文件",
        probe::from_exec(&exec("error\tno-git\n", 0)) == Err(ProbeError::NoGit),
    );

    let unborn = exec(
        "root\t/home/u/empty\ncommon_dir\t/home/u/empty/.git\ngit_dir\t/home/u/empty/.git\nbranch\tmain\n",
        0,
    );
    check(
        &mut failures,
        "空仓库保留真实分支及 checkout 归属",
        probe::from_exec(&unborn) == Ok(facts("/home/u/empty", Some("main"), None, None, None)),
    );

    // 2.2 超时与退出码都不是事实
    let mut timed_out = exec("", 0);
    timed_out.timed_out = true;
    check(
        &mut failures,
        "2.2 超时不产生事实",
        matches!(probe::from_exec(&timed_out), Err(ProbeError::Call(_))),
    );
    let mut failed = exec("", 128);
    failed.stderr = b"fatal: detected dubious ownership\n".to_vec();
    check(
        &mut failures,
        "2.2 非零退出带上 git 自己的报错",
        probe::from_exec(&failed)
            == Err(ProbeError::Call(
                "fatal: detected dubious ownership".to_string(),
            )),
    );

    // 2.2 输出不是 UTF-8
    let mut garbled = exec("", 0);
    garbled.stdout = vec![0xff, 0xfe];
    check(
        &mut failures,
        "2.2 非 UTF-8 输出判为回复异常",
        matches!(probe::from_exec(&garbled), Err(ProbeError::Reply(_))),
    );

    let now = Instant::now();
    let main = facts("/repo", Some("main"), Some("abc1234"), Some(2), Some(1));
    let mut board = GitBoard::new();
    for (pane, cwd) in [
        ("a", "/repo/one"),
        ("b", "/repo/two"),
        ("same-cwd", "/repo/one"),
    ] {
        board.set_place(pane, Some(place(cwd)));
        board.request_now(pane, now);
    }
    let request = board.next(now).expect("第一个位置");
    check(
        &mut failures,
        "同一连接同一时刻只跑一次探针",
        board.next(now).is_none(),
    );
    board.request_place(request.place.clone(), now);
    let finished = board.finish(&request, Ok(main.clone())).expect("结果匹配");
    check(
        &mut failures,
        "worktree 查询加入在途探针",
        finished.requested.contains(&request.place),
    );
    check(
        &mut failures,
        "同 cwd 的 pane 共用事实",
        board.shared_facts(&["a", "same-cwd"]) == Some(&main),
    );
    check(
        &mut failures,
        "不同 cwd 的归属由实际探针确认",
        board.facts("b").is_none(),
    );
    let subdir = board.next(now).expect("另一个位置");
    board.finish(&subdir, Ok(main.clone()));
    for pane in ["a", "b", "same-cwd"] {
        board.request_now(pane, now);
    }
    let refresh = board.next(now).expect("已确认 checkout 的刷新");
    board.finish(&refresh, Ok(main.clone()));
    check(
        &mut failures,
        "已确认的 checkout 只刷新一次",
        board.next(now).is_none(),
    );

    let remote = PanePlace {
        cwd: "/repo/one".into(),
        machine: Some("omen".into()),
    };
    board.set_place("remote", Some(remote.clone()));
    board.request_now("remote", now);
    let request = board.next(now).expect("远端位置");
    check(
        &mut failures,
        "同名 cwd 保留原 machine",
        request.place == remote,
    );
    let topic = facts("/repo", Some("topic"), Some("abc1234"), None, None);
    board.finish(&request, Ok(topic.clone()));
    check(
        &mut failures,
        "同名 checkout 按 machine 隔离",
        board.facts("a") == Some(&main)
            && board.facts("remote") == Some(&topic)
            && board.shared_facts(&["a", "remote"]).is_none(),
    );

    board.note_output("a", now);
    board.note_output("b", now + Duration::from_millis(400));
    check(
        &mut failures,
        "同 checkout 持续输出延长 800 ms 去抖",
        board.next(now + Duration::from_millis(1199)).is_none(),
    );
    let after_quiet = now + Duration::from_millis(1200);
    let request = board.next(after_quiet).expect("输出静默");
    board.note_output("a", after_quiet);
    board.finish(&request, Ok(main.clone()));
    check(
        &mut failures,
        "在途期间的新输出独立去抖",
        board
            .next(after_quiet + Duration::from_millis(799))
            .is_none(),
    );
    let again = board
        .next(after_quiet + Duration::from_millis(800))
        .expect("补发");
    board.finish(&again, Ok(main.clone()));
    check(
        &mut failures,
        "空闲后保留分支且不调用 Git",
        board.next(now + Duration::from_secs(31)).is_none() && board.facts("a") == Some(&main),
    );

    let mut board = GitBoard::new();
    board.set_place("a", Some(place("/repo")));
    board.request_now("a", now);
    let old = board.next(now).expect("旧 cwd");
    board.set_place("a", Some(place("/elsewhere")));
    board.request_now("a", now);
    let finished = board.finish(&old, Ok(main));
    check(
        &mut failures,
        "旧 cwd 的结果不会写到新位置",
        finished.is_some_and(|item| !item.changed) && board.facts("a").is_none(),
    );
    let new = board.next(now).expect("新 cwd");
    check(
        &mut failures,
        "晚到的重复结果不结束新请求",
        new.place.cwd == "/elsewhere"
            && board.finish(&old, Ok(topic.clone())).is_none()
            && board.next(now).is_none(),
    );
    let finished = board
        .finish(&new, Err(ProbeError::NotRepository))
        .expect("新 cwd 已匹配");
    check(
        &mut failures,
        "非仓库清空事实并记录原因",
        finished.failure.as_deref() == Some("git：当前目录不在仓库内") && board.facts("a").is_none(),
    );
    check(
        &mut failures,
        "非仓库记入 no_repo",
        board.no_repo("a"),
    );

    board.set_place("a", Some(place("/repo")));
    board.request_now("a", now);
    let again = board.next(now).expect("换回仓库");
    board.finish(&again, Err(ProbeError::Call("超时".to_string())));
    check(
        &mut failures,
        "调用失败不算非仓库",
        !board.no_repo("a") && board.facts("a").is_none(),
    );

    board.set_place("a", Some(remote));
    board.request_now("a", now);
    let old = board.next(now).expect("重连前");
    board.invalidate_machine("omen");
    board.request_now("a", now);
    let new = board.next(now).expect("重连后");
    check(
        &mut failures,
        "machine 重连拒绝晚到结果",
        board.finish(&old, Ok(topic.clone())).is_none() && board.facts("a").is_none(),
    );
    board.finish(&new, Ok(topic.clone()));
    check(
        &mut failures,
        "machine 重连重新取得事实",
        board.facts("a") == Some(&topic),
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
