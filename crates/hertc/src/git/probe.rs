//! git 探针：命令构造、输出解析与缺失语义。
//!
//! 探针只跑读取类子命令，不刷新索引、不建锁；事实来自 cwd 所属机器上的 git，
//! 解析只认 git 自己的输出，不重算 ref 语义。

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use hertc_engine::terminal::{ExecError, Terminals};

/// 一次探针的超时；只读命令超出这个时间说明仓库不可用。
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// 探针环境：不因凭据提示挂住，不写可选锁，限定本地对象不联网。
pub fn probe_env() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
        ("GIT_OPTIONAL_LOCKS".to_string(), "0".to_string()),
        ("GIT_NO_LAZY_FETCH".to_string(), "1".to_string()),
        ("GIT_ALLOW_PROTOCOL".to_string(), String::new()),
    ])
}

/// 探针的 shell 行，结果按 `key\tvalue` 打印。
///
/// 空的 `GIT_ALLOW_PROTOCOL` 将查询限定在本地对象，兼容尚无 `--no-lazy-fetch` 的 Git。
/// 非仓库时静默退出 0（空输出），由解析判为无事实；没有 git 可执行文件时
/// 打印一行 `error no-git`，与"不是仓库"区分开。
pub const PROBE_LINE: &str = "\
command -v git >/dev/null 2>&1 || { printf 'error\\tno-git\\n'; exit 0; }
export GIT_ALLOW_PROTOCOL=
root=$(LC_ALL=C git rev-parse --show-toplevel 2>&1) || {
    case \"$root\" in
        'fatal: not a git repository'*) exit 0 ;;
        *) printf '%s\\n' \"$root\" >&2; exit 1 ;;
    esac
}
common_dir=$(git rev-parse --path-format=absolute --git-common-dir) || exit 1
git_dir=$(git rev-parse --absolute-git-dir) || exit 1
printf 'root\\t%s\\ncommon_dir\\t%s\\ngit_dir\\t%s\\n' \"$root\" \"$common_dir\" \"$git_dir\"
printf 'branch\\t%s\\n' \"$(git symbolic-ref --quiet --short HEAD 2>/dev/null)\"
printf 'sha\\t%s\\n' \"$(git rev-parse --short HEAD 2>/dev/null)\"
if counts=$(git rev-list --left-right --count '@{u}...HEAD' 2>/dev/null); then
    printf 'count\\t%s\\n' \"$counts\"
fi";

/// 一个 pane 的仓库事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoFacts {
    /// 当前 checkout 的根（绝对路径）。
    pub repo_root: String,
    /// 同一仓库各 checkout 共用的 Git 目录。
    pub common_dir: String,
    /// 当前 checkout 的 Git 目录。
    pub git_dir: String,
    /// 分支名；detached HEAD 时为 `None`。
    pub branch: Option<String>,
    /// 短 sha；仓库还没有提交时为 `None`。
    pub short_sha: Option<String>,
    /// 领先上游的提交数；没有上游或比较失败时为 `None`。
    pub ahead: Option<u32>,
    /// 落后上游的提交数；没有上游或比较失败时为 `None`。
    pub behind: Option<u32>,
}

impl RepoFacts {
    pub fn branch_or_sha(&self) -> Option<&str> {
        self.branch
            .as_deref()
            .filter(|name| !name.is_empty())
            .or(self.short_sha.as_deref())
    }
}

/// Git for Windows 返回 C:/...，远端 Unix checkout 仍使用 /...。
pub fn absolute_path(path: &str) -> bool {
    path.starts_with('/')
        || matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

/// 按目标机器取一次仓库与 checkout 的事实。
pub async fn query(
    terminals: &Terminals<'_>,
    cwd: &str,
    machine: Option<&str>,
) -> Result<RepoFacts, ProbeError> {
    let exec = terminals
        .exec_sh(PROBE_LINE, Some(cwd), probe_env(), machine, PROBE_TIMEOUT)
        .await?;
    from_exec(&exec)
}

/// 探针失败的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeError {
    /// cwd 不在仓库内。
    NotRepository,
    /// 目标机器上没有 git 可执行文件。
    NoGit,
    /// 命令本身没跑成：超时、非零退出、连接或 core 不支持。
    Call(String),
    /// 回复看不懂：输出不是 UTF-8 或格式偏离。
    Reply(String),
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProbeError::NotRepository => write!(f, "git：当前目录不在仓库内"),
            ProbeError::NoGit => write!(f, "git：找不到 git 可执行文件"),
            ProbeError::Call(reason) => write!(f, "git：{reason}"),
            ProbeError::Reply(reason) => write!(f, "git：{reason}"),
        }
    }
}

