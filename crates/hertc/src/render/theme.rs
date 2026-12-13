//! 主题：18 个内置 palette、名称归一化、颜色解析与选区底色派生。

use ratatui::style::Color;

use crate::config::theme::{CustomThemeColors, ThemeConfig};
use crate::config::Diagnostic;

/// 全部内置主题名，与上游 `THEME_NAMES` 同序。
pub const THEME_NAMES: &[&str] = &[
    "catppuccin",
    "catppuccin-latte",
    "terminal",
    "tokyo-night",
    "tokyo-night-day",
    "dracula",
    "nord",
    "gruvbox",
    "gruvbox-light",
    "one-dark",
    "one-light",
    "solarized",
    "solarized-light",
    "kanagawa",
    "kanagawa-lotus",
    "rose-pine",
    "rose-pine-dawn",
    "vesper",
];

/// 界面用到的全部颜色。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    /// 强调色：聚焦 pane 边框与其它高亮位置。
    pub accent: Color,
    /// 画在 `accent` 底色上的文字色；`None` 时按 `panel_bg` 派生。
    pub accent_fg: Option<Color>,
    /// tab bar、浮层与模态框的底色。
    pub panel_bg: Color,
    /// 侧栏底色；`Reset` 保留外层终端底色。
    pub sidebar_bg: Color,
    /// 活动 space 与焦点 agent 行的底色。
    pub active_row_bg: Color,
    /// 导航模式选中行的底色。
    pub selection_bg: Color,
    /// 选中或聚焦项的浅表面色。
    pub surface0: Color,
    /// 悬停与活动态的稍亮表面色。
    pub surface1: Color,
    /// 分隔线用的极暗表面色。
    pub surface_dim: Color,
    /// 次级信息的灰阶。
    pub overlay0: Color,
    /// 比 `overlay0` 稍亮的灰阶。
    pub overlay1: Color,
    /// 正文色。
    pub text: Color,
    /// 次级正文色。
    pub subtext0: Color,
    /// 分支名与特殊标签色。
    pub mauve: Color,
    /// 完成与空闲态。
    pub green: Color,
    /// 处理中态。
    pub yellow: Color,
    /// 等人与告警态。
    pub red: Color,
    /// 未查看与完成通知的强调色。
    pub blue: Color,
    /// 通知强调与未查看标记。
    pub teal: Color,
    /// 中断与警告态。
    pub peach: Color,
}

impl Default for Palette {
    /// 缺省主题 `catppuccin`。
    fn default() -> Self {
        Self::catppuccin()
    }
}

impl Palette {
    /// 画在 `accent` 底色上的文字色：有宿主派生的填充前景时用它，
    /// 否则 `panel_bg` 为 `Reset` 取 `surface_dim`，其余取 `panel_bg`。
    pub fn accent_foreground(&self) -> Color {
        self.accent_fg.unwrap_or(match self.panel_bg {
            Color::Reset => self.surface_dim,
            color => color,
        })
    }

    /// 浮层填充用的前景色：`panel_bg` 为 `Reset` 取 `surface_dim`，其余取 `panel_bg`。
    pub fn fill_foreground(&self) -> Color {
        match self.panel_bg {
            Color::Reset => self.surface_dim,
            color => color,
        }
    }

    /// pane 边框的颜色：聚焦取 `accent`，未聚焦取 `overlay0`。
    pub fn pane_border(&self, focused: bool) -> Color {
        if focused { self.accent } else { self.overlay0 }
    }

