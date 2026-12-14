//! 界面文字的语言与词表。
//!
//! 当前语言由 `ui.language` 决定；没有写该键时按 `LC_ALL`、`LC_MESSAGES`、
//! `LANG` 的顺序判定，以 `zh` 开头取简体中文，其余取 English。
//!
//! 渲染路径不持有配置，因此当前语言保存在这里。写入点只有配置生效的三个入口：
//! 启动时读到配置、配置热重载应用新值、Settings 保存 `ui.language`。

use std::sync::atomic::{AtomicU8, Ordering};

/// 界面文字的语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    /// English。
    #[default]
    En,
    /// 简体中文。
    ZhHans,
}

impl Language {
    /// Settings 的 `language` 分节按这个顺序列出。
    pub const ALL: [Self; 2] = [Self::En, Self::ZhHans];

    /// 配置里的取值。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::ZhHans => "zh-Hans",
        }
    }

    /// Settings 里的显示名；语言名用各自语言书写，不随当前语言变化。
    pub fn label(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::ZhHans => "简体中文",
        }
    }

    /// 解析配置里的取值；`zh`、`zh-CN`、`zh-Hans-CN` 这类写法都归到简体中文。
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_lowercase();
        if value == "en" || value.starts_with("en-") || value.starts_with("en_") {
            return Some(Self::En);
        }
        if value == "zh"
            || value.starts_with("zh-")
            || value.starts_with("zh_")
        {
            return Some(Self::ZhHans);
        }
        None
    }

    /// 按环境变量判定缺省语言。
    pub fn detect() -> Self {
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            let Ok(value) = std::env::var(key) else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            return if value.to_ascii_lowercase().starts_with("zh") {
                Self::ZhHans
            } else {
                Self::En
            };
        }
        Self::En
    }

    fn index(self) -> u8 {
        match self {
            Self::En => 0,
            Self::ZhHans => 1,
        }
    }
}

/// 当前语言的下标；渲染路径每次取词表时读它。
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// 当前生效的语言。
pub fn language() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Language::ZhHans,
        _ => Language::En,
    }
}

/// 写入当前语言；配置生效的入口调用它。
pub fn set_language(language: Language) {
    CURRENT.store(language.index(), Ordering::Relaxed);
}

/// 按当前语言取一条文案。
pub fn text(en: &'static str, zh: &'static str) -> &'static str {
    match language() {
        Language::En => en,
        Language::ZhHans => zh,
    }
}

/// `Attention` 的显示名，供状态行、侧栏 token、单列 header 与 navigator 共用。
pub fn attention_label(attention: crate::agent::board::Attention) -> &'static str {
    use crate::agent::board::Attention;
    match attention {
        Attention::Blocked => text("blocked", "等人"),
        Attention::Working => text("working", "工作中"),
        Attention::Done => text("done", "完成未查看"),
        Attention::Idle => text("idle", "空闲"),
        Attention::Unknown => text("unknown", "未知"),
    }
}
