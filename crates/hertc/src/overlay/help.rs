//! help 浮层：分组、过滤与布局，内容取自当前键位表。

// 分组与键列取自 herdr 0.9.5 src/input/keybind_help.rs 和 src/client/shell/overlays.rs（Apache-2.0）。
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::i18n;
use crate::render::theme::Palette;

use crate::input::keys::{Action, KeyMap};

/// 一组帮助条目。
pub struct HelpGroup {
    /// 组标题。
    pub title: &'static str,
    /// 键列与说明。
    pub entries: Vec<(String, String)>,
}

/// 纯文本调用方读取的折行结果。
pub struct HelpLayout {
    pub lines: Vec<String>,
    pub total_rows: usize,
}

/// `global` 组中 `prefix mode` 之后的行，顺序同上游 help。
const GLOBAL: &[(Action, &str, &str)] = &[
    (Action::Help, "keybinds", "快捷键"),
    (Action::Settings, "settings", "设置"),
    (Action::Detach, "detach", "脱离"),
    (Action::ReloadConfig, "reload config", "重载配置"),
    (Action::OpenNotificationTarget, "open notification target", "打开通知目标"),
];

/// `workspaces / tabs` 组的行，顺序同上游 help，只保留已实现的动作。
const WORKSPACES: &[(Action, &str, &str)] = &[
    (Action::WorkspacePicker, "workspace navigation", "workspace 导航"),
    (Action::OpenNavigator, "session navigator", "session 导航器"),
    (Action::NewWorkspace, "new workspace", "新建 workspace"),
    (Action::NewWorktree, "new worktree", "新建 worktree"),
    (Action::OpenWorktree, "open worktree", "打开 worktree"),
    (Action::RemoveWorktree, "delete worktree checkout", "删除 worktree checkout"),
    (Action::RenameWorkspace, "rename workspace", "重命名 workspace"),
    (Action::CloseWorkspace, "close workspace", "关闭 workspace"),
    (Action::PreviousWorkspace, "previous workspace", "上一个 workspace"),
    (Action::NextWorkspace, "next workspace", "下一个 workspace"),
    (Action::SwitchWorkspace(1), "switch workspace 1-9", "切换到 workspace 1-9"),
    (Action::PreviousAgent, "previous agent", "上一个 agent"),
    (Action::NextAgent, "next agent", "下一个 agent"),
    (Action::FocusAgent(1), "focus agent 1-9", "聚焦 agent 1-9"),
    (Action::NewTab, "new tab", "新建 tab"),
    (Action::RenameTab, "rename tab", "重命名 tab"),
    (Action::PreviousTab, "previous tab", "上一个 tab"),
    (Action::NextTab, "next tab", "下一个 tab"),
    (Action::MoveTabPrevious, "move tab left", "tab 左移"),
    (Action::MoveTabNext, "move tab right", "tab 右移"),
    (Action::SwitchTab(1), "switch tab 1-9", "切换到 tab 1-9"),
    (Action::CloseTab, "close tab", "关闭 tab"),
];

/// `panes` 组的行，顺序同上游 help，只保留已实现的动作。
const PANES: &[(Action, &str, &str)] = &[
    (Action::SplitVertical, "split vertical", "垂直分屏"),
    (Action::SplitHorizontal, "split horizontal", "水平分屏"),
    (Action::ClosePane, "close pane", "关闭 pane"),
    (Action::RenamePane, "rename pane", "重命名 pane"),
    (Action::EditScrollback, "edit scrollback", "编辑 scrollback"),
    (Action::CopyMode, "copy mode", "copy 模式"),
    (Action::Zoom, "zoom pane", "zoom pane"),
    (Action::EnterResizeMode, "resize mode", "调整模式"),
    (Action::ResizePaneLeft, "resize pane left", "调整 pane 左"),
    (Action::ResizePaneDown, "resize pane down", "调整 pane 下"),
    (Action::ResizePaneUp, "resize pane up", "调整 pane 上"),
    (Action::ResizePaneRight, "resize pane right", "调整 pane 右"),
    (Action::ToggleSidebar, "toggle sidebar", "收起/展开侧栏"),
    (Action::FocusPaneLeft, "focus pane left", "聚焦左侧 pane"),
    (Action::FocusPaneDown, "focus pane down", "聚焦下方 pane"),
    (Action::FocusPaneUp, "focus pane up", "聚焦上方 pane"),
    (Action::FocusPaneRight, "focus pane right", "聚焦右侧 pane"),
    (Action::CyclePaneNext, "cycle pane next", "下一个 pane"),
    (Action::CyclePanePrevious, "cycle pane previous", "上一个 pane"),
    (Action::LastPane, "last pane", "上一个 pane"),
];