    /// Catppuccin Mocha —— 默认主题。
    fn catppuccin() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(137, 180, 250),
            panel_bg: Color::Rgb(24, 24, 37),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(30, 30, 46),
            selection_bg: Color::Rgb(49, 50, 68),
            surface0: Color::Rgb(49, 50, 68),
            surface1: Color::Rgb(69, 71, 90),
            surface_dim: Color::Rgb(30, 30, 46),
            overlay0: Color::Rgb(108, 112, 134),
            overlay1: Color::Rgb(127, 132, 156),
            text: Color::Rgb(205, 214, 244),
            subtext0: Color::Rgb(166, 173, 200),
            mauve: Color::Rgb(203, 166, 247),
            green: Color::Rgb(166, 227, 161),
            yellow: Color::Rgb(249, 226, 175),
            red: Color::Rgb(243, 139, 168),
            blue: Color::Rgb(137, 180, 250),
            teal: Color::Rgb(148, 226, 213),
            peach: Color::Rgb(250, 179, 135),
        }
    }

    /// Catppuccin Latte —— 浅色 Catppuccin。
    fn catppuccin_latte() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(30, 102, 245),
            panel_bg: Color::Rgb(239, 241, 245),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(230, 233, 239),
            selection_bg: Color::Rgb(189, 208, 245),
            surface0: Color::Rgb(204, 208, 218),
            surface1: Color::Rgb(188, 192, 204),
            surface_dim: Color::Rgb(230, 233, 239),
            overlay0: Color::Rgb(156, 160, 176),
            overlay1: Color::Rgb(140, 143, 161),
            text: Color::Rgb(76, 79, 105),
            subtext0: Color::Rgb(108, 111, 133),
            mauve: Color::Rgb(136, 57, 239),
            green: Color::Rgb(64, 160, 43),
            yellow: Color::Rgb(223, 142, 29),
            red: Color::Rgb(210, 15, 57),
            blue: Color::Rgb(30, 102, 245),
            teal: Color::Rgb(23, 146, 153),
            peach: Color::Rgb(254, 100, 11),
        }
    }

    /// Terminal —— 16 色主题。
    fn terminal() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Blue,
            panel_bg: Color::Reset,
            sidebar_bg: Color::Reset,
            active_row_bg: Color::DarkGray,
            selection_bg: Color::Reset,
            surface0: Color::Reset,
            surface1: Color::DarkGray,
            surface_dim: Color::DarkGray,
            overlay0: Color::Gray,
            overlay1: Color::White,
            text: Color::Reset,
            subtext0: Color::Gray,
            mauve: Color::Gray,
            green: Color::Green,
            yellow: Color::Yellow,
            red: Color::LightRed,
            blue: Color::Blue,
            teal: Color::Cyan,
            peach: Color::Yellow,
        }
    }

    /// Tokyo Night —— 蓝紫风格。
    fn tokyo_night() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(122, 162, 247),
            panel_bg: Color::Rgb(26, 27, 38),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(35, 38, 54),
            selection_bg: Color::Rgb(45, 54, 80),
            surface0: Color::Rgb(36, 40, 59),
            surface1: Color::Rgb(65, 72, 104),
            surface_dim: Color::Rgb(26, 27, 38),
            overlay0: Color::Rgb(86, 95, 137),
            overlay1: Color::Rgb(105, 113, 150),
            text: Color::Rgb(192, 202, 245),
            subtext0: Color::Rgb(169, 177, 214),
            mauve: Color::Rgb(187, 154, 247),
            green: Color::Rgb(158, 206, 106),
            yellow: Color::Rgb(224, 175, 104),
            red: Color::Rgb(247, 118, 142),
            blue: Color::Rgb(122, 162, 247),
            teal: Color::Rgb(125, 207, 255),
            peach: Color::Rgb(255, 158, 100),
        }
    }

    /// Tokyo Night Day —— 浅色 Tokyo Night。
    fn tokyo_night_day() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(46, 125, 233),
            panel_bg: Color::Rgb(225, 226, 231),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(210, 211, 218),
            selection_bg: Color::Rgb(182, 202, 231),
            surface0: Color::Rgb(196, 200, 218),
            surface1: Color::Rgb(168, 174, 203),
            surface_dim: Color::Rgb(210, 211, 218),
            overlay0: Color::Rgb(137, 144, 179),
            overlay1: Color::Rgb(104, 112, 154),
            text: Color::Rgb(55, 96, 191),
            subtext0: Color::Rgb(97, 114, 176),
            mauve: Color::Rgb(120, 71, 189),
            green: Color::Rgb(88, 117, 57),
            yellow: Color::Rgb(140, 108, 62),
            red: Color::Rgb(245, 42, 101),
            blue: Color::Rgb(46, 125, 233),
            teal: Color::Rgb(17, 140, 116),
            peach: Color::Rgb(177, 92, 0),
        }
    }

    /// Dracula —— 紫粉绿。
    fn dracula() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(189, 147, 249),
            panel_bg: Color::Rgb(40, 42, 54),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(55, 60, 82),
            selection_bg: Color::Rgb(70, 63, 93),
            surface0: Color::Rgb(68, 71, 90),
            surface1: Color::Rgb(98, 114, 164),
            surface_dim: Color::Rgb(40, 42, 54),
            overlay0: Color::Rgb(98, 114, 164),
            overlay1: Color::Rgb(130, 140, 180),
            text: Color::Rgb(248, 248, 242),
            subtext0: Color::Rgb(210, 210, 220),
            mauve: Color::Rgb(255, 121, 198),
            green: Color::Rgb(80, 250, 123),
            yellow: Color::Rgb(241, 250, 140),
            red: Color::Rgb(255, 85, 85),
            blue: Color::Rgb(139, 233, 253),
            teal: Color::Rgb(139, 233, 253),
            peach: Color::Rgb(255, 184, 108),
        }
    }

    /// Nord —— 冷调蓝。
    fn nord() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(136, 192, 208),
            panel_bg: Color::Rgb(46, 52, 64),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(67, 76, 94),
            selection_bg: Color::Rgb(64, 80, 93),
            surface0: Color::Rgb(59, 66, 82),
            surface1: Color::Rgb(67, 76, 94),
            surface_dim: Color::Rgb(46, 52, 64),
            overlay0: Color::Rgb(76, 86, 106),
            overlay1: Color::Rgb(100, 110, 130),
            text: Color::Rgb(236, 239, 244),
            subtext0: Color::Rgb(216, 222, 233),
            mauve: Color::Rgb(180, 142, 173),
            green: Color::Rgb(163, 190, 140),
            yellow: Color::Rgb(235, 203, 139),
            red: Color::Rgb(191, 97, 106),
            blue: Color::Rgb(129, 161, 193),
            teal: Color::Rgb(143, 188, 187),
            peach: Color::Rgb(208, 135, 112),
        }
    }

    /// Gruvbox Dark —— 暖色复古。
    fn gruvbox() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(215, 153, 33),
            panel_bg: Color::Rgb(40, 40, 40),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(50, 49, 48),
            selection_bg: Color::Rgb(75, 63, 39),
            surface0: Color::Rgb(60, 56, 54),
            surface1: Color::Rgb(80, 73, 69),
            surface_dim: Color::Rgb(40, 40, 40),
            overlay0: Color::Rgb(146, 131, 116),
            overlay1: Color::Rgb(168, 153, 132),
            text: Color::Rgb(235, 219, 178),
            subtext0: Color::Rgb(213, 196, 161),
            mauve: Color::Rgb(211, 134, 155),
            green: Color::Rgb(184, 187, 38),
            yellow: Color::Rgb(250, 189, 47),
            red: Color::Rgb(251, 73, 52),
            blue: Color::Rgb(131, 165, 152),
            teal: Color::Rgb(142, 192, 124),
            peach: Color::Rgb(254, 128, 25),
        }
    }

    /// Gruvbox Light —— 浅色复古。
    fn gruvbox_light() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(7, 102, 120),
            panel_bg: Color::Rgb(251, 241, 199),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(242, 229, 188),
            selection_bg: Color::Rgb(235, 219, 178),
            surface0: Color::Rgb(235, 219, 178),
            surface1: Color::Rgb(213, 196, 161),
            surface_dim: Color::Rgb(242, 229, 188),
            overlay0: Color::Rgb(146, 131, 116),
            overlay1: Color::Rgb(124, 111, 100),
            text: Color::Rgb(60, 56, 54),
            subtext0: Color::Rgb(80, 73, 69),
            mauve: Color::Rgb(143, 63, 113),
            green: Color::Rgb(121, 116, 14),
            yellow: Color::Rgb(181, 118, 20),
            red: Color::Rgb(157, 0, 6),
            blue: Color::Rgb(7, 102, 120),
            teal: Color::Rgb(66, 123, 88),
            peach: Color::Rgb(175, 58, 3),
        }
    }

    /// One Dark —— Atom 经典深色。
    fn one_dark() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(97, 175, 239),
            panel_bg: Color::Rgb(40, 44, 52),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(49, 54, 64),
            selection_bg: Color::Rgb(51, 70, 89),
            surface0: Color::Rgb(44, 49, 58),
            surface1: Color::Rgb(62, 68, 81),
            surface_dim: Color::Rgb(40, 44, 52),
            overlay0: Color::Rgb(92, 99, 112),
            overlay1: Color::Rgb(115, 122, 135),
            text: Color::Rgb(171, 178, 191),
            subtext0: Color::Rgb(150, 156, 168),
            mauve: Color::Rgb(198, 120, 221),
            green: Color::Rgb(152, 195, 121),
            yellow: Color::Rgb(229, 192, 123),
            red: Color::Rgb(224, 108, 117),
            blue: Color::Rgb(97, 175, 239),
            teal: Color::Rgb(86, 182, 194),
            peach: Color::Rgb(209, 154, 102),
        }
    }

    /// One Light —— Atom 经典浅色。
    fn one_light() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(64, 120, 242),
            panel_bg: Color::Rgb(250, 250, 250),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(216, 219, 226),
            selection_bg: Color::Rgb(205, 219, 248),
            surface0: Color::Rgb(240, 240, 241),
            surface1: Color::Rgb(229, 229, 230),
            surface_dim: Color::Rgb(245, 245, 246),
            overlay0: Color::Rgb(160, 161, 167),
            overlay1: Color::Rgb(104, 107, 119),
            text: Color::Rgb(56, 58, 66),
            subtext0: Color::Rgb(104, 107, 119),
            mauve: Color::Rgb(166, 38, 164),
            green: Color::Rgb(80, 161, 79),
            yellow: Color::Rgb(193, 132, 1),
            red: Color::Rgb(228, 86, 73),
            blue: Color::Rgb(64, 120, 242),
            teal: Color::Rgb(1, 132, 188),
            peach: Color::Rgb(152, 104, 1),
        }
    }

    /// Solarized Dark —— 经典 Solarized。
    fn solarized() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(38, 139, 210),
            panel_bg: Color::Rgb(0, 43, 54),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(22, 75, 87),
            selection_bg: Color::Rgb(8, 62, 85),
            surface0: Color::Rgb(7, 54, 66),
            surface1: Color::Rgb(88, 110, 117),
            surface_dim: Color::Rgb(0, 43, 54),
            overlay0: Color::Rgb(88, 110, 117),
            overlay1: Color::Rgb(101, 123, 131),
            text: Color::Rgb(147, 161, 161),
            subtext0: Color::Rgb(131, 148, 150),
            mauve: Color::Rgb(211, 54, 130),
            green: Color::Rgb(133, 153, 0),
            yellow: Color::Rgb(181, 137, 0),
            red: Color::Rgb(220, 50, 47),
            blue: Color::Rgb(38, 139, 210),
            teal: Color::Rgb(42, 161, 152),
            peach: Color::Rgb(203, 75, 22),
        }
    }

    /// Solarized Light —— 浅色 Solarized。
    fn solarized_light() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(38, 139, 210),
            panel_bg: Color::Rgb(253, 246, 227),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(238, 232, 213),
            selection_bg: Color::Rgb(201, 220, 223),
            surface0: Color::Rgb(238, 232, 213),
            surface1: Color::Rgb(147, 161, 161),
            surface_dim: Color::Rgb(238, 232, 213),
            overlay0: Color::Rgb(147, 161, 161),
            overlay1: Color::Rgb(88, 110, 117),
            text: Color::Rgb(101, 123, 131),
            subtext0: Color::Rgb(131, 148, 150),
            mauve: Color::Rgb(211, 54, 130),
            green: Color::Rgb(133, 153, 0),
            yellow: Color::Rgb(181, 137, 0),
            red: Color::Rgb(220, 50, 47),
            blue: Color::Rgb(38, 139, 210),
            teal: Color::Rgb(42, 161, 152),
            peach: Color::Rgb(203, 75, 22),
        }
    }

    /// Kanagawa —— 源自葛饰北斋。
    fn kanagawa() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(126, 156, 216),
            panel_bg: Color::Rgb(31, 31, 40),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(54, 54, 70),
            selection_bg: Color::Rgb(50, 56, 75),
            surface0: Color::Rgb(42, 42, 55),
            surface1: Color::Rgb(54, 54, 70),
            surface_dim: Color::Rgb(31, 31, 40),
            overlay0: Color::Rgb(114, 113, 105),
            overlay1: Color::Rgb(135, 134, 125),
            text: Color::Rgb(220, 215, 186),
            subtext0: Color::Rgb(200, 195, 170),
            mauve: Color::Rgb(149, 127, 184),
            green: Color::Rgb(118, 148, 106),
            yellow: Color::Rgb(192, 163, 110),
            red: Color::Rgb(195, 64, 67),
            blue: Color::Rgb(126, 156, 216),
            teal: Color::Rgb(127, 180, 202),
            peach: Color::Rgb(255, 160, 102),
        }
    }

    /// Kanagawa Lotus —— 浅色 Kanagawa。
    fn kanagawa_lotus() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(77, 105, 155),
            panel_bg: Color::Rgb(242, 236, 188),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(213, 206, 163),
            selection_bg: Color::Rgb(220, 213, 172),
            surface0: Color::Rgb(220, 213, 172),
            surface1: Color::Rgb(201, 203, 209),
            surface_dim: Color::Rgb(213, 206, 163),
            overlay0: Color::Rgb(160, 156, 172),
            overlay1: Color::Rgb(138, 137, 128),
            text: Color::Rgb(84, 84, 100),
            subtext0: Color::Rgb(67, 67, 108),
            mauve: Color::Rgb(98, 76, 131),
            green: Color::Rgb(111, 137, 78),
            yellow: Color::Rgb(119, 113, 63),
            red: Color::Rgb(200, 64, 83),
            blue: Color::Rgb(77, 105, 155),
            teal: Color::Rgb(78, 140, 162),
            peach: Color::Rgb(204, 109, 0),
        }
    }

    /// Rosé Pine —— 柔和雅致。
    fn rose_pine() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(196, 167, 231),
            panel_bg: Color::Rgb(25, 23, 36),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(38, 35, 58),
            selection_bg: Color::Rgb(59, 52, 75),
            surface0: Color::Rgb(31, 29, 46),
            surface1: Color::Rgb(38, 35, 58),
            surface_dim: Color::Rgb(38, 35, 58),
            overlay0: Color::Rgb(110, 106, 134),
            overlay1: Color::Rgb(144, 140, 170),
            text: Color::Rgb(224, 222, 244),
            subtext0: Color::Rgb(200, 197, 220),
            mauve: Color::Rgb(196, 167, 231),
            green: Color::Rgb(49, 116, 143),
            yellow: Color::Rgb(246, 193, 119),
            red: Color::Rgb(235, 111, 146),
            blue: Color::Rgb(49, 116, 143),
            teal: Color::Rgb(156, 207, 216),
            peach: Color::Rgb(234, 154, 151),
        }
    }

    /// Rosé Pine Dawn —— 浅色 Rosé Pine。
    fn rose_pine_dawn() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(144, 122, 169),
            panel_bg: Color::Rgb(250, 244, 237),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(227, 217, 207),
            selection_bg: Color::Rgb(242, 233, 225),
            surface0: Color::Rgb(242, 233, 225),
            surface1: Color::Rgb(255, 250, 243),
            surface_dim: Color::Rgb(242, 233, 225),
            overlay0: Color::Rgb(152, 147, 165),
            overlay1: Color::Rgb(121, 117, 147),
            text: Color::Rgb(70, 66, 97),
            subtext0: Color::Rgb(121, 117, 147),
            mauve: Color::Rgb(144, 122, 169),
            green: Color::Rgb(40, 105, 131),
            yellow: Color::Rgb(234, 157, 52),
            red: Color::Rgb(180, 99, 122),
            blue: Color::Rgb(40, 105, 131),
            teal: Color::Rgb(86, 148, 159),
            peach: Color::Rgb(215, 130, 126),
        }
    }

    /// Vesper —— 极简高对比单色配蜜桃与薄荷强调。
    fn vesper() -> Self {
        Self {
            accent_fg: None,
            accent: Color::Rgb(255, 199, 153),
            panel_bg: Color::Rgb(26, 26, 26),
            sidebar_bg: Color::Reset,
            active_row_bg: Color::Rgb(16, 16, 16),
            selection_bg: Color::Rgb(35, 35, 35),
            surface0: Color::Rgb(35, 35, 35),
            surface1: Color::Rgb(40, 40, 40),
            surface_dim: Color::Rgb(16, 16, 16),
            overlay0: Color::Rgb(92, 92, 92),
            overlay1: Color::Rgb(126, 126, 126),
            text: Color::Rgb(255, 255, 255),
            subtext0: Color::Rgb(160, 160, 160),
            mauve: Color::Rgb(255, 209, 168),
            green: Color::Rgb(153, 255, 228),
            yellow: Color::Rgb(255, 199, 153),
            red: Color::Rgb(255, 128, 128),
            blue: Color::Rgb(176, 176, 176),
            teal: Color::Rgb(102, 221, 204),
            peach: Color::Rgb(255, 199, 153),
        }
    }

    /// 18 个内置主题之一；`name` 已按 [`canonical_name`] 归一化。
    pub fn from_name(name: &str) -> Option<Self> {
        match canonical_name(name)? {
            "catppuccin" => Some(Self::catppuccin()),
            "catppuccin-latte" => Some(Self::catppuccin_latte()),
            "terminal" => Some(Self::terminal()),
            "tokyo-night" => Some(Self::tokyo_night()),
            "tokyo-night-day" => Some(Self::tokyo_night_day()),
            "dracula" => Some(Self::dracula()),
            "nord" => Some(Self::nord()),
            "gruvbox" => Some(Self::gruvbox()),
            "gruvbox-light" => Some(Self::gruvbox_light()),
            "one-dark" => Some(Self::one_dark()),
            "one-light" => Some(Self::one_light()),
            "solarized" => Some(Self::solarized()),
            "solarized-light" => Some(Self::solarized_light()),
            "kanagawa" => Some(Self::kanagawa()),
            "kanagawa-lotus" => Some(Self::kanagawa_lotus()),
            "rose-pine" => Some(Self::rose_pine()),
            "rose-pine-dawn" => Some(Self::rose_pine_dawn()),
            "vesper" => Some(Self::vesper()),
            _ => None,
        }
    }

    /// 把自定义颜色叠加到本 palette 上；只覆盖显式写出的字段。
    ///
    /// 覆盖 `accent`、`panel_bg` 或 `surface_dim` 时丢弃宿主派生的 `accent_fg`。
    pub fn with_overrides(mut self, custom: &CustomThemeColors) -> Self {
        if custom.accent.is_some()
            || custom.panel_bg.is_some()
            || custom.surface_dim.is_some()
        {
            self.accent_fg = None;
        }
        if let Some(color) = custom.accent {
            self.accent = color;
        }
        if let Some(color) = custom.panel_bg {
            self.panel_bg = color;
        }
        if let Some(color) = custom.sidebar_bg {
            self.sidebar_bg = color;
        }
        if let Some(color) = custom.active_row_bg {
            self.active_row_bg = color;
        }
        if let Some(color) = custom.selection_bg {
            self.selection_bg = color;
        }
        if let Some(color) = custom.surface0 {
            self.surface0 = color;
        }
        if let Some(color) = custom.surface1 {
            self.surface1 = color;
        }
        if let Some(color) = custom.surface_dim {
            self.surface_dim = color;
        }
        if let Some(color) = custom.overlay0 {
            self.overlay0 = color;
        }
        if let Some(color) = custom.overlay1 {
            self.overlay1 = color;
        }
        if let Some(color) = custom.text {
            self.text = color;
        }
        if let Some(color) = custom.subtext0 {
            self.subtext0 = color;
        }
        if let Some(color) = custom.mauve {
            self.mauve = color;
        }
        if let Some(color) = custom.green {
            self.green = color;
        }
        if let Some(color) = custom.yellow {
            self.yellow = color;
        }
        if let Some(color) = custom.red {
            self.red = color;
        }
        if let Some(color) = custom.blue {
            self.blue = color;
        }
        if let Some(color) = custom.teal {
            self.teal = color;
        }
        if let Some(color) = custom.peach {
            self.peach = color;
        }
        self
    }
}

