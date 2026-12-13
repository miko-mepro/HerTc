//! 各 target 的 asset 查询入口：文件头标记、落点、版本与全文统一经注册表获取。

use std::path::Path;

use crate::integration::hook;
use crate::integration::registry;
use crate::integration::targets::opencode;
use crate::integration::Target;

/// 文件头里的 integration 标识。
pub const INTEGRATION_ID_MARKER: &str = "HERDR_INTEGRATION_ID=";
/// 文件头里的 integration 版本。
pub const INTEGRATION_VERSION_MARKER: &str = "HERDR_INTEGRATION_VERSION=";

/// `opencode` 在 tui 与 cli 配置里登记的插件条目。
pub const OPENCODE_PLUGIN_SPEC: &str = opencode::PLUGIN_SPEC;
/// `opencode` tui 配置里的插件键。
pub const OPENCODE_TUI_KEY: &str = opencode::TUI_KEY;
/// `opencode` cli 配置里的插件键。
pub const OPENCODE_CLI_KEY: &str = opencode::CLI_KEY;

/// 一个 target 的 asset：落点相对该 target 的配置目录，另给出全文与版本。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asset {
    /// 对应的 target。
    pub target: Target,
    /// 相对配置目录的文件落点。
    pub relative_path: &'static str,
    /// 文件头里的 integration 版本。
    pub version: u32,
    /// 文件全文。
    pub content: &'static str,
}

/// 取一个 target 的 asset。
pub fn asset(target: Target) -> Asset {
    let ops = registry::ops(target);
    Asset {
        target,
        relative_path: ops.asset_relative_path,
        version: ops.asset_version,
        content: (ops.asset_content)(),
    }
}

/// 全部 17 个 target 的 asset，行序与 [`Target::ALL`] 一致。
pub fn all() -> [Asset; Target::ALL.len()] {
    Target::ALL.map(asset)
}

/// 一个 target 的 asset 全文。
pub fn content(target: Target) -> &'static str {
    asset(target).content
}

/// 一个 target 的 asset 相对落点。
pub fn relative_path(target: Target) -> &'static str {
    asset(target).relative_path
}

/// 本轮期望的文件头版本。
pub fn version(target: Target) -> u32 {
    asset(target).version
}

/// 文件头里的 integration 标识，取 target 标签。
pub fn id(target: Target) -> &'static str {
    target.label()
}

/// hook 类 target 的 `session` 触发命令；插件型 target 没有命令，返回 `None`。
pub fn hook_command(target: Target, path: &Path) -> Option<String> {
    let events = (registry::ops(target).events)();
    let session_event = events.iter().find(|item| item.action == "session")?;
    if target == Target::AntigravityCli {
        Some(hook::direct_command(path, session_event.action))
    } else {
        Some(hook::tty_command(path, session_event.action))
    }
}