impl std::error::Error for ProbeError {}

impl ProbeError {
    /// cwd 不在仓库内，或目标机器上没有 git：此时没有可用的仓库事实。
    pub fn missing_repository(&self) -> bool {
        matches!(self, Self::NotRepository | Self::NoGit)
    }

    /// 是否值得在状态行提示：仓库之外的目录与空仓库是常态，不是故障。
    pub fn reportable(&self) -> bool {
        matches!(
            self,
            ProbeError::NoGit | ProbeError::Call(_) | ProbeError::Reply(_)
        )
    }
}

impl From<ExecError> for ProbeError {
    fn from(error: ExecError) -> Self {
        // 未安装 Git 时沿用 NoGit，避免关闭普通 space 被缺少 sh.exe 阻断。
        #[cfg(windows)]
        if matches!(error, ExecError::MissingShell)
            && !std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .any(|dir| dir.is_absolute() && dir.join("git.exe").is_file())
        {
            return ProbeError::NoGit;
        }
        ProbeError::Call(error.to_string())
    }
}

/// 解读一次 `machine.exec` 的结果。
pub fn from_exec(result: &hertc_engine::terminal::ExecResult) -> Result<RepoFacts, ProbeError> {
    if result.timed_out {
        return Err(ProbeError::Call("探针超时".to_string()));
    }
    if result.code != Some(0) {
        return Err(ProbeError::Call(failed_reason(result)));
    }
    if result.truncated {
        return Err(ProbeError::Reply("输出已截断".to_string()));
    }
    let text = std::str::from_utf8(&result.stdout)
        .map_err(|_| ProbeError::Reply("输出不是 UTF-8".to_string()))?;
    parse(text)
}

/// 解析探针的输出；每行是 `key\tvalue`。
pub fn parse(stdout: &str) -> Result<RepoFacts, ProbeError> {
    let mut root = "";
    let mut common_dir = "";
    let mut git_dir = "";
    let mut branch: Option<&str> = None;
    let mut short_sha: Option<&str> = None;
    let mut counts: Option<&str> = None;
    for line in stdout.lines() {
        let Some((key, value)) = line.split_once('\t') else {
            continue;
        };
        match key {
            "error" if value == "no-git" => return Err(ProbeError::NoGit),
            "root" => root = value,
            "common_dir" => common_dir = value,
            "git_dir" => git_dir = value,
            "branch" if !value.is_empty() && value != "HEAD" => branch = Some(value),
            "sha" if !value.is_empty() => short_sha = Some(value),
            "count" if !value.is_empty() => counts = Some(value),
            _ => {}
        }
    }
    if root.is_empty() {
        return Err(ProbeError::NotRepository);
    }
    if ![root, common_dir, git_dir]
        .iter()
        .all(|path| absolute_path(path))
    {
        return Err(ProbeError::Reply("缺少绝对路径".to_string()));
    }
    let (behind, ahead) = match counts {
        Some(text) => {
            let mut parts = text.split_whitespace();
            match (
                parts.next().and_then(|value| value.parse::<u32>().ok()),
                parts.next().and_then(|value| value.parse::<u32>().ok()),
                parts.next(),
            ) {
                (Some(behind), Some(ahead), None) => (Some(behind), Some(ahead)),
                _ => (None, None),
            }
        }
        None => (None, None),
    };
    Ok(RepoFacts {
        repo_root: root.to_string(),
        common_dir: common_dir.to_string(),
        git_dir: git_dir.to_string(),
        branch: branch.map(str::to_string),
        short_sha: short_sha.map(str::to_string),
        ahead,
        behind,
    })
}

fn failed_reason(result: &hertc_engine::terminal::ExecResult) -> String {
    let stderr = String::from_utf8_lossy(&result.stderr);
    let line = stderr.lines().next().unwrap_or_default().trim();
    if !line.is_empty() {
        return line.to_string();
    }
    match (result.code, result.signal) {
        (Some(code), _) => format!("探针退出码 {code}"),
        (None, Some(signal)) => format!("探针被信号 {signal} 结束"),
        (None, None) => "探针没有正常结束".to_string(),
    }
}

/// 终端地址拆成 (机器, 该机器上的地址)；本地地址没有机器前缀。
pub fn machine_of(address: &str) -> Option<(&str, &str)> {
    address
        .split_once('/')
        .filter(|(machine, rest)| !machine.is_empty() && !rest.is_empty())
}
