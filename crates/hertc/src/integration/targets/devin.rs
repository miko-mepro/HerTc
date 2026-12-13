//! `devin` integration：`config.json` 的 6 条命令 hook，只报 OSC 7577 会话恢复。

use std::sync::OnceLock;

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
    id: "devin",
    version: VERSION,
    session_field: &["session_id", "sessionId"],
    resume_argv: &[
        ResumeArg::Literal("devin"),
        ResumeArg::Literal("--resume"),
        ResumeArg::Session,
    ],
    state_events: &[],
    guards: &[],
};

const EVENTS: &[HookEvent] = &[
    HookEvent {
        event: "SessionStart",
        action: "session",
        matcher: None,
    },
    HookEvent {
        event: "UserPromptSubmit",
        action: "session",
        matcher: None,
    },
    HookEvent {
        event: "PreToolUse",
        action: "session",
        matcher: None,
    },
    HookEvent {
        event: "PostToolUse",
        action: "session",
        matcher: None,
    },
    HookEvent {
        event: "PermissionRequest",
        action: "session",
        matcher: None,
    },
    HookEvent {
        event: "Stop",
        action: "session",
        matcher: None,
    },
];

static CONTENT: OnceLock<String> = OnceLock::new();

pub fn content() -> &'static str {
    CONTENT.get_or_init(|| HOOK_SPEC.render()).as_str()
}

pub fn resolve_paths(env: &Environment) -> Result<TargetPaths, ParseError> {
    let home = env.require_home()?;
    let config_dir = match env.xdg_config_home.as_deref() {
        Some(xdg) => targets::expand_tilde(xdg, Some(home))?.join("devin"),
        None => home.join(".config").join("devin"),
    };
    let mut paths = TargetPaths::new(
        Target::Devin,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    );
    paths.config_paths = vec![config_dir.join("config.json")];
    Ok(paths)
}

pub fn events() -> &'static [HookEvent] {
    EVENTS
}

/// `devin` 的 `config.json`：登记上游 6 条 `session` 命令，其余键原样保留。
pub fn install_config(content: &str, command: &str) -> Result<String, ConfigError> {
    let mut current = content.to_string();
    for event in EVENTS {
        current = config::install_command_hook_event(&current, event.event, command, event.matcher)?;
    }
    Ok(current)
}

/// `devin` 撤销：只删本 integration 的 6 条命令条目。
pub fn uninstall_config(content: &str, command: &str) -> Result<String, ConfigError> {
    let mut current = content.to_string();
    for event in EVENTS.iter().rev() {
        current = config::uninstall_command_hook_event(&current, event.event, command)?;
    }
    Ok(current)
}

pub fn install<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let command = hook::tty_command(&paths.asset_path, "session");
        let config_path = config::config_path(paths, 0)?;
        let existing = config::read_optional(file, &config_path, on)
            .await?
            .unwrap_or_else(|| "{}\n".to_string());
        let updated = install_config(&existing, &command)
            .map_err(|reason| config::config_error(&config_path, reason))?;

        config::write_text(file, &paths.asset_path, content(), on).await?;
        config::chmod_executable(terminals, &paths.asset_path, on).await?;
        if updated != existing {
            config::write_text(file, &config_path, &updated, on).await?;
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
        let config_path = config::config_path(paths, 0)?;
        if let Some(existing) = config::read_optional(file, &config_path, on).await? {
            let updated = uninstall_config(&existing, &command)
                .map_err(|reason| config::config_error(&config_path, reason))?;
            if updated != existing {
                config::write_text(file, &config_path, &updated, on).await?;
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
    target: Target::Devin,
    command_names: &["devin"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
