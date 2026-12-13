//! 主题配置：`[theme]` 的名字与辅助键、`[theme.custom]` 的颜色键，以及每个键所在行。

use std::collections::BTreeMap;

use ratatui::style::Color;
use toml::de::DeTable;

use super::{line_of, Diagnostic};

/// 用完整 TOML 路径定位键所在行。
pub(super) fn key_line(text: &str, path: &str) -> usize {
    let locate = || {
        let document = DeTable::parse(text).ok()?;
        let mut table = document.get_ref();
        let mut parts = path.split('.').peekable();
        while let Some(part) = parts.next() {
            let (name, value) = table
                .iter()
                .find(|(name, _)| name.get_ref().as_ref() == part)?;
            if parts.peek().is_none() {
                return Some(
                    text.as_bytes()[..name.span().start]
                        .iter()
                        .filter(|&&byte| byte == b'\n')
                        .count()
                        + 1,
                );
            }
            table = value.get_ref().as_table()?;
        }
        None
    };
    locate().unwrap_or_else(|| line_of(text, path))
}

/// `[theme.custom]` 的颜色键：叠加在所选内置主题之上。
///
/// 每个字段只记录用户显式写出的颜色；`None` 表示沿用内置主题的值。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomThemeColors {
    /// 强调色：聚焦 pane 边框与其它取 `accent` 的位置。
    pub accent: Option<Color>,
    /// tab bar、浮层与模态框的底色。
    pub panel_bg: Option<Color>,
    /// 侧栏底色。
    pub sidebar_bg: Option<Color>,
    /// 活动 space 与焦点 agent 行的底色。
    pub active_row_bg: Option<Color>,
    /// 导航模式选中行的底色。
    pub selection_bg: Option<Color>,
    /// 选中或聚焦项的浅表面色。
    pub surface0: Option<Color>,
    /// 悬停与活动态的稍亮表面色。
    pub surface1: Option<Color>,
    /// 分隔线用的极暗表面色。
    pub surface_dim: Option<Color>,
    /// 次级信息的灰阶。
    pub overlay0: Option<Color>,
    /// 比 `overlay0` 稍亮的灰阶。
    pub overlay1: Option<Color>,
    /// 正文色。
    pub text: Option<Color>,
    /// 次级正文色：space 编号、暗标签。
    pub subtext0: Option<Color>,
    /// 分支名与特殊标签色。
    pub mauve: Option<Color>,
    /// 完成与空闲态。
    pub green: Option<Color>,
    /// 处理中态。
    pub yellow: Option<Color>,
    /// 等人与告警态。
    pub red: Option<Color>,
    /// 未查看与完成通知的强调色。
    pub blue: Option<Color>,
    /// 通知强调与未查看标记。
    pub teal: Option<Color>,
    /// 中断与警告态。
    pub peach: Option<Color>,
}

/// `[theme]` 与 `[theme.custom]` 的配置。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThemeConfig {
    /// `theme.name`：内置主题名，缺省 `catppuccin`。
    pub name: Option<String>,
    /// `theme.auto_switch`：跟随宿主明暗切换。
    pub auto_switch: bool,
    /// `theme.dark_name`：宿主为深色时的主题名。
    pub dark_name: Option<String>,
    /// `theme.light_name`：宿主为浅色时的主题名。
    pub light_name: Option<String>,
    /// `[theme.custom]` 的颜色覆盖。
    pub custom: CustomThemeColors,
    /// 自动切换到 dark 时最后叠加的颜色。
    pub custom_dark: CustomThemeColors,
    /// 自动切换到 light 时最后叠加的颜色。
    pub custom_light: CustomThemeColors,
    /// 各键所在行，键用 `theme.name`、`theme.custom.text` 这样的全名。
    pub lines: BTreeMap<String, usize>,
}

impl ThemeConfig {
    /// 该键所在行（1 起）；未记录时为 1。
    pub fn line(&self, key: &str) -> usize {
        self.lines.get(key).copied().unwrap_or(1)
    }
}

