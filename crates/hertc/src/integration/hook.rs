//! hook 脚手架：用声明式 [`HookSpec`] 合成各 hook 类 target 的 POSIX shell 脚本。
//!
//! 恢复指令编码沿用既有实现：
//! `body = pid=<pid>:time=<unix_ts>:argv=<b64>,<b64>,...:cwd=<b64>`，
//! `mac = sha256(body + ":" + OSC7577_TOKEN)`，输出 `\033]7577;<body>:mac=<mac>\033\\`。
//! 需要上报 agent 状态的 target 另按 `state_events` 发 `\033]7501;state=<state>\033\\`。

use std::fmt::Write as _;
use std::path::Path;

/// 恢复 argv 中的单个参数描述。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeArg {
    /// 固定字面量参数，例如 `"claude"`、`"--resume"`。
    Literal(&'static str),
    /// 会话 ID 本身作为独立参数，例如 `["claude", "--resume", "<id>"]`。
    Session,
    /// 带前缀拼接会话 ID 作为单个参数，例如 `["copilot", "--resume=<id>"]`。
    PrefixedSession(&'static str),
}

/// hook 脚本的可选守卫与输入输出变体。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookGuard {
    /// `codex`：若继承的 `CODEX_THREAD_ID` 非空且与载荷 `session_id` 不同则静默退出。
    CodexThreadId,
    /// 优先从指定环境变量取会话 ID，为空再回退解析 stdin JSON（如 `GROK_SESSION_ID`）。
    EnvSessionFallback(&'static str),
    /// 直接向 `/dev/tty` 写 OSC 序列，并在 stdout 输出 `{}\n`（如 `antigravity-cli`）。
    TtyOutputAndEmptyJson,
}

/// hook 类 target 的参数化模板声明。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookSpec {
    /// 文件头 `HERDR_INTEGRATION_ID=` 与诊断前缀使用的 target 标签。
    pub id: &'static str,
    /// 文件头 `HERDR_INTEGRATION_VERSION=` 的期望版本号。
    pub version: u32,
    /// 从 stdin JSON 中依次尝试提取会话 ID 的字段名。
    pub session_field: &'static [&'static str],
    /// 恢复命令的 argv 模板（与上游 `agent_resume.rs` 一致）。
    pub resume_argv: &'static [ResumeArg],
    /// `(action, osc7501_state)` 映射；为空表示只报会话不报状态。
    pub state_events: &'static [(&'static str, &'static str)],
    /// target 特有的守卫或 I/O 变体。
    pub guards: &'static [HookGuard],
}

impl HookSpec {
    /// 是否由脚本自行写 `/dev/tty` 并在 stdout 输出 `{}\n`。
    pub fn tty_and_empty_json(&self) -> bool {
        self.guards
            .iter()
            .any(|guard| matches!(guard, HookGuard::TtyOutputAndEmptyJson))
    }

    /// 合成带 `HERDR_INTEGRATION_ID` 与 `HERDR_INTEGRATION_VERSION` 文件头的完整 POSIX shell 脚本。
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(2048);
        let tty_json = self.tty_and_empty_json();
        let finish_ok = if tty_json {
            "printf '{}\\n'; exit 0"
        } else {
            "exit 0"
        };

        let _ = writeln!(out, "#!/bin/sh");
        let _ = writeln!(out, "# HERDR_INTEGRATION_ID={}", self.id);
        let _ = writeln!(out, "# HERDR_INTEGRATION_VERSION={}", self.version);
        let _ = writeln!(
            out,
            "# 本文件由 integration 安装并整体覆盖；自定义 hook 放在同目录其它文件。"
        );
        if self.state_events.is_empty() {
            let _ = writeln!(
                out,
                "# 职责：在 OSC7577_TOKEN 存在时，把本会话写成 core 的恢复指令。"
            );
        } else {
            let _ = writeln!(
                out,
                "# 职责：上报 OSC 7501 状态，并在 OSC7577_TOKEN 存在时把本会话写成 core 的恢复指令。"
            );
        }
        if tty_json {
            let _ = writeln!(
                out,
                "# 前置条件：向 /dev/tty 输出 OSC 序列，stdout 输出 {{}} 以满足 agent hook 协议。"
            );
        } else {
            let _ = writeln!(
                out,
                "# 前置条件：标准输出指向 pane 的 tty，由 hook 命令完成重定向。"
            );
        }
        let _ = writeln!(out);
        let _ = writeln!(out, "set -u");
        let _ = writeln!(out);
        let _ = writeln!(out, "action=\"${{1:-session}}\"");

