//! help 浮层：分组、过滤与布局，内容取自当前键位表。

// 分组与键列取自 herdr 0.9.5 src/input/keybind_help.rs 和 src/client/shell/overlays.rs（Apache-2.0）。
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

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
const GLOBAL: &[(Action, &str)] = &[
    (Action::Help, "keybinds"),
    (Action::Settings, "settings"),
    (Action::Detach, "detach"),
    (Action::ReloadConfig, "reload config"),
    (Action::OpenNotificationTarget, "open notification target"),
];

/// `workspaces / tabs` 组的行，顺序同上游 help，只保留已实现的动作。
const WORKSPACES: &[(Action, &str)] = &[
    (Action::WorkspacePicker, "workspace navigation"),
    (Action::OpenNavigator, "session navigator"),
    (Action::NewWorkspace, "new workspace"),
    (Action::NewWorktree, "new worktree"),
    (Action::OpenWorktree, "open worktree"),
    (Action::RemoveWorktree, "delete worktree checkout"),
    (Action::RenameWorkspace, "rename workspace"),
    (Action::CloseWorkspace, "close workspace"),
    (Action::PreviousWorkspace, "previous workspace"),
    (Action::NextWorkspace, "next workspace"),
    (Action::SwitchWorkspace(1), "switch workspace 1-9"),
    (Action::PreviousAgent, "previous agent"),
    (Action::NextAgent, "next agent"),
    (Action::FocusAgent(1), "focus agent 1-9"),
    (Action::NewTab, "new tab"),
    (Action::RenameTab, "rename tab"),
    (Action::PreviousTab, "previous tab"),
    (Action::NextTab, "next tab"),
    (Action::MoveTabPrevious, "move tab left"),
    (Action::MoveTabNext, "move tab right"),
    (Action::SwitchTab(1), "switch tab 1-9"),
    (Action::CloseTab, "close tab"),
];

/// `panes` 组的行，顺序同上游 help，只保留已实现的动作。
const PANES: &[(Action, &str)] = &[
    (Action::SplitVertical, "split vertical"),
    (Action::SplitHorizontal, "split horizontal"),
    (Action::ClosePane, "close pane"),
    (Action::RenamePane, "rename pane"),
    (Action::EditScrollback, "edit scrollback"),
    (Action::CopyMode, "copy mode"),
    (Action::Zoom, "zoom pane"),
    (Action::EnterResizeMode, "resize mode"),
    (Action::ResizePaneLeft, "resize pane left"),
    (Action::ResizePaneDown, "resize pane down"),
    (Action::ResizePaneUp, "resize pane up"),
    (Action::ResizePaneRight, "resize pane right"),
    (Action::ToggleSidebar, "toggle sidebar"),
    (Action::FocusPaneLeft, "focus pane left"),
    (Action::FocusPaneDown, "focus pane down"),
    (Action::FocusPaneUp, "focus pane up"),
    (Action::FocusPaneRight, "focus pane right"),
    (Action::CyclePaneNext, "cycle pane next"),
    (Action::CyclePanePrevious, "cycle pane previous"),
    (Action::LastPane, "last pane"),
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
    global.push((prefix_keys, "prefix mode".to_string()));
    global.extend(GLOBAL.iter().map(|(action, label)| {
        (key_label(map, *action), (*label).to_string())
    }));

    let navigate = |action| {
        let labels: Vec<_> = map.navigate(action).iter().map(|combo| combo.label()).collect();
        if labels.is_empty() { "unset".to_owned() } else { labels.join(" / ") }
    };
    let mut groups = vec![
        HelpGroup {
            title: "global",
            entries: global,
        },
        HelpGroup {
            title: "navigation",
            entries: vec![
                ("esc".into(), "back".into()),
                (format!("{} / {}", navigate(Action::PreviousWorkspace), navigate(Action::NextWorkspace)), "workspace list".into()),
                (format!("{} / {} / {} / {} / left / right", navigate(Action::FocusPaneLeft), navigate(Action::FocusPaneDown), navigate(Action::FocusPaneUp), navigate(Action::FocusPaneRight)), "move focus".into()),
                ("tab / shift+tab".into(), "cycle pane".into()),
                ("enter".into(), "open workspace".into()),
                ("1..9".into(), "switch workspace".into()),
            ],
        },
        HelpGroup {
            title: "workspaces / tabs",
            entries: table(map, WORKSPACES),
        },
        HelpGroup {
            title: "panes",
            entries: table(map, PANES),
        },
    ];
    let commands = command_entries(map);
    if !commands.is_empty() {
        groups.push(HelpGroup {
            title: "custom",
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
                .unwrap_or_else(|| "custom command".into());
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
        lines.push(" no matching keybinds".into());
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
        lines.push(Line::styled(" no matching keybinds", base.fg(theme.overlay1)));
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
fn table(map: &KeyMap, rows: &[(Action, &'static str)]) -> Vec<(String, String)> {
    rows.iter()
        .map(|(action, label)| (key_label(map, *action), (*label).to_string()))
        .collect()
}

/// 键列文本；按编号切换的动作走 `indexed_label`，其余取首个绑定。
fn key_label(map: &KeyMap, action: Action) -> String {
    if matches!(action, Action::SwitchTab(_) | Action::SwitchWorkspace(_) | Action::FocusAgent(_)) {
        return indexed_label(map, action);
    }
    let labels = map.bindings().get(&action).into_iter().flatten()
        .map(|binding| binding.label()).collect::<Vec<_>>();
    if labels.is_empty() { "unset".into() } else { labels.join(" / ") }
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
        "unset".to_string()
    } else {
        parts.join(" / ")
    }
}
