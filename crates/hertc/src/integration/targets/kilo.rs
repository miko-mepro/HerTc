//! `kilo` integration：进程内插件 + 配置登记，负责 OSC 7577 与 OSC 7501 状态上报。

use std::path::PathBuf;

use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;

use crate::integration::config::{self, ConfigError, InstallError};
use crate::integration::registry::{BoxFuture, HookEvent, TargetOps};
use crate::integration::targets::{self, Environment, ParseError, StatusInput, TargetPaths};
use crate::integration::{Status, Target};

pub const VERSION: u32 = 1;
pub const RELATIVE_PATH: &str = "plugin/herdr-agent-state.js";
/// `kilo` 在配置里登记的插件条目。
pub const PLUGIN_SPEC: &str = "./plugin/herdr-agent-state.js";
/// `kilo` 配置里的插件键。
pub const PLUGIN_KEY: &str = "plugin";

const ASSET: &str = include_str!("../assets/kilo/herdr-agent-state.js");

pub fn content() -> &'static str {
    ASSET
}

pub fn resolve_paths(env: &Environment) -> Result<TargetPaths, ParseError> {
    let home = env.require_home()?;
    let config_dir = env
        .xdg_config_home
        .clone()
        .unwrap_or_else(|| home.join(".config"))
        .join("kilo");
    let mut paths = TargetPaths::new(
        Target::Kilo,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    );
    paths.config_paths = vec![config_dir.join("kilo.jsonc"), config_dir.join("kilo.json")];
    Ok(paths)
}

pub fn events() -> &'static [HookEvent] {
    &[]
}

/// 在 `kilo` 配置里登记本 integration 的插件条目，保留其余键与未触碰字节。
pub fn install_config(content: &str) -> Result<String, ConfigError> {
    config::install_plugin_entry(content, PLUGIN_KEY, PLUGIN_SPEC)
}

/// 从 `kilo` 配置里撤销本 integration 的插件条目；数组变空时连键一起移除。
pub fn uninstall_config(content: &str) -> Result<String, ConfigError> {
    config::uninstall_plugin_entry(content, PLUGIN_KEY, PLUGIN_SPEC)
}

/// `kilo` 的配置候选里至少有一个指向本插件。
pub fn config_is_valid(configs: &[Option<&str>]) -> bool {
    configs.iter().flatten().any(|text| {
        config::plugin_entry_configured(text, PLUGIN_KEY, PLUGIN_SPEC).unwrap_or(false)
    })
}

pub fn install<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let mut chosen: Option<(PathBuf, String)> = None;
        let mut first_existing: Option<(PathBuf, String)> = None;
        for candidate in &paths.config_paths {
            if let Some(text) = config::read_optional(file, candidate, on).await? {
                if config::plugin_entry_configured(&text, PLUGIN_KEY, PLUGIN_SPEC)
                    .map_err(|reason| config::config_error(candidate, reason))?
                {
                    chosen = Some((candidate.clone(), text));
                    break;
                }
                if first_existing.is_none() {
                    first_existing = Some((candidate.clone(), text));
                }
            }
        }
        let (config_path, config_existing) = match chosen.or(first_existing) {
            Some(pair) => pair,
            None => {
                let path = config::config_path(paths, 0)?;
                (path, "{}\n".to_string())
            }
        };
        let config_updated = install_config(&config_existing)
            .map_err(|reason| config::config_error(&config_path, reason))?;

        config::write_text(file, &paths.asset_path, content(), on).await?;
        config::chmod_executable(terminals, &paths.asset_path, on).await?;
        if config_updated != config_existing {
            config::write_text(file, &config_path, &config_updated, on).await?;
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
        for candidate in &paths.config_paths {
            if let Some(existing) = config::read_optional(file, candidate, on).await? {
                let updated = uninstall_config(&existing)
                    .map_err(|reason| config::config_error(candidate, reason))?;
                if updated != existing {
                    config::write_text(file, candidate, &updated, on).await?;
                }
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
    if !config_is_valid(input.configs) {
        return Status::Outdated;
    }
    Status::Current
}

pub const OPS: TargetOps = TargetOps {
    target: Target::Kilo,
    command_names: &["kilo", "kilo-code"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
