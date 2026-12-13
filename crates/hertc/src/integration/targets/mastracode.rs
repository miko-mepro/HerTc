//! `mastracode` integration：`hooks.json` 顶层 11 条扁平命令 hook，上报 OSC 7501 状态与 OSC 7577 会话恢复。

use std::path::Path;
use std::sync::OnceLock;

use serde_json::{json, Value};

use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;

use crate::integration::config::{self, ConfigError, InstallError};
use crate::integration::hook::{self, HookSpec, ResumeArg};
use crate::integration::registry::{BoxFuture, HookEvent, TargetOps};
use crate::integration::targets::{self, Environment, ParseError, StatusInput, TargetPaths};
use crate::integration::{Status, Target};

pub const VERSION: u32 = 1;
pub const RELATIVE_PATH: &str = "hooks/herdr-agent-state.sh";

/// 上游 `MASTRACODE_HOOK_TIMEOUT_MS`：MastraCode `hooks.json` 的 timeout 单位为毫秒。
pub const HOOK_TIMEOUT_MS: u64 = 10_000;

const HOOK_DESCRIPTION: &str = "Report MastraCode agent state to Herdr";

pub const HOOK_SPEC: HookSpec = HookSpec {
    id: "mastracode",
    version: VERSION,
    session_field: &["session_id"],
    resume_argv: &[
        ResumeArg::Literal("mastracode"),
        ResumeArg::Literal("--thread"),
        ResumeArg::Session,
    ],
    state_events: &[
        ("working", "working"),
        ("blocked", "blocked"),
        ("idle", "idle"),
    ],
    guards: &[],
};

/// 全部 11 条事件，顺序与上游 `MASTRACODE_HOOK_EVENTS` 一致。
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
        event: "AgentStart",
        action: "working",
        matcher: None,
    },
    HookEvent {
        event: "PreToolUse",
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
        event: "SubagentStart",
        action: "working",
        matcher: None,
    },
    HookEvent {
        event: "SubagentEnd",
        action: "working",
        matcher: None,
    },
    HookEvent {
        event: "Interrupt",
        action: "idle",
        matcher: None,
    },
    HookEvent {
        event: "AgentEnd",
        action: "idle",
        matcher: None,
    },
    HookEvent {
        event: "Stop",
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
    let config_dir = home.join(".mastracode");
    let mut paths = TargetPaths::new(
        Target::Mastracode,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    );
    paths.config_paths = vec![config_dir.join("hooks.json")];
    Ok(paths)
}

pub fn events() -> &'static [HookEvent] {
    EVENTS
}

fn is_matching_flat_hook(entry: &Value, command: &str) -> bool {
    entry.get("type").and_then(Value::as_str) == Some("command")
        && entry.get("command").and_then(Value::as_str) == Some(command)
}

/// `mastracode` 的 `hooks.json`：在顶层事件键下登记 11 条扁平命令 hook（无外层 `hooks` 包装），
/// 其余事件与条目原样保留，重复安装幂等。
pub fn install_hooks(content: &str, hook_path: &Path) -> Result<String, ConfigError> {
    let mut value: Value =
        serde_json::from_str(content).map_err(|err| ConfigError::Parse(err.to_string()))?;
    let root = value
        .as_object_mut()
        .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;

    let mut changed = false;
    for hook_event in EVENTS {
        let command = hook::tty_command(hook_path, hook_event.action);
        let entries = match root.get_mut(hook_event.event) {
            Some(entries_value) => entries_value.as_array_mut().ok_or_else(|| {
                ConfigError::Shape(format!("\"{}\" 必须是数组", hook_event.event))
            })?,
            None => {
                root.insert(hook_event.event.to_string(), Value::Array(Vec::new()));
                changed = true;
                root.get_mut(hook_event.event)
                    .and_then(Value::as_array_mut)
                    .expect("just inserted event array")
            }
        };

        if !entries
            .iter()
            .any(|entry| is_matching_flat_hook(entry, &command))
        {
            entries.push(json!({
                "type": "command",
                "command": command,
                "timeout": HOOK_TIMEOUT_MS,
                "description": HOOK_DESCRIPTION,
            }));
            changed = true;
        }
    }

    if !changed {
        return Ok(content.to_string());
    }

    let rendered =
        serde_json::to_string_pretty(&value).expect("valid JSON value serializes cleanly");
    Ok(format!("{rendered}\n"))
}

/// `mastracode` 撤销：只删本 integration 登记的 11 条命令 hook，空数组一并清理，其余内容不变。
pub fn uninstall_hooks(content: &str, hook_path: &Path) -> Result<String, ConfigError> {
    let mut value: Value =
        serde_json::from_str(content).map_err(|err| ConfigError::Parse(err.to_string()))?;
    let root = value
        .as_object_mut()
        .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;

    let mut changed = false;
    for hook_event in EVENTS {
        let command = hook::tty_command(hook_path, hook_event.action);
        let Some(entries_value) = root.get_mut(hook_event.event) else {
            continue;
        };
        let entries = entries_value
            .as_array_mut()
            .ok_or_else(|| ConfigError::Shape(format!("\"{}\" 必须是数组", hook_event.event)))?;
        let before = entries.len();
        entries.retain(|entry| !is_matching_flat_hook(entry, &command));
        if entries.len() != before {
            changed = true;
            if entries.is_empty() {
                root.remove(hook_event.event);
            }
        }
    }

    if !changed {
        return Ok(content.to_string());
    }

    let rendered =
        serde_json::to_string_pretty(&value).expect("valid JSON value serializes cleanly");
    Ok(format!("{rendered}\n"))
}

pub fn install<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let hooks_path = config::config_path(paths, 0)?;
        let existing = config::read_optional(file, &hooks_path, on)
            .await?
            .unwrap_or_else(|| "{}\n".to_string());
        let updated = install_hooks(&existing, &paths.asset_path)
            .map_err(|reason| config::config_error(&hooks_path, reason))?;

        config::write_text(file, &paths.asset_path, content(), on).await?;
        config::chmod_executable(terminals, &paths.asset_path, on).await?;
        if updated != existing {
            config::write_text(file, &hooks_path, &updated, on).await?;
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
        let hooks_path = config::config_path(paths, 0)?;
        if let Some(existing) = config::read_optional(file, &hooks_path, on).await? {
            let updated = uninstall_hooks(&existing, &paths.asset_path)
                .map_err(|reason| config::config_error(&hooks_path, reason))?;
            if updated != existing {
                config::write_text(file, &hooks_path, &updated, on).await?;
            }
        }
        config::remove_file(terminals, &paths.asset_path, on).await?;
        Ok(())
    })
}

pub fn status(input: StatusInput<'_>) -> Status {
    targets::version_status(input.asset, VERSION)
}

pub const OPS: TargetOps = TargetOps {
    target: Target::Mastracode,
    command_names: &["mastracode"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
