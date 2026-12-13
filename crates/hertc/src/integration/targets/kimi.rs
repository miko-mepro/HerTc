//! `kimi` integration：`config.toml` 的受管 `[[hooks]]` 块，负责 OSC 7577 会话恢复与 OSC 7501 状态上报。

use std::path::Path;
use std::sync::OnceLock;

use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;

use crate::integration::config::{self, ConfigError, InstallError};
use crate::integration::hook::{self, HookSpec, ResumeArg};
use crate::integration::registry::{BoxFuture, HookEvent, TargetOps};
use crate::integration::targets::{self, Environment, ParseError, StatusInput, TargetPaths};
use crate::integration::{Status, Target};

pub const VERSION: u32 = 1;
pub const RELATIVE_PATH: &str = "hooks/herdr-agent-state.sh";

/// `kimi` `config.toml` 受管块的起始标记，取上游 `KIMI_CONFIG_BLOCK_BEGIN`。
pub const CONFIG_BLOCK_BEGIN: &str = "# >>> herdr kimi integration";
/// `kimi` `config.toml` 受管块的结束标记，取上游 `KIMI_CONFIG_BLOCK_END`。
pub const CONFIG_BLOCK_END: &str = "# <<< herdr kimi integration";

/// `AskUserQuestion` 工具的 matcher，取上游 `KIMI_ASK_USER_QUESTION_MATCHER`。
pub const ASK_USER_QUESTION_MATCHER: &str = "^AskUserQuestion$";
/// 其余工具的 matcher，取上游 `KIMI_OTHER_TOOL_MATCHER`。
pub const OTHER_TOOL_MATCHER: &str = "^(?!AskUserQuestion$).*$";

pub const HOOK_SPEC: HookSpec = HookSpec {
    id: "kimi",
    version: VERSION,
    session_field: &["session_id"],
    resume_argv: &[
        ResumeArg::Literal("kimi"),
        ResumeArg::Literal("--session"),
        ResumeArg::Session,
    ],
    state_events: &[
        ("working", "working"),
        ("blocked", "blocked"),
        ("idle", "idle"),
    ],
    guards: &[],
};

/// 全部 12 条事件，严格对齐上游 `KIMI_HOOK_EVENTS`。
const EVENTS: &[HookEvent] = &[
    HookEvent {
        event: "SessionStart",
        action: "session",
        matcher: None,
    },
    HookEvent {
        event: "UserPromptSubmit",
        action: "working",
        matcher: None,
    },
    HookEvent {
        event: "PreToolUse",
        action: "working",
        matcher: Some(OTHER_TOOL_MATCHER),
    },
    HookEvent {
        event: "PreToolUse",
        action: "blocked",
        matcher: Some(ASK_USER_QUESTION_MATCHER),
    },
    HookEvent {
        event: "PostToolUse",
        action: "working",
        matcher: Some(ASK_USER_QUESTION_MATCHER),
    },
    HookEvent {
        event: "PostToolUseFailure",
        action: "working",
        matcher: Some(ASK_USER_QUESTION_MATCHER),
    },
    HookEvent {
        event: "SubagentStart",
        action: "working",
        matcher: None,
    },
    HookEvent {
        event: "PreCompact",
        action: "working",
        matcher: None,
    },
    HookEvent {
        event: "PermissionRequest",
        action: "blocked",
        matcher: None,
    },
    HookEvent {
        event: "PermissionResult",
        action: "working",
        matcher: None,
    },
    HookEvent {
        event: "Stop",
        action: "idle",
        matcher: None,
    },
    HookEvent {
        event: "Interrupt",
        action: "idle",
        matcher: None,
    },
];

static CONTENT: OnceLock<String> = OnceLock::new();

pub fn content() -> &'static str {
    CONTENT.get_or_init(|| HOOK_SPEC.render()).as_str()
}

pub fn resolve_paths(env: &Environment) -> Result<TargetPaths, ParseError> {
    let home = env.require_home()?;
    let config_dir = env
        .kimi_code_home
        .clone()
        .unwrap_or_else(|| home.join(".kimi-code"));
    let mut paths = TargetPaths::new(
        Target::Kimi,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    );
    paths.config_paths = vec![config_dir.join("config.toml")];
    Ok(paths)
}

pub fn events() -> &'static [HookEvent] {
    EVENTS
}

fn toml_basic_string(value: &str) -> String {
    let mut result = String::with_capacity(value.len() + 2);
    result.push('"');
    for ch in value.chars() {
        match ch {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            '\u{08}' => result.push_str("\\b"),
            '\t' => result.push_str("\\t"),
            '\n' => result.push_str("\\n"),
            '\u{0c}' => result.push_str("\\f"),
            '\r' => result.push_str("\\r"),
            ch if ch <= '\u{1f}' || ch == '\u{7f}' => {
                result.push_str(&format!("\\u{:04X}", ch as u32));
            }
            ch => result.push(ch),
        }
    }
    result.push('"');
    result
}

fn hook_table(event: &HookEvent, hook_path: &Path) -> String {
    let command = hook::tty_command(hook_path, event.action);
    let matcher = event
        .matcher
        .map(|matcher| format!("matcher = {}\n", toml_basic_string(matcher)))
        .unwrap_or_default();
    format!(
        "[[hooks]]\nevent = {}\n{matcher}command = {}\ntimeout = 10\n\n",
        toml_basic_string(event.event),
        toml_basic_string(&command)
    )
}

fn render_config_block_body(hook_path: &Path) -> String {
    let mut body = String::new();
    for event in EVENTS {
        body.push_str(&hook_table(event, hook_path));
    }
    body
}

