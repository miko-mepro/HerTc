//! `cursor` integration：`hooks.json` 的 `sessionStart` 扁平命令 hook，只报 OSC 7577 会话恢复。

use std::sync::OnceLock;

use serde_json::{json, Map, Value};

use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;

use crate::integration::config::{self, ConfigError, InstallError};
use crate::integration::hook::{self, HookSpec, ResumeArg};
use crate::integration::registry::{BoxFuture, HookEvent, TargetOps};
use crate::integration::targets::{self, Environment, ParseError, StatusInput, TargetPaths};
use crate::integration::{Status, Target};

pub const VERSION: u32 = 1;
pub const RELATIVE_PATH: &str = "herdr-agent-state.sh";

pub const HOOK_SPEC: HookSpec = HookSpec {
    id: "cursor",
    version: VERSION,
    session_field: &[
        "session_id",
        "sessionId",
        "conversation_id",
        "conversationId",
    ],
    resume_argv: &[
        ResumeArg::Literal("cursor-agent"),
        ResumeArg::Literal("--resume"),
        ResumeArg::Session,
    ],
    state_events: &[],
    guards: &[],
};

const EVENTS: &[HookEvent] = &[HookEvent {
    event: "sessionStart",
    action: "session",
    matcher: None,
}];

static CONTENT: OnceLock<String> = OnceLock::new();

pub fn content() -> &'static str {
    CONTENT.get_or_init(|| HOOK_SPEC.render()).as_str()
}

pub fn resolve_paths(env: &Environment) -> Result<TargetPaths, ParseError> {
    let home = env.require_home()?;
    let config_dir = env
        .cursor_config_dir
        .clone()
        .unwrap_or_else(|| home.join(".cursor"));
    let mut paths = TargetPaths::new(
        Target::Cursor,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    );
    paths.config_paths = vec![config_dir.join("hooks.json")];
    Ok(paths)
}

pub fn events() -> &'static [HookEvent] {
    EVENTS
}

/// `cursor` 的 `hooks.json`：确保顶层 `version` 为 `1`，并在 `hooks.sessionStart` 登记扁平命令条目；
/// 其余事件与条目原样保留，重复安装幂等。
pub fn install_hooks(content: &str, command: &str) -> Result<String, ConfigError> {
    let mut value: Value =
        serde_json::from_str(content).map_err(|err| ConfigError::Parse(err.to_string()))?;
    let root = value
        .as_object_mut()
        .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;

    let mut changed = false;
    if root.get("version").is_none() {
        root.insert("version".to_string(), json!(1));
        changed = true;
    }

    let hooks = match root.get_mut("hooks") {
        Some(hooks_value) => hooks_value
            .as_object_mut()
            .ok_or_else(|| ConfigError::Shape("\"hooks\" 必须是 JSON 对象".into()))?,
        None => {
            root.insert("hooks".to_string(), Value::Object(Map::new()));
            changed = true;
            root.get_mut("hooks")
                .and_then(Value::as_object_mut)
                .expect("just inserted hooks object")
        }
    };

    let entries = match hooks.get_mut("sessionStart") {
        Some(entries_value) => entries_value
            .as_array_mut()
            .ok_or_else(|| ConfigError::Shape("\"sessionStart\" 必须是数组".into()))?,
        None => {
            hooks.insert("sessionStart".to_string(), Value::Array(Vec::new()));
            changed = true;
            hooks
                .get_mut("sessionStart")
                .and_then(Value::as_array_mut)
                .expect("just inserted sessionStart array")
        }
    };

    let already_installed = entries
        .iter()
        .any(|entry| entry.get("command").and_then(Value::as_str) == Some(command));
    if !already_installed {
        entries.push(json!({ "command": command }));
        changed = true;
    }

    if !changed {
        return Ok(content.to_string());
    }

    let rendered =
        serde_json::to_string_pretty(&value).expect("valid JSON value serializes cleanly");
    Ok(format!("{rendered}\n"))
}

/// `cursor` 撤销：只删本 integration 的 `hooks.sessionStart` 条目，保留顶层 `version: 1` 与其余事件。
pub fn uninstall_hooks(content: &str, command: &str) -> Result<String, ConfigError> {
    let mut value: Value =
        serde_json::from_str(content).map_err(|err| ConfigError::Parse(err.to_string()))?;
    let root = value
        .as_object_mut()
        .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;

    let mut removed = false;
    let mut hooks_empty = false;

    if let Some(hooks_value) = root.get_mut("hooks") {
        let hooks = hooks_value
            .as_object_mut()
            .ok_or_else(|| ConfigError::Shape("\"hooks\" 必须是 JSON 对象".into()))?;
        if let Some(entries_value) = hooks.get_mut("sessionStart") {
            let entries = entries_value
                .as_array_mut()
                .ok_or_else(|| ConfigError::Shape("\"sessionStart\" 必须是数组".into()))?;
            let before = entries.len();
            entries.retain(|entry| entry.get("command").and_then(Value::as_str) != Some(command));
            if entries.len() != before {
                removed = true;
                if entries.is_empty() {
                    hooks.remove("sessionStart");
                }
            }
        }
        hooks_empty = hooks.is_empty();
    }

    if !removed {
        return Ok(content.to_string());
    }

    if hooks_empty {
        root.remove("hooks");
    }
    if root.get("version").is_none() {
        root.insert("version".to_string(), json!(1));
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
        let command = hook::tty_command(&paths.asset_path, "session");
        let hooks_path = config::config_path(paths, 0)?;
        let existing = config::read_optional(file, &hooks_path, on)
            .await?
            .unwrap_or_else(|| "{}\n".to_string());
        let updated = install_hooks(&existing, &command)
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
        let command = hook::tty_command(&paths.asset_path, "session");
        let hooks_path = config::config_path(paths, 0)?;
        if let Some(existing) = config::read_optional(file, &hooks_path, on).await? {
            let updated = uninstall_hooks(&existing, &command)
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
    target: Target::Cursor,
    command_names: &["cursor-agent"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
