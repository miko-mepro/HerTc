//! worktree 的 shell 行构造与输出解析。
//!
//! 这里是全项目唯一生成 worktree 命令的地方：值一律单引号包裹并转义，
//! 分支名先过 [`validate_branch`]，默认目录由目标机器的 `$HOME` 展开。

use std::time::Duration;

use hc_proto::client::CallError;
use hertc_engine::terminal::{ExecError, ExecResult, Terminals};

use crate::git::probe::{PROBE_TIMEOUT, absolute_path, probe_env};
use crate::worktree::model::{CreatePlan, RawEntry};

/// 只读命令的环境前缀：不因凭据提示挂住，不写可选锁。
const READ_ONLY_ENV: &str = "GIT_TERMINAL_PROMPT=0 GIT_OPTIONAL_LOCKS=0";

/// 分支名里一律拒绝的 shell 元字符。
const SHELL_META: &str = "'\"`$;|&<>()\\*?~#";

/// `git worktree list --porcelain` 的只读命令。
pub fn list_line() -> &'static str {
    "GIT_TERMINAL_PROMPT=0 GIT_OPTIONAL_LOCKS=0 git worktree list --porcelain"
}

/// 在同一 machine 列出 checkout 并解析物理目录。支持 `-z` 的 Git 以 NUL 分隔字段。
pub async fn list(
    terminals: &Terminals<'_>,
    cwd: &str,
    machine: Option<&str>,
    timeout: Duration,
) -> Result<Vec<RawEntry>, WorktreeError> {
    let line = format!("{} -z", list_line());
    let result = terminals.exec_sh(&line, Some(cwd), probe_env(), machine, timeout).await?;
    let legacy = result.code == Some(129) && !result.timed_out && result.signal.is_none();
    let result = if legacy {
        terminals.exec_sh(list_line(), Some(cwd), probe_env(), machine, timeout).await?
    } else {
        result
    };
    let text = output_text(&result)?;
    if !legacy && !text.is_empty() && !text.ends_with("\0\0") {
        return Err(WorktreeError::Reply("worktree 列表不完整".into()));
    }
    let mut entries = parse_list(&text);
    for batch in entries.chunks_mut(16) {
        let mut line = String::from("set --");
        for entry in batch.iter() {
            if !absolute_path(&entry.path) {
                return Err(WorktreeError::Reply("worktree 列表缺少绝对路径".into()));
            }
            line.push(' ');
            line.push_str(&quote(&entry.path));
        }
        line.push_str(r#"
for path do
    if cd -P "$path" 2>/dev/null; then
        case "$OSTYPE" in msys*) printf '%s' "$(pwd -PW)" ;; *) printf '%s' "$PWD" ;; esac
    fi
    printf '\000'
done"#);
        let result = terminals.exec_sh(&line, Some(cwd), probe_env(), machine, timeout).await?;
        let paths = output_text(&result)?;
        let mut fields = paths.split('\0');
        for entry in batch {
            match fields.next() {
                Some("") => (),
                Some(path) if absolute_path(path) => entry.checkout_path = Some(path.into()),
                _ => return Err(WorktreeError::Reply("worktree 列表的物理路径无效".into())),
            }
        }
        if fields.next() != Some("") || fields.next().is_some() {
            return Err(WorktreeError::Reply("worktree 列表与物理路径数量不符".into()));
        }
    }
    Ok(entries)
}

/// 在所选目录复核 checkout 根，输出目标机器解析符号链接后的物理路径。
pub const CHECKOUT_PATH_LINE: &str = "\
prefix=$(git rev-parse --show-prefix) || exit 1
if [ -n \"$prefix\" ]; then printf '%s\\n' '所选 checkout 的路径已变化' >&2; exit 1; fi
case \"$OSTYPE\" in msys*) pwd -PW ;; *) pwd -P ;; esac";

pub async fn resolve_checkout_path(
    terminals: &Terminals<'_>,
    cwd: &str,
    machine: Option<&str>,
) -> Result<String, WorktreeError> {
    let result = terminals.exec_sh(CHECKOUT_PATH_LINE, Some(cwd), probe_env(), machine, PROBE_TIMEOUT).await?;
    checkout_path(&result)
}

pub fn checkout_path(result: &ExecResult) -> Result<String, WorktreeError> {
    let text = output_text(result)?;
    let cwd = text.strip_suffix('\n').unwrap_or(&text);
    if !absolute_path(cwd) || cwd.contains('\0') {
        return Err(WorktreeError::Reply("未取得所选 checkout 的绝对路径".into()));
    }
    Ok(cwd.to_owned())
}

/// 解析 `list_line` 的输出；块内字段原样落进 [`RawEntry`]。
///
/// 块以 `worktree <path>` 开头，空行分块；`HEAD` 行与未知行跳过，末块没有空行也收下。
pub fn parse_list(out: &str) -> Vec<RawEntry> {
    if out.contains('\0') {
        parse_list_fields(out.split('\0'))
    } else {
        parse_list_fields(out.lines())
    }
}

fn parse_list_fields<'a>(fields: impl Iterator<Item = &'a str>) -> Vec<RawEntry> {
    let mut entries = Vec::new();
    let mut current: Option<RawEntry> = None;
    for line in fields {
        if line.is_empty() {
            if let Some(entry) = current.take() {
                entries.push(entry);
            }
            continue;
        }
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(entry) = current.take() {
                entries.push(entry);
            }
            current = Some(RawEntry {
                path: path.to_string(),
                ..RawEntry::default()
            });
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        if let Some(branch) = line.strip_prefix("branch ") {
            entry.branch = Some(branch.to_string());
        } else if line == "bare" {
            entry.is_bare = true;
        } else if line == "detached" {
            entry.is_detached = true;
        } else if line == "prunable" || line.starts_with("prunable ") {
            entry.is_prunable = true;
        } else if line == "locked" || line.starts_with("locked ") {
            entry.is_locked = true;
        }
    }
    if let Some(entry) = current.take() {
        entries.push(entry);
    }
    entries
}