/// 主题名归一化：小写、空格与下划线折成连字符，再匹配内置名与别名。
pub fn canonical_name(name: &str) -> Option<&'static str> {
    match name.to_lowercase().replace([' ', '_'], "-").as_str() {
        "catppuccin" | "catppuccin-mocha" => Some("catppuccin"),
        "catppuccin-latte" | "latte" | "light" => Some("catppuccin-latte"),
        "terminal" => Some("terminal"),
        "tokyo-night" | "tokyonight" => Some("tokyo-night"),
        "tokyo-night-day" | "tokyo-day" | "tokyonight-day" => Some("tokyo-night-day"),
        "dracula" => Some("dracula"),
        "nord" => Some("nord"),
        "gruvbox" | "gruvbox-dark" => Some("gruvbox"),
        "gruvbox-light" => Some("gruvbox-light"),
        "one-dark" | "onedark" => Some("one-dark"),
        "one-light" | "onelight" => Some("one-light"),
        "solarized" | "solarized-dark" => Some("solarized"),
        "solarized-light" => Some("solarized-light"),
        "kanagawa" => Some("kanagawa"),
        "kanagawa-lotus" | "lotus" => Some("kanagawa-lotus"),
        "rose-pine" | "rosepine" => Some("rose-pine"),
        "rose-pine-dawn" | "rosepine-dawn" | "dawn" => Some("rose-pine-dawn"),
        "vesper" => Some("vesper"),
        _ => None,
    }
}

