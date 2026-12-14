//! integration：内置 17 个 target 的词表、路径、asset、配置登记与状态判定。
//!
//! 词表取上游 `herdr/src/integration`：target 标签与顺序来自 `integration_target_label`
//! （`herdr/src/integration/registry.rs:7`），三档状态来自 `IntegrationStatusKind`
//! （`herdr/src/integration/types.rs:161`）。

/// 内置 target，行序严格按上游 `integration_target_label` 排列。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    Pi,
    Omp,
    Claude,
    Codex,
    Copilot,
    Devin,
    Droid,
    Kimi,
    Opencode,
    Kilo,
    Hermes,
    Qodercli,
    Qwen,
    Cursor,
    Mastracode,
    AntigravityCli,
    Grok,
}

impl Target {
    /// 全部 17 个内置 target；浮层行序、注册表与状态遍历都用它。
    pub const ALL: [Target; 17] = [
        Target::Pi,
        Target::Omp,
        Target::Claude,
        Target::Codex,
        Target::Copilot,
        Target::Devin,
        Target::Droid,
        Target::Kimi,
        Target::Opencode,
        Target::Kilo,
        Target::Hermes,
        Target::Qodercli,
        Target::Qwen,
        Target::Cursor,
        Target::Mastracode,
        Target::AntigravityCli,
        Target::Grok,
    ];

    /// 上游 `integration_target_label` 给出的标签。
    pub fn label(self) -> &'static str {
        match self {
            Target::Pi => "pi",
            Target::Omp => "omp",
            Target::Claude => "claude",
            Target::Codex => "codex",
            Target::Copilot => "copilot",
            Target::Devin => "devin",
            Target::Droid => "droid",
            Target::Kimi => "kimi",
            Target::Opencode => "opencode",
            Target::Kilo => "kilo",
            Target::Hermes => "hermes",
            Target::Qodercli => "qodercli",
            Target::Qwen => "qwen",
            Target::Cursor => "cursor",
            Target::Mastracode => "mastracode",
            Target::AntigravityCli => "antigravity-cli",
            Target::Grok => "grok",
        }
    }

    /// 在 [`Target::ALL`] 中的固定下标。
    pub const fn index(self) -> usize {
        match self {
            Target::Pi => 0,
            Target::Omp => 1,
            Target::Claude => 2,
            Target::Codex => 3,
            Target::Copilot => 4,
            Target::Devin => 5,
            Target::Droid => 6,
            Target::Kimi => 7,
            Target::Opencode => 8,
            Target::Kilo => 9,
            Target::Hermes => 10,
            Target::Qodercli => 11,
            Target::Qwen => 12,
            Target::Cursor => 13,
            Target::Mastracode => 14,
            Target::AntigravityCli => 15,
            Target::Grok => 16,
        }
    }
}

/// 安装状态，取上游 `IntegrationStatusKind`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NotInstalled,
    Current,
    Outdated,
}

impl Status {
    /// 浮层里的状态文本。
    pub fn text(self) -> &'static str {
        match self {
            Status::NotInstalled => crate::i18n::text("not installed", "未安装"),
            Status::Current => crate::i18n::text("up to date", "已是最新"),
            Status::Outdated => crate::i18n::text("outdated", "已过期"),
        }
    }
}

pub mod assets;
pub mod config;
pub mod hook;
pub mod registry;
pub mod targets;