/// 分支名闸门：拒绝空串、`-` 开头、空白、`..`、控制字符与 shell 元字符。
pub fn validate_branch(branch: &str) -> Result<(), WorktreeError> {
    if branch.is_empty() {
        return Err(WorktreeError::Invalid("分支名不能为空".to_string()));
    }
    if branch.starts_with('-') {
        return Err(WorktreeError::Invalid("分支名不能以 - 开头".to_string()));
    }
    if branch.chars().count() > 200 {
        return Err(WorktreeError::Invalid("分支名最长 200 个字符".to_string()));
    }
    if branch.chars().any(char::is_whitespace) {
        return Err(WorktreeError::Invalid("分支名不能包含空白".to_string()));
    }
    if branch.chars().any(char::is_control) {
        return Err(WorktreeError::Invalid("分支名不能包含控制字符".to_string()));
    }
    if branch.contains("..") {
        return Err(WorktreeError::Invalid("分支名不能包含 ..".to_string()));
    }
    if let Some(ch) = branch.chars().find(|ch| SHELL_META.contains(*ch)) {
        return Err(WorktreeError::Invalid(format!(
            "分支名不能包含 shell 元字符 {ch}"
        )));
    }
    Ok(())
}

/// `show-ref --verify --quiet` 用退出码 0、1 分别表示分支存在和缺失。
pub fn branch_exists_line(branch: &str) -> String {
    let refname = quote(&format!("refs/heads/{branch}"));
    read_only(&format!("git show-ref --verify --quiet {refname}"))
}

pub fn branch_exists(result: &ExecResult) -> Result<bool, WorktreeError> {
    if result.code == Some(1) && !result.timed_out && result.signal.is_none() {
        return Ok(false);
    }
    check_exit(result)?;
    Ok(true)
}

