//! `droid` integration：`settings.json` 与 `hooks.json` 的 `SessionStart` 命令 hook，只报 OSC 7577 会话恢复。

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

pub const HOOK_SPEC: HookSpec = HookSpec {
    id: "droid",
    version: VERSION,
    session_field: &["session_id"],
    resume_argv: &[
        ResumeArg::Literal("droid"),
        ResumeArg::Literal("--resume"),
        ResumeArg::Session,
    ],
    state_events: &[],
    guards: &[],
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
    let config_dir = home.join(".factory");
    let mut paths = TargetPaths::new(
        Target::Droid,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    );
    paths.config_paths = vec![config_dir.join("settings.json"), config_dir.join("hooks.json")];
    Ok(paths)
}

pub fn events() -> &'static [HookEvent] {
    EVENTS
}

/// `droid` 的 `settings.json`：登记 `SessionStart` 命令，其余键原样保留。
pub fn install_settings(content: &str, command: &str) -> Result<String, ConfigError> {
    config::install_command_hook_event(content, "SessionStart", command, None)
}

/// `droid` 撤销：只删 `settings.json` 里本 integration 的 `SessionStart` 条目。
pub fn uninstall_settings(content: &str, command: &str) -> Result<String, ConfigError> {
    config::uninstall_command_hook_event(content, "SessionStart", command)
}

/// `droid` 的 `hooks.json`：登记 `SessionStart` 命令，其余事件与条目原样保留。
pub fn install_hooks(content: &str, command: &str) -> Result<String, ConfigError> {
    config::install_command_hook_event(content, "SessionStart", command, None)
}

/// `droid` 撤销：只删 `hooks.json` 里本 integration 的 `SessionStart` 条目。
pub fn uninstall_hooks(content: &str, command: &str) -> Result<String, ConfigError> {
    config::uninstall_command_hook_event(content, "SessionStart", command)
}

pub fn install<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let command = hook::tty_command(&paths.asset_path, "session");
        let settings_path = config::config_path(paths, 0)?;
        let hooks_path = config::config_path(paths, 1)?;

        let settings_existing = config::read_optional(file, &settings_path, on)
            .await?
            .unwrap_or_else(|| "{}\n".to_string());
        let settings_updated = install_settings(&settings_existing, &command)
            .map_err(|reason| config::config_error(&settings_path, reason))?;

        let hooks_existing = config::read_optional(file, &hooks_path, on)
            .await?
            .unwrap_or_else(|| "{}\n".to_string());
        let hooks_updated = install_hooks(&hooks_existing, &command)
            .map_err(|reason| config::config_error(&hooks_path, reason))?;

        config::write_text(file, &paths.asset_path, content(), on).await?;
        config::chmod_executable(terminals, &paths.asset_path, on).await?;
        if settings_updated != settings_existing {
            config::write_text(file, &settings_path, &settings_updated, on).await?;
        }
        if hooks_updated != hooks_existing {
            config::write_text(file, &hooks_path, &hooks_updated, on).await?;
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
        let settings_path = config::config_path(paths, 0)?;
        let hooks_path = config::config_path(paths, 1)?;

        if let Some(existing) = config::read_optional(file, &settings_path, on).await? {
            let updated = uninstall_settings(&existing, &command)
                .map_err(|reason| config::config_error(&settings_path, reason))?;
            if updated != existing {
                config::write_text(file, &settings_path, &updated, on).await?;
            }
        }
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
    target: Target::Droid,
    command_names: &["droid"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