/// 从生效的键位表生成各组帮助条目。
pub fn groups(map: &KeyMap) -> Vec<HelpGroup> {
    let mut global = Vec::new();
    let prefix_keys = map
        .prefixes()
        .iter()
        .map(|combo| combo.label())
        .collect::<Vec<_>>()
        .join(" / ");
    global.push((prefix_keys, i18n::text("prefix mode", "前缀模式").to_string()));
    global.extend(GLOBAL.iter().map(|&(action, en, zh)| {
        (key_label(map, action), i18n::text(en, zh).to_string())
    }));

    let navigate = |action| {
        let labels: Vec<_> = map.navigate(action).iter().map(|combo| combo.label()).collect();
        if labels.is_empty() { unset_label() } else { labels.join(" / ") }
    };
    let mut groups = vec![
        HelpGroup {
            title: i18n::text("global", "全局"),
            entries: global,
        },
        HelpGroup {
            title: i18n::text("navigation", "导航"),
            entries: vec![
                ("esc".into(), i18n::text("back", "返回").into()),
                (format!("{} / {}", navigate(Action::PreviousWorkspace), navigate(Action::NextWorkspace)), i18n::text("workspace list", "workspace 列表").into()),
                (format!("{} / {} / {} / {} / left / right", navigate(Action::FocusPaneLeft), navigate(Action::FocusPaneDown), navigate(Action::FocusPaneUp), navigate(Action::FocusPaneRight)), i18n::text("move focus", "移动焦点").into()),
                ("tab / shift+tab".into(), i18n::text("cycle pane", "循环切换 pane").into()),
                ("enter".into(), i18n::text("open workspace", "打开 workspace").into()),
                ("1..9".into(), i18n::text("switch workspace", "切换 workspace").into()),
            ],
        },
        HelpGroup {
            title: i18n::text("workspaces / tabs", "workspaces / tabs"),
            entries: table(map, WORKSPACES),
        },
        HelpGroup {
            title: i18n::text("panes", "panes"),
            entries: table(map, PANES),
        },
    ];
    let commands = command_entries(map);
    if !commands.is_empty() {
        groups.push(HelpGroup {
            title: i18n::text("custom", "自定义"),
            entries: commands,
        });
    }
    groups
}

/// `[[keys.command]]` 的条目：键列取首个绑定，说明取 `description`，
/// 缺少描述时使用上游的通用文案。
fn command_entries(map: &KeyMap) -> Vec<(String, String)> {
    map.commands()
        .iter()
        .filter_map(|binding| {
            let key = binding.label()?;
            let label = binding
                .entry
                .description
                .clone()
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_else(|| i18n::text("custom command", "自定义命令").into());
            Some((key, label))
        })
        .collect()
}

/// 按键列与说明做小写子串匹配，保留有命中的组标题。
pub fn filter(groups: Vec<HelpGroup>, query: &str) -> Vec<HelpGroup> {
    if query.is_empty() {
        return groups;
    }
    let query = query.to_lowercase();
    groups
        .into_iter()
        .filter_map(|group| {
            let entries = group
                .entries
                .into_iter()
                .filter(|(key, label)| {
                    key.to_lowercase().contains(&query) || label.to_lowercase().contains(&query)
                })
                .collect::<Vec<_>>();
            (!entries.is_empty()).then_some(HelpGroup {
                title: group.title,
                entries,
            })
        })
        .collect()
}

/// 按组对齐键列，折行后的说明缩进到同一列。
pub fn layout(map: &KeyMap, query: &str, width: u16) -> HelpLayout {
    let width = usize::from(width.max(1));
    let mut lines = Vec::new();
    for group in filter(groups(map), query) {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        wrap_line(&mut lines, group.title, width, 0);
        let key_width = group.entries.iter().map(|(key, _)| key.width()).max().unwrap_or(0);
        for (key, label) in group.entries {
            let padding = " ".repeat(key_width - key.width() + 2);
            wrap_line(&mut lines, &format!("{key}{padding}{label}"), width, key_width + 2);
        }
    }
    if lines.is_empty() {
        lines.push(i18n::text(" no matching keybinds", " 无匹配的快捷键").into());
    }
    HelpLayout { total_rows: lines.len(), lines }
}