/// 在目标机器上展开配置的 `~` 目录。绝对目录可以直接用于创建和打开。
pub fn directory_line(directory: &str) -> Option<String> {
    directory.starts_with('~').then(|| {
        let path = shell_path(directory);
        format!(r#"case "$OSTYPE" in msys*) dir=$(cygpath -am {path}) || exit 1; printf '%s' "$dir" ;; *) case "${{HOME-}}" in /*) printf '%s' {path} ;; *) printf '%s\n' 'worktrees.directory 需要目标机器的绝对 HOME' >&2; exit 1 ;; esac ;; esac"#)
    })
}

/// 一次 `git worktree add`：`existing_branch` 决定检出已有分支还是新建分支。
pub fn create_line(plan: &CreatePlan) -> Result<String, WorktreeError> {
    validate_branch(&plan.branch)?;
    let repo_root = quote(&plan.repo_root);
    let path = shell_path(&plan.path);
    let branch = quote(&plan.branch);
    let mut line = format!("git -C {repo_root} worktree add");
    if plan.existing_branch {
        line.push_str(&format!(" {path} {branch}"));
    } else {
        line.push_str(&format!(" -b {branch} {path}"));
        if let Some(base) = &plan.base {
            line.push_str(&format!(" {}", quote(base)));
        }
    }
    Ok(line)
}

/// 判脏：输出非空即视为有未提交改动或未跟踪文件。
pub fn dirty_line(path: &str) -> String {
    read_only(&format!("git -C {} status --porcelain --untracked-files=all", shell_path(path)))
}

/// 一次 `git worktree remove`；`force` 为真才带 `--force`。
pub fn remove_line(repo_root: &str, path: &str, force: bool) -> String {
    let path = shell_path(path);
    let repo_root = quote(repo_root);
    let mut line = format!("git -C {repo_root} worktree remove");
    if force {
        line.push_str(" --force");
    }
    line.push_str(&format!(" {path}"));
    line
}

/// `git status --porcelain` 的输出是否表示脏。
pub fn is_dirty(status_out: &str) -> bool {
    !status_out.trim().is_empty()
}

/// 成功回包中的修改或未跟踪文件足以触发强制确认。只有完整的空输出能确认干净。
pub fn checkout_has_dirty_files(result: &ExecResult) -> Result<bool, WorktreeError> {
    check_exit(result)?;
    let dirty = is_dirty(&String::from_utf8_lossy(&result.stdout));
    if result.truncated && !dirty {
        return Err(WorktreeError::Reply("git status 的输出已截断".into()));
    }
    Ok(dirty)
}

/// 把一次 `machine.exec` 的结果读成 stdout 文本。
///
/// 超时、非零退出、被信号结束都归入 [`WorktreeError::Call`]，原因优先取 git 的
/// stderr 里的致命/错误行（无前缀时退回首条非空行）；stdout 不是 UTF-8 归入 [`WorktreeError::Reply`]。
pub fn output_text(result: &ExecResult) -> Result<String, WorktreeError> {
    check_exit(result)?;
    if result.truncated {
        return Err(WorktreeError::Reply("worktree 命令的输出已截断".to_string()));
    }
    String::from_utf8(result.stdout.clone())
        .map_err(|_| WorktreeError::Reply("worktree 命令的输出不是 UTF-8".to_string()))
}

pub(crate) fn check_exit(result: &ExecResult) -> Result<(), WorktreeError> {
    if result.timed_out {
        return Err(WorktreeError::Call("worktree 命令超时".to_string()));
    }
    if result.code != Some(0) || result.signal.is_some() {
        return Err(WorktreeError::Call(failed_reason(result)));
    }
    Ok(())
}

fn read_only(command: &str) -> String {
    format!("{READ_ONLY_ENV} {command}")
}

/// 单引号包裹一个值；内部单引号按 `'\''` 转义，值里其余字符原样保留。
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// 路径参数：默认目录的 `~` 交给目标机器的 `$HOME`，其余路径单引号包裹。
fn shell_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        format!("\"$HOME\"/{}", quote(rest))
    } else if path == "~" {
        "\"$HOME\"".to_string()
    } else {
        quote(path)
    }
}

fn failed_reason(result: &ExecResult) -> String {
    let stderr = String::from_utf8_lossy(&result.stderr);
    let mut first = None;
    for line in stderr.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if first.is_none() {
            first = Some(line);
        }
        if is_error_line(line) {
            return line.to_string();
        }
    }
    if let Some(line) = first {
        return line.to_string();
    }
    match (result.code, result.signal) {
        (Some(code), _) => format!("worktree 命令退出码 {code}"),
        (None, Some(signal)) => format!("worktree 命令被信号 {signal} 结束"),
        (None, None) => "worktree 命令没有正常结束".to_string(),
    }
}

fn is_error_line(line: &str) -> bool {
    line.starts_with("fatal:")
        || line.starts_with("fatal :")
        || line.starts_with("error:")
        || line.starts_with("error :")
        || line.starts_with("致命错误")
        || line.starts_with("错误：")
}

/// worktree 操作的失败原因；每种都带可读文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeError {
    /// 输入本身不合法：分支名、路径或参数。
    Invalid(String),
    /// 调用失败：连接断开、超时、core 不提供 `machine.exec`。
    Call(String),
    /// 回复无法使用：非 base64、非 UTF-8。
    Reply(String),
    /// core 不提供所需方法。
    Unsupported(String),
}

impl std::fmt::Display for WorktreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorktreeError::Invalid(reason) => write!(f, "{reason}"),
            WorktreeError::Call(reason) => write!(f, "{reason}"),
            WorktreeError::Reply(reason) => write!(f, "{reason}"),
            WorktreeError::Unsupported(reason) => write!(f, "{reason}"),
        }
    }
}

impl std::error::Error for WorktreeError {}

impl From<ExecError> for WorktreeError {
    fn from(error: ExecError) -> Self {
        match error {
            ExecError::Call(CallError::Unsupported { method, reason }) => {
                WorktreeError::Unsupported(format!("{method} 不可用：{reason}"))
            }
            ExecError::MissingShell => WorktreeError::Call(error.to_string()),
            ExecError::Call(error) => WorktreeError::Call(error.to_string()),
            ExecError::Base64(field) => {
                WorktreeError::Reply(format!("machine.exec 的 {field} 不是 base64"))
            }
        }
    }
}
