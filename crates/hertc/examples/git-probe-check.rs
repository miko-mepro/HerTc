//! 经本机 core 的 `machine.exec` 核对 Git 与 worktree 探针。
//! 用法见 `git-probe-check --help`。

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::SystemTime;

use hertc::git::probe::{self, PROBE_LINE, PROBE_TIMEOUT, ProbeError};
use hertc::worktree::probe as worktree_probe;
use hertc_engine::session;
use hertc_engine::terminal::Terminals;

const USAGE: &str = "git-probe-check [<session>] [--checkout <本机已有目录>]\n带 --checkout 时只读核对指定 checkout 或其子目录。省略时创建临时仓库。";

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn git_output(dir: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new("git")
        .current_dir(dir)
        .envs(probe::probe_env())
        .args(args)
        .output()
}

fn git_bytes(dir: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let output = git_output(dir, args)?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "git {args:?}：{}",
            String::from_utf8_lossy(&output.stderr).trim_end()
        )));
    }
    Ok(output.stdout)
}

fn text(bytes: Vec<u8>) -> io::Result<String> {
    let mut value =
        String::from_utf8(bytes).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    if value.ends_with('\n') {
        value.pop();
    }
    Ok(value)
}

fn optional_git(dir: &Path, args: &[&str]) -> io::Result<Option<String>> {
    let output = git_output(dir, args)?;
    output
        .status
        .success()
        .then(|| text(output.stdout))
        .transpose()
}

/// 造一个 ahead 2 / behind 1 的仓库，返回 (仓库路径, 上游路径)。
fn make_repo(base: &Path) -> (PathBuf, PathBuf) {
    let git = |dir: &Path, args: &[&str]| {
        let output = Command::new("git")
            .current_dir(dir)
            .envs(probe::probe_env())
            .env("GIT_ALLOW_PROTOCOL", "file")
            .args(args)
            .output()
            .expect("执行 Git fixture 命令");
        assert!(
            output.status.success(),
            "创建 Git fixture 失败 git {args:?}：{}",
            String::from_utf8_lossy(&output.stderr).trim_end()
        );
    };
    let repo = base.join("repo");
    let upstream = base.join("upstream");
    std::fs::create_dir_all(&repo).expect("mkdir repo");
    git(&repo, &["init", "-q", "-b", "main", "."]);
    git(&repo, &["config", "user.email", "check@example.com"]);
    git(&repo, &["config", "user.name", "check"]);
    std::fs::write(repo.join("f"), "1\n").expect("write f");
    git(&repo, &["add", "f"]);
    git(&repo, &["commit", "-qm", "one"]);

    let status = Command::new("git")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .args([
            "clone",
            "-q",
            repo.to_str().expect("utf8"),
            upstream.to_str().expect("utf8"),
        ])
        .status()
        .expect("clone");
    assert!(status.success(), "git clone failed");

    git(
        &repo,
        &["remote", "add", "origin", upstream.to_str().expect("utf8")],
    );
    git(&repo, &["fetch", "-q", "origin"]);
    git(
        &repo,
        &["branch", "-q", "--set-upstream-to=origin/main", "main"],
    );

    // 本地两个提交。
    for n in 2..=3 {
        std::fs::write(repo.join("f"), format!("{n}\n")).expect("write f");
        git(&repo, &["commit", "-qam", &format!("local {n}")]);
    }
    // 上游一个提交，再取回来：behind 1。
    std::fs::write(upstream.join("u"), "up\n").expect("write u");
    git(&upstream, &["config", "user.email", "check@example.com"]);
    git(&upstream, &["config", "user.name", "check"]);
    git(&upstream, &["add", "u"]);
    git(&upstream, &["commit", "-qm", "upstream"]);
    git(&repo, &["fetch", "-q", "origin"]);
    (repo, upstream)
}

