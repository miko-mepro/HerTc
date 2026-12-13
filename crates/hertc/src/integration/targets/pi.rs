//! `pi` integration：进程内扩展，负责 OSC 7577、OSC 7501 与 `context` 标签。

use hertc_agent::Agent;
use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;

use crate::integration::config::{self, InstallError};
use crate::integration::registry::{BoxFuture, HookEvent, TargetOps};
use crate::integration::targets::{self, Environment, ParseError, StatusInput, TargetPaths};
use crate::integration::{Status, Target};

pub const VERSION: u32 = 2;
pub const RELATIVE_PATH: &str = "extensions/herdr-agent-state.ts";
const ASSET: &str = include_str!("../assets/pi/herdr-agent-state.ts");

pub fn content() -> &'static str {
    ASSET
}

pub fn resolve_paths(env: &Environment) -> Result<TargetPaths, ParseError> {
    let home = env.require_home()?;
    let config_dir = env
        .pi_coding_agent_dir
        .clone()
        .unwrap_or_else(|| home.join(".pi").join("agent"));
    Ok(TargetPaths::new(
        Target::Pi,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    ))
}

pub fn events() -> &'static [HookEvent] {
    &[]
}

pub fn install<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        config::write_text(file, &paths.asset_path, content(), on).await?;
        config::chmod_executable(terminals, &paths.asset_path, on).await?;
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
        config::remove_file(terminals, &paths.asset_path, on).await?;
        config::clear_context_labels(terminals, Agent::Pi, on).await?;
        Ok(())
    })
}

pub fn status(input: StatusInput<'_>) -> Status {
    targets::version_status(input.asset, VERSION)
}

pub const OPS: TargetOps = TargetOps {
    target: Target::Pi,
    command_names: &["pi"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