/// 解析颜色：`#rrggbb`、`#rgb`、`rgb(r,g,b)`、ANSI 颜色名与 `reset` 别名。
///
/// 无法识别时返回 `None`；合法的 `reset` 返回 `Color::Reset`。
pub fn parse_color(value: &str) -> Option<Color> {
    let value = value.trim().to_ascii_lowercase();

    match value.as_str() {
        "reset" | "default" | "none" | "transparent" => return Some(Color::Reset),
        _ => {}
    }

    if let Some(hex) = value.strip_prefix('#') {
        if hex.len() == 6 && hex.is_ascii() {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some(Color::Rgb(r, g, b));
        }
        if hex.len() == 3 {
            let mut channels = hex.chars();
            let r = channels.next()?.to_digit(16)? as u8;
            let g = channels.next()?.to_digit(16)? as u8;
            let b = channels.next()?.to_digit(16)? as u8;
            return Some(Color::Rgb(r * 17, g * 17, b * 17));
        }
        return None;
    }

    if let Some(inner) = value.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() != 3 {
            return None;
        }
        let r = parts[0].trim().parse::<u8>().ok()?;
        let g = parts[1].trim().parse::<u8>().ok()?;
        let b = parts[2].trim().parse::<u8>().ok()?;
        return Some(Color::Rgb(r, g, b));
    }

    match value.as_str() {
        "black" => Some(Color::Black),
        "red" => Some(Color::Red),
        "green" => Some(Color::Green),
        "yellow" => Some(Color::Yellow),
        "blue" => Some(Color::Blue),
        "magenta" | "purple" => Some(Color::Magenta),
        "cyan" => Some(Color::Cyan),
        "white" => Some(Color::White),
        "gray" | "grey" => Some(Color::Gray),
        "darkgray" | "darkgrey" => Some(Color::DarkGray),
        "lightred" => Some(Color::LightRed),
        "lightgreen" => Some(Color::LightGreen),
        "lightyellow" => Some(Color::LightYellow),
        "lightblue" => Some(Color::LightBlue),
        "lightmagenta" => Some(Color::LightMagenta),
        "lightcyan" => Some(Color::LightCyan),
        _ => None,
    }
}

