//! integration target 注册表：用 [`TargetOps`] 分派 17 个内置 target 的全部差异。
//!
//! 顺序与 [`Target::ALL`] 及上游 `integration_target_label` 一一对应。

use std::future::Future;
use std::pin::Pin;

use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;

use crate::integration::config::InstallError;
use crate::integration::targets::{
    self, Environment, ParseError, StatusInput, TargetPaths,
};
use crate::integration::{Status, Target};

/// 异步安装/撤销函数指针使用的装箱 Future。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 单个 hook 事件登记项（事件名、触发动作与可选 matcher）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookEvent {
    /// agent 配置里的事件名（如 `SessionStart`）。
    pub event: &'static str,
    /// 传给 hook 脚本的动作参数（如 `session`、`working`、`blocked`、`idle`）。
    pub action: &'static str,
    /// 可选的事件 matcher。
    pub matcher: Option<&'static str>,
}

/// 每个内置 target 的分派表项：路径求值、事件表、安装、撤销、状态判定。
pub struct TargetOps {
    /// 对应的 target。
    pub target: Target,
    /// 可用性探测的命令名列表（与上游 `integration_target_command_names` 对齐）。
    pub command_names: &'static [&'static str],
    /// 相对配置目录的主 asset 路径。
    pub asset_relative_path: &'static str,
    /// 期望的主 asset 版本号。
    pub asset_version: u32,
    /// 主 asset 全文。
    pub asset_content: fn() -> &'static str,
    /// 路径求值函数指针。
    pub resolve_paths: fn(&Environment) -> Result<TargetPaths, ParseError>,
    /// hook 事件表函数指针；插件型 target 返回空切片。
    pub events: fn() -> &'static [HookEvent],
    /// 安装函数指针。
    pub install: for<'a> fn(
        &'a File<'a>,
        &'a Terminals<'a>,
        &'a TargetPaths,
        Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), InstallError>>,
    /// 撤销函数指针。
    pub uninstall: for<'a> fn(
        &'a File<'a>,
        &'a Terminals<'a>,
        &'a TargetPaths,
        Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), InstallError>>,
    /// 状态判定函数指针。
    pub status: fn(StatusInput<'_>) -> Status,
}

/// 17 个内置 target 的分派表；下标与 [`Target::index`] 一一对应。
pub const OPS: [TargetOps; Target::ALL.len()] = [
    targets::pi::OPS,
    targets::omp::OPS,
    targets::claude::OPS,
    targets::codex::OPS,
    targets::copilot::OPS,
    targets::devin::OPS,
    targets::droid::OPS,
    targets::kimi::OPS,
    targets::opencode::OPS,
    targets::kilo::OPS,
    targets::hermes::OPS,
    targets::qodercli::OPS,
    targets::qwen::OPS,
    targets::cursor::OPS,
    targets::mastracode::OPS,
    targets::antigravity_cli::OPS,
    targets::grok::OPS,
];

/// 按 target 取其分派表项。
pub fn ops(target: Target) -> &'static TargetOps {
    let entry = &OPS[target.index()];
    debug_assert_eq!(entry.target, target);
    entry
}
