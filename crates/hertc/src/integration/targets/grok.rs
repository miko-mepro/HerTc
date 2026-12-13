//! `grok` integration：专属 `hooks/herdr.json` 的 `SessionStart` 命令 hook，只报 OSC 7577 会话恢复。

use std::path::Path;
use std::sync::OnceLock;

use serde_json::{json, Value};

use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;

use crate::integration::config::{self, InstallError};
use crate::integration::hook::{self, HookGuard, HookSpec, ResumeArg};
use crate::integration::registry::{BoxFuture, HookEvent, TargetOps};
use crate::integration::targets::{self, Environment, ParseError, StatusInput, TargetPaths};
use crate::integration::{Status, Target};

pub const VERSION: u32 = 1;
pub const RELATIVE_PATH: &str = "hooks/herdr-agent-state.sh";

/// 归属本 integration 的专属 hook 配置文件名（上游 `GROK_HOOK_CONFIG_INSTALL_NAME`）。
pub const HOOK_CONFIG_NAME: &str = "herdr.json";

/// handler 超时秒数。
pub const HOOK_TIMEOUT_SEC: u64 = 10;

pub const HOOK_SPEC: HookSpec = HookSpec {
    id: "grok",
    version: VERSION,
    session_field: &["session_id", "sessionId"],
    resume_argv: &[
        ResumeArg::Literal("grok"),
        ResumeArg::Literal("--resume"),
        ResumeArg::Session,
    ],
    state_events: &[],
    guards: &[HookGuard::EnvSessionFallback("GROK_SESSION_ID")],
};

const EVENTS: &[HookEvent] = &[HookEvent {
    event: "SessionStart",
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
        .grok_config_dir
        .clone()
        .or_else(|| env.grok_home.clone())
        .unwrap_or_else(|| home.join(".grok"));
    let mut paths = TargetPaths::new(
        Target::Grok,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    );
    paths.config_paths = vec![config_dir.join("hooks").join(HOOK_CONFIG_NAME)];
    Ok(paths)
}

pub fn events() -> &'static [HookEvent] {
    EVENTS
}

fn hook_config_value(hook_path: &Path) -> Value {
    let session_command = hook::tty_command(hook_path, "session");
    json!({
        "hooks": {
            "SessionStart": [
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": session_command,
                            "timeout": HOOK_TIMEOUT_SEC,
                        }
                    ]
                }
            ]
        }
    })
}

/// 生成 `hooks/herdr.json` 全文（结构与上游 `grok_hook_config` 对齐）。
pub fn hook_config_json(hook_path: &Path) -> String {
    let mut text = serde_json::to_string_pretty(&hook_config_value(hook_path))
        .expect("grok hook config is serializable");
    text.push('\n');
    text
}

/// 校验 `hooks/herdr.json` 是否与指定 `hook_path` 的期望配置一致（忽略格式与键序）。
pub fn config_is_valid(content: &str, hook_path: &Path) -> bool {
    serde_json::from_str::<Value>(content)
        .ok()
        .is_some_and(|config| config == hook_config_value(hook_path))
}

/// 在不依赖绝对路径的 `status` 判定中校验 `hooks/herdr.json` 的结构与命令指向。
fn config_shape_is_valid(content: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(content) else {
        return false;
    };
    let Some(entries) = value
        .get("hooks")
        .and_then(|hooks| hooks.get("SessionStart"))
        .and_then(Value::as_array)
    else {
        return false;
    };
    entries.iter().any(|entry| {
        entry
            .get("hooks")
            .and_then(Value::as_array)
            .is_some_and(|handlers| {
                handlers.iter().any(|handler| {
                    handler.get("type").and_then(Value::as_str) == Some("command")
                        && handler.get("timeout").and_then(Value::as_u64) == Some(HOOK_TIMEOUT_SEC)
                        && handler
                            .get("command")
                            .and_then(Value::as_str)
                            .is_some_and(|cmd| {
                                cmd.contains(RELATIVE_PATH) && cmd.contains("session")
                            })
                })
            })
    })
}

pub fn install<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let config_path = config::config_path(paths, 0)?;
        let config_text = hook_config_json(&paths.asset_path);
        config::write_text(file, &paths.asset_path, content(), on).await?;
        config::chmod_executable(terminals, &paths.asset_path, on).await?;
        config::write_text(file, &config_path, &config_text, on).await?;
        Ok(())
    })
}

pub fn uninstall<'a>(
    _file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let config_path = config::config_path(paths, 0)?;
        config::remove_file(terminals, &config_path, on).await?;
        config::remove_file(terminals, &paths.asset_path, on).await?;
        Ok(())
    })
}

pub fn status(input: StatusInput<'_>) -> Status {
    let base = targets::version_status(input.asset, VERSION);
    if base != Status::Current {
        return base;
    }
    let Some(config_text) = input.configs.first().copied().flatten() else {
        return Status::Outdated;
    };
    if !config_shape_is_valid(config_text) {
        return Status::Outdated;
    }
    Status::Current
}

pub const OPS: TargetOps = TargetOps {
    target: Target::Grok,
    command_names: &["grok"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