/// 在宿主明暗未知时解析主题与诊断。
pub fn resolve(config: &ThemeConfig) -> (Palette, Vec<Diagnostic>) {
    resolve_effective_theme(config, None, None)
}

/// 按宿主明暗选择基础主题，依次叠加通用与当前明暗的配置颜色。
pub fn resolve_effective_theme(
    config: &ThemeConfig,
    appearance: Option<crate::host::HostAppearance>,
    accent: Option<Color>,
) -> (Palette, Vec<Diagnostic>) {
    let (name, mode_custom, diagnostics) = resolve_theme(config, appearance);
    let mut palette = Palette::from_name(name)
        .expect("主题名已归一化")
        .with_overrides(&config.custom);
    if config.custom.accent.is_none()
        && let Some(accent) = accent
    {
        palette.accent = accent;
        palette.accent_fg = None;
    }
    if let Some(custom) = mode_custom {
        palette = palette.with_overrides(custom);
    }
    (palette, diagnostics)
}

/// 取得当前宿主明暗对应的内置主题名，供 Settings 标记已生效的选项。
pub(crate) fn effective_theme_name(
    config: &ThemeConfig,
    appearance: Option<crate::host::HostAppearance>,
) -> &'static str {
    resolve_theme(config, appearance).0
}

fn resolve_theme(
    config: &ThemeConfig,
    appearance: Option<crate::host::HostAppearance>,
) -> (&'static str, Option<&CustomThemeColors>, Vec<Diagnostic>) {
    use crate::host::HostAppearance;

    let mut diagnostics = Vec::new();
    let mut name =
        |key: &str, value: Option<&str>, default: &'static str, fallback: &'static str| {
            let Some(value) = value else { return default };
            canonical_name(value).unwrap_or_else(|| {
                diagnostics.push(Diagnostic {
                    key: key.to_string(),
                    line: config.line(key),
                    message: format!(
                        "未知主题名 {value:?}，按 {fallback:?} 生效；有效主题：{}",
                        THEME_NAMES.join(", "),
                    ),
                });
                fallback
            })
        };
    let manual = name(
        "theme.name",
        config.name.as_deref(),
        "catppuccin",
        "catppuccin",
    );
    let (default_dark, default_light) = sibling_theme_names(manual);
    let dark = name(
        "theme.dark_name",
        config.dark_name.as_deref(),
        default_dark,
        "catppuccin",
    );
    let light = name(
        "theme.light_name",
        config.light_name.as_deref(),
        default_light,
        "catppuccin-latte",
    );
    let (selected, mode_custom) = if config.auto_switch {
        match appearance.unwrap_or(HostAppearance::Dark) {
            HostAppearance::Dark => (dark, Some(&config.custom_dark)),
            HostAppearance::Light => (light, Some(&config.custom_light)),
        }
    } else {
        (manual, None)
    };
    (selected, mode_custom, diagnostics)
}