fn extract_config_block(content: &str) -> Option<String> {
    let mut lines = Vec::new();
    let mut in_block = false;
    let mut found = false;

    for line in content.lines() {
        if line.trim() == CONFIG_BLOCK_BEGIN {
            if in_block {
                return None;
            }
            in_block = true;
            continue;
        }
        if in_block {
            if line.trim() == CONFIG_BLOCK_END {
                in_block = false;
                found = true;
                break;
            }
            lines.push(line);
        }
    }

    if !found || in_block {
        return None;
    }

    let mut block = lines.join("\n");
    if !block.is_empty() {
        block.push('\n');
    }
    Some(block)
}

fn config_block_has_all_events(content: &str) -> bool {
    let Some(block) = extract_config_block(content) else {
        return false;
    };

    let mut tables: Vec<Vec<&str>> = Vec::new();
    for line in block.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "[[hooks]]" {
            tables.push(Vec::new());
            continue;
        }
        let Some(current) = tables.last_mut() else {
            return false;
        };
        current.push(trimmed);
    }

    if tables.len() != EVENTS.len() {
        return false;
    }

    tables.iter().zip(EVENTS.iter()).all(|(lines, expected)| {
        let expected_event = format!("event = {}", toml_basic_string(expected.event));
        let has_event = lines.iter().any(|&line| line == expected_event);

        let matcher_ok = match expected.matcher {
            Some(matcher) => {
                let expected_matcher = format!("matcher = {}", toml_basic_string(matcher));
                lines.iter().any(|&line| line == expected_matcher)
            }
            None => !lines.iter().any(|line| line.starts_with("matcher =")),
        };

        let command_suffix = format!(" {} >/dev/tty\"", expected.action);
        let has_command = lines.iter().any(|line| {
            line.starts_with("command = \"")
                && line.contains(RELATIVE_PATH)
                && line.ends_with(&command_suffix)
        });

        has_event && matcher_ok && has_command
    })
}

/// `kimi` 的 `config.toml`：写入或替换受管 `[[hooks]]` 块，其余内容逐字保留，重复安装幂等。
pub fn install_config(content: &str, hook_path: &Path) -> Result<String, ConfigError> {
    let stripped = uninstall_config(content)?;
    let mut result = stripped.trim_end_matches('\n').to_string();
    if !result.is_empty() {
        result.push_str("\n\n");
    }

    result.push_str(CONFIG_BLOCK_BEGIN);
    result.push('\n');
    result.push_str(&render_config_block_body(hook_path));
    result.push_str(CONFIG_BLOCK_END);
    result.push('\n');
    Ok(result)
}

/// `kimi` 撤销：只移除受管 `[[hooks]]` 块，块外内容逐字保留。
pub fn uninstall_config(content: &str) -> Result<String, ConfigError> {
    let trailing_newline = content.ends_with('\n');
    let mut lines = Vec::new();
    let mut in_block = false;
    let mut removed_block = false;

    for line in content.lines() {
        if line.trim() == CONFIG_BLOCK_BEGIN {
            if in_block {
                return Err(ConfigError::Parse(
                    "kimi config.toml 存在重复的受管块起始标记".into(),
                ));
            }
            in_block = true;
            removed_block = true;
            continue;
        }
        if in_block {
            if line.trim() == CONFIG_BLOCK_END {
                in_block = false;
            }
            continue;
        }
        lines.push(line);
    }

    if in_block {
        return Err(ConfigError::Parse(
            "kimi config.toml 的受管块缺少结束标记".into(),
        ));
    }

    if !removed_block {
        return Ok(content.to_string());
    }

    let mut result = lines.join("\n");
    if trailing_newline || result.is_empty() {
        result.push('\n');
    }
    while result.ends_with("\n\n") {
        result.pop();
    }
    if result == "\n" {
        Ok(String::new())
    } else {
        Ok(result)
    }
}

/// 检查 `config.toml` 的受管块是否完整且指向给定的 `hook_path`。
pub fn config_is_valid(content: &str, hook_path: &Path) -> bool {
    extract_config_block(content)
        .is_some_and(|block| block == render_config_block_body(hook_path))
}

pub fn install<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let config_file = config::config_path(paths, 0)?;
        let existing = config::read_optional(file, &config_file, on)
            .await?
            .unwrap_or_default();
        let updated = install_config(&existing, &paths.asset_path)
            .map_err(|reason| config::config_error(&config_file, reason))?;

        config::write_text(file, &paths.asset_path, content(), on).await?;
        config::chmod_executable(terminals, &paths.asset_path, on).await?;
        if updated != existing {
            config::write_text(file, &config_file, &updated, on).await?;
        }
        Ok(())
    })
}

pub fn uninstall<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let config_file = config::config_path(paths, 0)?;
        if let Some(existing) = config::read_optional(file, &config_file, on).await? {
            let updated = uninstall_config(&existing)
                .map_err(|reason| config::config_error(&config_file, reason))?;
            if updated != existing {
                config::write_text(file, &config_file, &updated, on).await?;
            }
        }
        config::remove_file(terminals, &paths.asset_path, on).await?;
        Ok(())
    })
}

pub fn status(input: StatusInput<'_>) -> Status {
    let base = targets::version_status(input.asset, VERSION);
    if base != Status::Current {
        return base;
    }
    match input.configs.first().copied().flatten() {
        Some(config) if config_block_has_all_events(config) => Status::Current,
        _ => Status::Outdated,
    }
}

pub const OPS: TargetOps = TargetOps {
    target: Target::Kimi,
    command_names: &["kimi"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