fn wrap_line(lines: &mut Vec<String>, text: &str, width: usize, indent: usize) {
    let mut line = String::new();
    let mut columns = 0;
    for character in text.chars() {
        let cells = character.width().unwrap_or(0);
        if columns > 0 && columns + cells > width {
            lines.push(line);
            columns = indent.min(width.saturating_sub(cells));
            line = " ".repeat(columns);
        }
        line.push(character);
        columns += cells;
    }
    lines.push(line);
}

/// 所有可见分组共用同一列宽，绘制和滚动都使用同一个 Paragraph 折行。
pub fn paragraph(map: &KeyMap, query: &str, theme: &Palette) -> Paragraph<'static> {
    let groups = filter(groups(map), query);
    let base = Style::default().bg(theme.panel_bg);
    let key_style = base.fg(theme.mauve).add_modifier(Modifier::BOLD);
    let heading = base.fg(theme.accent).add_modifier(Modifier::BOLD);
    let key_width = groups.iter().flat_map(|group| &group.entries)
        .map(|(key, _)| key.width()).max().unwrap_or(0);
    let mut lines = Vec::new();
    if groups.is_empty() {
        lines.push(Line::styled(i18n::text(" no matching keybinds", " 无匹配的快捷键"), base.fg(theme.overlay1)));
    }
    for group in groups {
        lines.push(Line::styled(format!(" {}", group.title), heading));
        for (key, label) in group.entries {
            let padding = " ".repeat(key_width - key.width());
            lines.push(Line::from(vec![
                Span::styled(format!(" {key}{padding} "), key_style),
                Span::styled(label, base.fg(theme.text)),
            ]));
        }
        lines.push(Line::default());
    }
    Paragraph::new(lines).wrap(Wrap { trim: false })
}

/// 静态表转成条目。
fn table(map: &KeyMap, rows: &[(Action, &'static str, &'static str)]) -> Vec<(String, String)> {
    rows.iter()
        .map(|&(action, en, zh)| (key_label(map, action), i18n::text(en, zh).to_string()))
        .collect()
}

/// 没有绑定时键列的文案。
fn unset_label() -> String {
    i18n::text("unset", "未设置").to_string()
}

/// 键列文本；按编号切换的动作走 `indexed_label`，其余取首个绑定。
fn key_label(map: &KeyMap, action: Action) -> String {
    if matches!(action, Action::SwitchTab(_) | Action::SwitchWorkspace(_) | Action::FocusAgent(_)) {
        return indexed_label(map, action);
    }
    let labels = map.bindings().get(&action).into_iter().flatten()
        .map(|binding| binding.label()).collect::<Vec<_>>();
    if labels.is_empty() { unset_label() } else { labels.join(" / ") }
}

/// 从 1 起连续 9 个同前缀标签合并成 `前缀+1..9`，否则逐个列出。
fn indexed_label(map: &KeyMap, template: Action) -> String {
    let labels = (1..=9)
        .map(|index| {
            let action = match template {
                Action::SwitchWorkspace(_) => Action::SwitchWorkspace(index),
                Action::SwitchTab(_) => Action::SwitchTab(index),
                Action::FocusAgent(_) => Action::FocusAgent(index),
                _ => unreachable!(),
            };
            map.label_of(action)
        })
        .collect::<Vec<_>>();

    if let Some(first) = labels[0].as_deref()
        && let Some(prefix) = first.strip_suffix('1')
    {
        let merged = labels.iter().enumerate().all(|(offset, label)| {
            let digit = char::from(b'1' + offset as u8);
            label.as_deref().and_then(|label| label.strip_suffix(digit)) == Some(prefix)
        });
        if merged {
            return format!("{prefix}1..9");
        }
    }

    let parts = labels
        .iter()
        .flatten()
        .map(String::as_str)
        .collect::<Vec<_>>();
    if parts.is_empty() {
        unset_label()
    } else {
        parts.join(" / ")
    }
}