/// 上游 `sibling_theme_names` 定义的明暗主题配对。
fn sibling_theme_names(name: &'static str) -> (&'static str, &'static str) {
    match name {
        "catppuccin" | "catppuccin-latte" => ("catppuccin", "catppuccin-latte"),
        "tokyo-night" | "tokyo-night-day" => ("tokyo-night", "tokyo-night-day"),
        "gruvbox" | "gruvbox-light" => ("gruvbox", "gruvbox-light"),
        "one-dark" | "one-light" => ("one-dark", "one-light"),
        "solarized" | "solarized-light" => ("solarized", "solarized-light"),
        "kanagawa" | "kanagawa-lotus" => ("kanagawa", "kanagawa-lotus"),
        "rose-pine" | "rose-pine-dawn" => ("rose-pine", "rose-pine-dawn"),
        _ => (name, name),
    }
}

/// 选区底色：主题的 `selection_bg` 为 `Reset` 时按主题基准色派生。
pub fn derive_selection_bg(palette: &Palette) -> Color {
    if palette.selection_bg != Color::Reset {
        return palette.selection_bg;
    }
    let Some((r, g, b)) = rgb(palette.panel_bg).or_else(|| rgb(palette.surface_dim)) else {
        return palette.overlay0;
    };
    let target = if luminance(r, g, b) < 0.5 { 255.0_f32 } else { 0.0_f32 };
    let mix = |channel: u8| -> u8 {
        (f32::from(channel) + (target - f32::from(channel)) * 0.28).round() as u8
    };
    Color::Rgb(mix(r), mix(g), mix(b))
}