        if !self.state_events.is_empty() {
            let _ = writeln!(out, "case \"$action\" in");
            for (action, state) in self.state_events {
                let _ = writeln!(out, "    {action})");
                if tty_json {
                    let _ = writeln!(
                        out,
                        "        if [ -w /dev/tty ]; then printf '\\033]7501;state={state}\\033\\\\' >/dev/tty 2>/dev/null || true; fi"
                    );
                    let _ = writeln!(out, "        printf '{{}}\\n'");
                } else {
                    let _ = writeln!(out, "        printf '\\033]7501;state={state}\\033\\\\'");
                }
                let _ = writeln!(out, "        exit 0");
                let _ = writeln!(out, "        ;;");
            }
            let _ = writeln!(out, "esac");
            let _ = writeln!(out);
        }

        let _ = writeln!(out, "[ \"$action\" = \"session\" ] || {{ {finish_ok}; }}");
        let _ = writeln!(
            out,
            "[ -n \"${{OSC7577_TOKEN-}}\" ] || {{ {finish_ok}; }}"
        );
        let _ = writeln!(out);
        let _ = writeln!(out, "missing=\"\"");
        let _ = writeln!(out, "for tool in sed awk base64 date; do");
        let _ = writeln!(out, "    if ! command -v \"$tool\" >/dev/null 2>&1; then");
        let _ = writeln!(out, "        missing=\"$tool\"");
        let _ = writeln!(out, "        break");
        let _ = writeln!(out, "    fi");
        let _ = writeln!(out, "done");
        let _ = writeln!(out, "if [ -z \"$missing\" ] \\");
        let _ = writeln!(out, "    && ! command -v sha256sum >/dev/null 2>&1 \\");
        let _ = writeln!(out, "    && ! command -v shasum >/dev/null 2>&1; then");
        let _ = writeln!(out, "    missing=\"sha256sum\"");
        let _ = writeln!(out, "fi");
        let _ = writeln!(out, "if [ -n \"$missing\" ]; then");
        let _ = writeln!(
            out,
            "    printf 'herdr {} integration: missing required tool: %s\\n' \"$missing\" >&2",
            self.id
        );
        let _ = writeln!(out, "    exit 1");
        let _ = writeln!(out, "fi");
        let _ = writeln!(out);

        let _ = writeln!(out, "session=\"\"");
        for guard in self.guards {
            if let HookGuard::EnvSessionFallback(var) = guard {
                let _ = writeln!(out, "if [ -n \"${{{var}-}}\" ]; then");
                let _ = writeln!(out, "    session=\"${{{var}}}\"");
                let _ = writeln!(out, "fi");
            }
        }
        let _ = writeln!(out, "if [ -z \"$session\" ]; then");
        let _ = writeln!(out, "    input=$(sed -n '1,$p')");
        for field in self.session_field {
            let _ = writeln!(out, "    if [ -z \"$session\" ]; then");
            let _ = writeln!(
                out,
                "        session=$(printf '%s' \"$input\" \\"
            );
            let _ = writeln!(
                out,
                "            | sed -n 's/.*\"{field}\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p' \\"
            );
            let _ = writeln!(out, "            | sed -n '1p')");
            let _ = writeln!(out, "    fi");
        }
        let _ = writeln!(out, "fi");
        let _ = writeln!(out, "[ -n \"$session\" ] || {{ {finish_ok}; }}");

        let _ = writeln!(out, "case \"$session\" in");
        let _ = writeln!(out, "    *[!A-Za-z0-9._/-]*)");
        let _ = writeln!(
            out,
            "        printf 'herdr {} integration: invalid session id\\n' >&2",
            self.id
        );
        let _ = writeln!(out, "        exit 1");
        let _ = writeln!(out, "        ;;");
        let _ = writeln!(out, "esac");
        let _ = writeln!(out, "if [ \"${{#session}}\" -gt 256 ]; then");
        let _ = writeln!(
            out,
            "    printf 'herdr {} integration: invalid session id\\n' >&2",
            self.id
        );
        let _ = writeln!(out, "    exit 1");
        let _ = writeln!(out, "fi");

