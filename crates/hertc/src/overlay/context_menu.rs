//! 右键菜单：按右键命中的目标给出条目。

use crate::i18n;

/// 右键目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// space 行。
    Space,
    /// Git space 的子项与折叠状态，未分组时 collapsed 为空。
    GitSpace { linked: bool, close_group: bool, collapsed: Option<bool> },
    /// tab bar 上的一个 tab。
    Tab,
    /// pane 内容区或边框。
    Pane {
        /// 该 pane 是否有手动标签。
        has_label: bool,
        /// 该 pane 是否有可交换的另一个 pane。
        can_swap: bool,
        /// 该 pane 是否启用无修饰键透传。
        right_click_passthrough: bool,
    },
}

/// 条目要派发的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// 重命名 space。
    RenameSpace,
    /// 关闭 space。
    CloseSpace,
    CloseGroup,
    NewWorktree,
    OpenWorktree,
    RemoveWorktree,
    ToggleGroup,
    /// 新建 tab。
    NewTab,
    /// 重命名 tab。
    RenameTab,
    /// 关闭 tab。
    CloseTab,
    /// 重命名 pane。
    RenamePane,
    /// 清掉 pane 的手动标签。
    ClearPaneLabel,
    /// 与聚焦 pane 交换。
    SwapWithFocusedPane,
    /// 向右分屏。
    SplitRight,
    /// 向下分屏。
    SplitDown,
    /// 切换 zoom。
    Zoom,
    /// 设置 pane 的无修饰键右键透传。
    ToggleRightClickPassthrough { enabled: bool },
    /// 关闭 pane。
    ClosePane,
}

/// 条目与其文案；顺序即绘制顺序。
pub fn items(target: Target) -> Vec<(&'static str, Item)> {
    match target {
        Target::Space => vec![
            (i18n::text("Rename", "重命名"), Item::RenameSpace),
            (i18n::text("Close", "关闭"), Item::CloseSpace),
        ],
        Target::GitSpace { linked, close_group, collapsed } => {
            let mut rows = items(Target::Space);
            if linked {
                rows.push((i18n::text("Delete worktree checkout...", "删除 worktree checkout…"), Item::RemoveWorktree));
            } else {
                if close_group {
                    rows[1] = (i18n::text("Close group", "关闭分组"), Item::CloseGroup);
                }
                rows.push((i18n::text("New worktree", "新建 worktree"), Item::NewWorktree));
                rows.push((i18n::text("Open worktree...", "打开 worktree…"), Item::OpenWorktree));
                if let Some(collapsed) = collapsed {
                    rows.push((
                        if collapsed {
                            i18n::text("Expand", "展开")
                        } else {
                            i18n::text("Collapse", "收起")
                        },
                        Item::ToggleGroup,
                    ));
                }
            }
            rows
        }
        Target::Tab => vec![
            (i18n::text("New tab", "新建 tab"), Item::NewTab),
            (i18n::text("Rename", "重命名"), Item::RenameTab),
            (i18n::text("Close", "关闭"), Item::CloseTab),
        ],
        Target::Pane {
            has_label,
            can_swap,
            right_click_passthrough,
        } => {
            let mut out = vec![(i18n::text("Rename pane", "重命名 pane"), Item::RenamePane)];
            if has_label {
                out.push((i18n::text("Clear pane name", "清除 pane 名称"), Item::ClearPaneLabel));
            }
            if can_swap {
                out.push((i18n::text("Swap with focused pane", "与聚焦 pane 交换"), Item::SwapWithFocusedPane));
            }
            out.extend([
                (i18n::text("Split right", "向右分屏"), Item::SplitRight),
                (i18n::text("Split down", "向下分屏"), Item::SplitDown),
                (i18n::text("Zoom", "Zoom"), Item::Zoom),
                (
                    if right_click_passthrough {
                        i18n::text("Use Herdr right-click menu", "使用 Herdr 右键菜单")
                    } else {
                        i18n::text("Send right-clicks to pane", "把右键发给 pane")
                    },
                    Item::ToggleRightClickPassthrough { enabled: !right_click_passthrough },
                ),
                (i18n::text("Close pane", "关闭 pane"), Item::ClosePane),
            ]);
            out
        }
    }
}

/// 选中项在条目间移动，夹取在首尾。
pub fn moved(highlighted: usize, delta: isize, count: usize) -> usize {
    (highlighted as isize + delta).clamp(0, count.saturating_sub(1) as isize) as usize
}

/// 确认后派发的条目；下标不在条目表内时返回 `None`。
pub fn action(target: Target, index: usize) -> Option<Item> {
    items(target).get(index).map(|(_, item)| *item)
}

/// 绘制用的逐行条目：文案与是否为选中项。
///
/// 选中下标先夹取到条目表范围内，因此条目表非空时恰有一项为选中项。
pub fn rows(target: Target, highlighted: usize) -> Vec<(&'static str, bool)> {
    let all = items(target);
    let last = all.len().saturating_sub(1);
    let selected = highlighted.min(last);
    all.iter()
        .enumerate()
        .map(|(index, (label, _))| (*label, index == selected))
        .collect()
}
