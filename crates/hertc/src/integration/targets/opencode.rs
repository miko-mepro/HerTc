//! `opencode` integration：进程内插件 + tui/cli 配置登记，负责 OSC 7577、OSC 7501 与 `context` 标签。

use std::path::PathBuf;

use hertc_agent::Agent;
use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;

use crate::integration::config::{self, InstallError};
use crate::integration::registry::{BoxFuture, HookEvent, TargetOps};
use crate::integration::targets::{self, Environment, ParseError, StatusInput, TargetPaths};
use crate::integration::{Status, Target};

pub const VERSION: u32 = 2;
pub const RELATIVE_PATH: &str = "plugins/herdr-agent-state.js";
/// `opencode` 在 tui 与 cli 配置里登记的插件条目。
pub const PLUGIN_SPEC: &str = "./plugins/herdr-agent-state.js";
/// `opencode` tui 配置里的插件键。
pub const TUI_KEY: &str = "plugin";
/// `opencode` cli 配置里的插件键。
pub const CLI_KEY: &str = "plugins";

const ASSET: &str = include_str!("../assets/opencode/herdr-agent-state.js");

pub fn content() -> &'static str {
    ASSET
}

pub fn resolve_paths(env: &Environment) -> Result<TargetPaths, ParseError> {
    let home = env.require_home()?;
    let config_dir = env.opencode_config_dir.clone().unwrap_or_else(|| {
        env.xdg_config_home
            .clone()
            .unwrap_or_else(|| home.join(".config"))
            .join("opencode")
    });
    let tui_jsonc = config_dir.join("tui.jsonc");
    let tui_json = config_dir.join("tui.json");
    let cli = config_dir.join("cli.json");
    let mut paths = TargetPaths::new(
        Target::Opencode,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    );
    paths.tui_configs = vec![tui_jsonc.clone(), tui_json.clone()];
    paths.cli_config = Some(cli.clone());
    paths.config_paths = vec![tui_jsonc, tui_json, cli];
    paths.state_dir = Some(
        env.xdg_state_home
            .clone()
            .unwrap_or_else(|| home.join(".local").join("state"))
            .join("opencode"),
    );
    Ok(paths)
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
        let mut chosen: Option<(PathBuf, String)> = None;
        for candidate in &paths.tui_configs {
            if let Some(text) = config::read_optional(file, candidate, on).await? {
                if config::plugin_entry_configured(&text, TUI_KEY, PLUGIN_SPEC)
                    .map_err(|reason| config::config_error(candidate, reason))?
                {
                    chosen = Some((candidate.clone(), text));
                    break;
                }
            }
        }
        let (tui_path, tui_existing) = match chosen {
            Some(pair) => pair,
            None => {
                let path = paths
                    .tui_configs
                    .first()
                    .cloned()
                    .ok_or_else(|| config::missing_path(&paths.config_dir))?;
                let text = config::read_optional(file, &path, on)
                    .await?
                    .unwrap_or_else(|| "{}\n".to_string());
                (path, text)
            }
        };
        let tui_updated = config::install_plugin_entry(&tui_existing, TUI_KEY, PLUGIN_SPEC)
            .map_err(|reason| config::config_error(&tui_path, reason))?;
        let cli_path = paths
            .cli_config
            .clone()
            .ok_or_else(|| config::missing_path(&paths.config_dir))?;
        let cli_existing = config::read_optional(file, &cli_path, on)
            .await?
            .unwrap_or_else(|| "{}\n".to_string());
        let cli_updated = config::install_plugin_entry(&cli_existing, CLI_KEY, PLUGIN_SPEC)
            .map_err(|reason| config::config_error(&cli_path, reason))?;

        config::write_text(file, &paths.asset_path, content(), on).await?;
        config::chmod_executable(terminals, &paths.asset_path, on).await?;
        if tui_updated != tui_existing {
            config::write_text(file, &tui_path, &tui_updated, on).await?;
        }
        if cli_updated != cli_existing {
            config::write_text(file, &cli_path, &cli_updated, on).await?;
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
        for candidate in &paths.tui_configs {
            if let Some(existing) = config::read_optional(file, candidate, on).await? {
                let updated = config::uninstall_plugin_entry(&existing, TUI_KEY, PLUGIN_SPEC)
                    .map_err(|reason| config::config_error(candidate, reason))?;
                if updated != existing {
                    config::write_text(file, candidate, &updated, on).await?;
                }
            }
        }
        if let Some(cli_path) = &paths.cli_config {
            if let Some(existing) = config::read_optional(file, cli_path, on).await? {
                let updated = config::uninstall_plugin_entry(&existing, CLI_KEY, PLUGIN_SPEC)
                    .map_err(|reason| config::config_error(cli_path, reason))?;
                if updated != existing {
                    config::write_text(file, cli_path, &updated, on).await?;
                }
            }
        }
        config::remove_file(terminals, &paths.asset_path, on).await?;
        config::clear_context_labels(terminals, Agent::OpenCode, on).await?;
        Ok(())
    })
}

/// `opencode` 的 tui 配置候选里必须有一个指向插件；cli 配置存在时也必须指向插件。
pub fn config_is_valid(tui_configs: &[&str], cli: Option<&str>) -> bool {
    if !tui_configs
        .iter()
        .any(|tui| targets::json_array_has(tui, TUI_KEY, PLUGIN_SPEC))
    {
        return false;
    }
    match cli {
        Some(cli) => targets::json_array_has(cli, CLI_KEY, PLUGIN_SPEC),
        None => true,
    }
}

pub fn status(input: StatusInput<'_>) -> Status {
    let base = targets::version_status(input.asset, VERSION);
    if base != Status::Current {
        return base;
    }
    if !config_is_valid(input.tui_configs, input.cli_config) {
        return Status::Outdated;
    }
    Status::Current
}

pub const OPS: TargetOps = TargetOps {
    target: Target::Opencode,
    command_names: &["opencode"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