        for guard in self.guards {
            if matches!(guard, HookGuard::CodexThreadId) {
                let _ = writeln!(out, "inherited=\"${{CODEX_THREAD_ID-}}\"");
                let _ = writeln!(
                    out,
                    "if [ -n \"$inherited\" ] && [ \"$inherited\" != \"$session\" ]; then"
                );
                let _ = writeln!(out, "    {finish_ok}");
                let _ = writeln!(out, "fi");
            }
        }

        let _ = writeln!(out);
        let _ = writeln!(out, "cwd=$(pwd) || exit 1");
        let _ = writeln!(out, "case \"$cwd\" in");
        let _ = writeln!(out, "    /*) ;;");
        let _ = writeln!(out, "    *)");
        let _ = writeln!(
            out,
            "        printf 'herdr {} integration: cwd is not absolute\\n' >&2",
            self.id
        );
        let _ = writeln!(out, "        exit 1");
        let _ = writeln!(out, "        ;;");
        let _ = writeln!(out, "esac");
        let _ = writeln!(out);
        let _ = writeln!(out, "b64() {{");
        let _ = writeln!(
            out,
            "    printf '%s' \"$1\" | base64 | sed -e ':a' -e 'N' -e '$!ba' -e 's/[[:space:]]//g'"
        );
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        let _ = writeln!(out, "digest() {{");
        let _ = writeln!(out, "    if command -v sha256sum >/dev/null 2>&1; then");
        let _ = writeln!(out, "        sha256sum");
        let _ = writeln!(out, "    else");
        let _ = writeln!(out, "        shasum -a 256");
        let _ = writeln!(out, "    fi | awk '{{print $1}}'");
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
        let _ = writeln!(out, "time=$(date +%s) || exit 1");
        let _ = writeln!(out, "pid=${{PPID:-$$}}");

        let mut argv_parts = Vec::with_capacity(self.resume_argv.len());
        for arg in self.resume_argv {
            match arg {
                ResumeArg::Literal(lit) => argv_parts.push(format!("$(b64 {lit})")),
                ResumeArg::Session => argv_parts.push("$(b64 \"$session\")".to_string()),
                ResumeArg::PrefixedSession(prefix) => {
                    argv_parts.push(format!("$(b64 \"{prefix}$session\")"));
                }
            }
        }
        let _ = writeln!(out, "argv=\"{}\"", argv_parts.join(","));
        let _ = writeln!(out, "body=\"pid=$pid:time=$time:argv=$argv:cwd=$(b64 \"$cwd\")\"");
        let _ = writeln!(
            out,
            "mac=$(printf '%s:%s' \"$body\" \"$OSC7577_TOKEN\" | digest)"
        );
        let _ = writeln!(out);

        if tty_json {
            let _ = writeln!(
                out,
                "if [ -w /dev/tty ]; then printf '\\033]7577;%s:mac=%s\\033\\\\' \"$body\" \"$mac\" >/dev/tty 2>/dev/null || true; fi"
            );
            let _ = writeln!(out, "printf '{{}}\\n'");
        } else {
            let _ = writeln!(
                out,
                "printf '\\033]7577;%s:mac=%s\\033\\\\' \"$body\" \"$mac\""
            );
        }

        out
    }
}

/// 生成把 hook 标准输出重定向到 `/dev/tty` 的命令。
pub fn tty_command(path: &Path, action: &str) -> String {
    format!(
        "bash {} {action} >/dev/tty",
        shell_single_quote(&path.to_string_lossy())
    )
}

/// 生成直接执行的 hook 命令（由脚本内部写 `/dev/tty`）。
pub fn direct_command(path: &Path, action: &str) -> String {
    format!(
        "bash {} {action}",
        shell_single_quote(&path.to_string_lossy())
    )
}

/// 单引号转义路径，供 shell 命令拼接。
pub fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}