/// 读取 `[theme]`：三个主题名键、`auto_switch` 与 `[theme.custom]` 的颜色键。
///
/// 未知键、非法类型与无法解析的颜色各报一条 `Diagnostic` 并保留内置值；
/// 其余键照常生效，每个键所在行记进 `lines`。
pub fn read(
    text: &str,
    value: &toml::Value,
    diagnostics: &mut Vec<Diagnostic>,
) -> ThemeConfig {
    let mut config = ThemeConfig::default();
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "theme".to_string(),
            line: line_of(text, "theme"),
            message: "必须是表".to_string(),
        });
        return config;
    };
    for (key, value) in entries {
        let full_key = format!("theme.{key}");
        let line = key_line(text, &full_key);
        config.lines.insert(full_key.clone(), line);
        match key.as_str() {
            "name" => config.name = read_name(&full_key, line, value, diagnostics),
            "dark_name" => config.dark_name = read_name(&full_key, line, value, diagnostics),
            "light_name" => config.light_name = read_name(&full_key, line, value, diagnostics),
            "auto_switch" => match value.as_bool() {
                Some(flag) => config.auto_switch = flag,
                None => diagnostics.push(Diagnostic {
                    key: "theme.auto_switch".to_string(),
                    line,
                    message: "必须是布尔".to_string(),
                }),
            },
            "custom" => read_custom(text, value, &mut config, diagnostics),
            _ => diagnostics.push(Diagnostic {
                key: full_key,
                line,
                message: "未知键".to_string(),
            }),
        }
    }
    config
}

/// 读一个主题名键：非字符串时报错并留 `None`。
fn read_name(
    key: &str,
    line: usize,
    value: &toml::Value,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<String> {
    match value.as_str() {
        Some(name) => Some(name.to_string()),
        None => {
            diagnostics.push(Diagnostic {
                key: key.to_string(),
                line,
                message: "必须是字符串".to_string(),
            });
            None
        }
    }
}

/// 读 `[theme.custom]`：逐个颜色键解析并写入，未知键与非法值只报诊断。
fn read_custom(
    text: &str,
    value: &toml::Value,
    config: &mut ThemeConfig,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(entries) = value.as_table() else {
        diagnostics.push(Diagnostic {
            key: "theme.custom".to_string(),
            line: line_of(text, "custom"),
            message: "必须是表".to_string(),
        });
        return;
    };
    for (key, value) in entries {
        let full_key = format!("theme.custom.{key}");
        let line = key_line(text, &full_key);
        config.lines.insert(full_key.clone(), line);
        let mode = match key.as_str() {
            "dark" => &mut config.custom_dark,
            "light" => &mut config.custom_light,
            _ => {
                read_custom_color(&full_key, key, line, &mut config.custom, value, diagnostics);
                continue;
            }
        };
        if let Some(entries) = value.as_table() {
            for (key, value) in entries {
                let key_path = format!("{full_key}.{key}");
                let line = key_line(text, &key_path);
                config.lines.insert(key_path.clone(), line);
                read_custom_color(&key_path, key, line, mode, value, diagnostics);
            }
        } else {
            diagnostics.push(Diagnostic {
                key: full_key,
                line,
                message: "必须是表".to_string(),
            });
        }
    }
}

/// 处理一个 `[theme.custom]` 键：写颜色或报诊断。
fn read_custom_color(
    full_key: &str,
    key: &str,
    line: usize,
    custom: &mut CustomThemeColors,
    value: &toml::Value,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(field) = custom_color_field(custom, key) else {
        diagnostics.push(Diagnostic {
            key: full_key.to_string(),
            line,
            message: "未知键".to_string(),
        });
        return;
    };
    let Some(raw) = value.as_str() else {
        diagnostics.push(Diagnostic {
            key: full_key.to_string(),
            line,
            message: "必须是字符串".to_string(),
        });
        return;
    };
    match crate::render::theme::parse_color(raw) {
        Some(color) => *field = Some(color),
        None => diagnostics.push(Diagnostic {
            key: full_key.to_string(),
            line,
            message: "无法识别的颜色".to_string(),
        }),
    }
}

/// 颜色键到字段的映射；未知键返回 `None`。
fn custom_color_field<'a>(
    custom: &'a mut CustomThemeColors,
    key: &str,
) -> Option<&'a mut Option<Color>> {
    let field = match key {
        "accent" => &mut custom.accent,
        "panel_bg" => &mut custom.panel_bg,
        "sidebar_bg" => &mut custom.sidebar_bg,
        "active_row_bg" => &mut custom.active_row_bg,
        "selection_bg" => &mut custom.selection_bg,
        "surface0" => &mut custom.surface0,
        "surface1" => &mut custom.surface1,
        "surface_dim" => &mut custom.surface_dim,
        "overlay0" => &mut custom.overlay0,
        "overlay1" => &mut custom.overlay1,
        "text" => &mut custom.text,
        "subtext0" => &mut custom.subtext0,
        "mauve" => &mut custom.mauve,
        "green" => &mut custom.green,
        "yellow" => &mut custom.yellow,
        "red" => &mut custom.red,
        "blue" => &mut custom.blue,
        "teal" => &mut custom.teal,
        "peach" => &mut custom.peach,
        _ => return None,
    };
    Some(field)
}