/// 选区前景：按底色的相对亮度取黑或白，取对比度更大的一侧。
pub fn contrast_fg(background: Color, fallback: Color) -> Color {
    let Some((r, g, b)) = rgb(background) else {
        return fallback;
    };
    let luminance = luminance(r, g, b);
    let black = (luminance + 0.05) / 0.05;
    let white = 1.05 / (luminance + 0.05);
    if black > white {
        Color::Rgb(0, 0, 0)
    } else {
        Color::Rgb(255, 255, 255)
    }
}

/// 颜色的 RGB 三元组；`Reset` 没有确定的 RGB。
fn rgb(color: Color) -> Option<(u8, u8, u8)> {
    match color {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        Color::Black => Some((0, 0, 0)),
        Color::Red => Some((205, 49, 49)),
        Color::Green => Some((13, 188, 121)),
        Color::Yellow => Some((229, 229, 16)),
        Color::Blue => Some((36, 114, 200)),
        Color::Magenta => Some((188, 63, 188)),
        Color::Cyan => Some((17, 168, 205)),
        Color::Gray => Some((229, 229, 229)),
        Color::DarkGray => Some((102, 102, 102)),
        Color::LightRed => Some((241, 76, 76)),
        Color::LightGreen => Some((35, 209, 139)),
        Color::LightYellow => Some((245, 245, 67)),
        Color::LightBlue => Some((59, 142, 234)),
        Color::LightMagenta => Some((214, 112, 214)),
        Color::LightCyan => Some((41, 184, 219)),
        Color::White => Some((255, 255, 255)),
        _ => None,
    }
}

/// sRGB 相对亮度。
fn luminance(r: u8, g: u8, b: u8) -> f32 {
    fn channel(value: u8) -> f32 {
        let value = f32::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}