fn index_meta(path: &Path) -> io::Result<Option<(SystemTime, u64)>> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some((meta.modified()?, meta.len()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn locks(dir: &Path) -> io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let name = entry?.file_name();
        if Path::new(&name)
            .extension()
            .is_some_and(|ext| ext == "lock")
        {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

async fn check_checkout(
    terminals: &Terminals<'_>,
    dir: &Path,
    failures: &mut u32,
) -> Result<probe::RepoFacts, Box<dyn std::error::Error>> {
    let cwd = dir.to_str().ok_or("checkout 路径不是 UTF-8")?;
    let git = |args: &[&str]| text(git_bytes(dir, args)?);
    let root = git(&["rev-parse", "--show-toplevel"])?;
    let common_dir = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    let git_dir = git(&["rev-parse", "--absolute-git-dir"])?;
    let index = git(&["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
    let branch = optional_git(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    let sha = optional_git(dir, &["rev-parse", "--verify", "--short", "HEAD"])?;
    let counts = optional_git(dir, &["rev-list", "--left-right", "--count", "@{u}...HEAD"])?;
    let (behind, ahead) = match counts.as_deref() {
        Some(line) => {
            let mut fields = line.split_whitespace();
            let behind: u32 = fields.next().ok_or("缺少 behind")?.parse()?;
            let ahead: u32 = fields.next().ok_or("缺少 ahead")?.parse()?;
            (Some(behind), Some(ahead))
        }
        None => (None, None),
    };
    let status = || {
        git_bytes(
            dir,
            &[
                "-c",
                "core.fsmonitor=false",
                "status",
                "--porcelain",
                "--ignore-submodules=all",
                "-z",
            ],
        )
    };
    let lock_files =
        || -> io::Result<_> { Ok((locks(Path::new(&git_dir))?, locks(Path::new(&common_dir))?)) };
    let before_status = status()?;
    let before_index = index_meta(Path::new(&index))?;
    let before_locks = lock_files()?;

    let facts = probe::query(terminals, cwd, None).await?;
    check(
        failures,
        "6.1 仓库根、Git common directory 与 checkout Git 目录均与 git 一致",
        facts.repo_root == root && facts.common_dir == common_dir && facts.git_dir == git_dir,
    );
    check(failures, "6.1 分支与 git 一致", facts.branch == branch);
    check(failures, "6.1 短 sha 与 git 一致", facts.short_sha == sha);
    check(
        failures,
        "6.1 领先/落后与 git 一致",
        facts.ahead == ahead && facts.behind == behind,
    );

    let listed = worktree_probe::list(terminals, cwd, None, PROBE_TIMEOUT).await?;
    let position = listed
        .iter()
        .position(|entry| !entry.is_bare && entry.checkout_path.as_ref() == Some(&root));
    check(
        failures,
        "worktree 列表包含当前 checkout，主 checkout 与 linked checkout 的归属吻合",
        position.is_some_and(|i| (i != 0) == (git_dir != common_dir)),
    );
    let mut unchanged = true;
    for _ in 0..3 {
        unchanged &= probe::query(terminals, &root, None).await? == facts;
    }
    check(
        failures,
        "指定目录与 checkout 根重复查询得到相同事实",
        unchanged,
    );
    let after_index = index_meta(Path::new(&index))?;
    check(
        failures,
        "6.2 探针不改工作树状态",
        status()? == before_status,
    );
    check(
        failures,
        "6.2 探针不改索引的修改时间与大小",
        after_index == before_index,
    );
    check(
        failures,
        "6.2 探针不留锁文件",
        lock_files()? == before_locks,
    );
    Ok(facts)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (session_name, checkout) = match args.as_slice() {
        [help] if help == "--help" || help == "-h" => {
            println!("{USAGE}");
            return Ok(());
        }
        [] => ("default", None),
        [name] if !name.as_encoded_bytes().starts_with(b"-") => (name.to_str().ok_or(USAGE)?, None),
        [flag, path] if flag == "--checkout" => ("default", Some(path)),
        [name, flag, path]
            if flag == "--checkout" && !name.as_encoded_bytes().starts_with(b"-") =>
        {
            (name.to_str().ok_or(USAGE)?, Some(path))
        }
        _ => return Err(USAGE.into()),
    };
    let checkout = checkout.map(std::fs::canonicalize).transpose()?;
    if checkout.as_ref().is_some_and(|dir| !dir.is_dir()) {
        return Err("--checkout 需要本机已有目录".into());
    }
    let connection = session::connect(Some(session_name), None).await?;
    let terminals = Terminals::new(connection.client());
    let mut failures = 0;
    if let Some(reason) = terminals.exec_unavailable() {
        if checkout.is_some() {
            return Err(format!("core 不提供 machine.exec：{reason}").into());
        }
        println!("SKIP core 不提供 machine.exec：{reason}");
        return Ok(());
    }

    if let Some(dir) = checkout {
        check_checkout(&terminals, &dir, &mut failures).await?;
    } else {
        let base = std::env::temp_dir().join(format!("hertc-git-{}", std::process::id()));
        std::fs::create_dir(&base)?;
        let (repo, _) = make_repo(&base);
        let subdir = repo.join("sub");
        std::fs::create_dir(&subdir)?;
        let facts = check_checkout(&terminals, &subdir, &mut failures).await?;
        check(
            &mut failures,
            "6.1 造出的仓库是 ahead 2 / behind 1",
            facts.ahead == Some(2) && facts.behind == Some(1),
        );

        let outside = base.join("outside");
        std::fs::create_dir(&outside)?;
        let mut env = probe::probe_env();
        env.insert(
            "GIT_CEILING_DIRECTORIES".into(),
            base.to_str().ok_or("临时目录不是 UTF-8")?.into(),
        );
        let output = terminals
            .exec(
                PROBE_LINE,
                Some(outside.to_str().ok_or("临时目录不是 UTF-8")?),
                env,
                None,
                PROBE_TIMEOUT,
            )
            .await?;
        check(
            &mut failures,
            "6.1 仓库之外的目录没有事实",
            matches!(probe::from_exec(&output), Err(ProbeError::NotRepository)),
        );
        std::fs::remove_dir_all(base)?;
    }

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
    Ok(())
}
