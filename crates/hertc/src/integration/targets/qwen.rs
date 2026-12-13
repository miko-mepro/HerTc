//! `qwen` integration：`settings.json` 的 `SessionStart` 命令 hook，只报 OSC 7577 会话恢复。

use std::sync::OnceLock;

use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;

use crate::integration::config::{self, ConfigError, InstallError};
use crate::integration::hook::{self, HookSpec, ResumeArg};
use crate::integration::registry::{BoxFuture, HookEvent, TargetOps};
use crate::integration::targets::{self, Environment, ParseError, StatusInput, TargetPaths};
use crate::integration::{Status, Target};

pub const VERSION: u32 = 1;
pub const RELATIVE_PATH: &str = "hooks/herdr-agent-session.sh";

/// `qwen` 在 `SessionStart` 上使用的 matcher，取上游 `install_qwen` 传入的 `"*"`。
pub const SESSION_START_MATCHER: &str = "*";
/// `qwen` 的 hook 超时以毫秒计（10_000 ms）。
pub const HOOK_TIMEOUT_MS: u64 = 10_000;

pub const HOOK_SPEC: HookSpec = HookSpec {
    id: "qwen",
    version: VERSION,
    session_field: &["session_id"],
    resume_argv: &[
        ResumeArg::Literal("qwen"),
        ResumeArg::Literal("--resume"),
        ResumeArg::Session,
    ],
    state_events: &[],
    guards: &[],
};

const EVENTS: &[HookEvent] = &[HookEvent {
    event: "SessionStart",
    action: "session",
    matcher: Some(SESSION_START_MATCHER),
}];

static CONTENT: OnceLock<String> = OnceLock::new();

pub fn content() -> &'static str {
    CONTENT.get_or_init(|| HOOK_SPEC.render()).as_str()
}

pub fn resolve_paths(env: &Environment) -> Result<TargetPaths, ParseError> {
    let home = env.require_home()?;
    let config_dir = env
        .qwen_home
        .clone()
        .unwrap_or_else(|| home.join(".qwen"));
    let mut paths = TargetPaths::new(
        Target::Qwen,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    );
    paths.config_paths = vec![config_dir.join("settings.json")];
    Ok(paths)
}

pub fn events() -> &'static [HookEvent] {
    EVENTS
}

/// `qwen` 的 `settings.json`：登记 `SessionStart` 命令（毫秒级超时 10000），其余键原样保留。
pub fn install_settings(content: &str, command: &str) -> Result<String, ConfigError> {
    config::install_command_hook_event_with_timeout(
        content,
        "SessionStart",
        command,
        Some(SESSION_START_MATCHER),
        HOOK_TIMEOUT_MS,
    )
}

/// `qwen` 撤销：只删本 integration 的 `SessionStart` 条目。
pub fn uninstall_settings(content: &str, command: &str) -> Result<String, ConfigError> {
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
        let existing = config::read_optional(file, &settings_path, on)
            .await?
            .unwrap_or_else(|| "{}\n".to_string());
        let updated = install_settings(&existing, &command)
            .map_err(|reason| config::config_error(&settings_path, reason))?;

        config::write_text(file, &paths.asset_path, content(), on).await?;
        config::chmod_executable(terminals, &paths.asset_path, on).await?;
        if updated != existing {
            config::write_text(file, &settings_path, &updated, on).await?;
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
        if let Some(existing) = config::read_optional(file, &settings_path, on).await? {
            let updated = uninstall_settings(&existing, &command)
                .map_err(|reason| config::config_error(&settings_path, reason))?;
            if updated != existing {
                config::write_text(file, &settings_path, &updated, on).await?;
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
    target: Target::Qwen,
    command_names: &["qwen"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
