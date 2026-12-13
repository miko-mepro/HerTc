//! 右键菜单：按右键命中的目标给出条目。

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
            ("Rename", Item::RenameSpace),
            ("Close", Item::CloseSpace),
        ],
        Target::GitSpace { linked, close_group, collapsed } => {
            let mut rows = items(Target::Space);
            if linked {
                rows.push(("Delete worktree checkout...", Item::RemoveWorktree));
            } else {
                if close_group {
                    rows[1] = ("Close group", Item::CloseGroup);
                }
                rows.push(("New worktree", Item::NewWorktree));
                rows.push(("Open worktree...", Item::OpenWorktree));
                if let Some(collapsed) = collapsed {
                    rows.push((if collapsed { "Expand" } else { "Collapse" }, Item::ToggleGroup));
                }
            }
            rows
        }
        Target::Tab => vec![
            ("New tab", Item::NewTab),
            ("Rename", Item::RenameTab),
            ("Close", Item::CloseTab),
        ],
        Target::Pane {
            has_label,
            can_swap,
            right_click_passthrough,
        } => {
            let mut out = vec![("Rename pane", Item::RenamePane)];
            if has_label {
                out.push(("Clear pane name", Item::ClearPaneLabel));
            }
            if can_swap {
                out.push(("Swap with focused pane", Item::SwapWithFocusedPane));
            }
            out.extend([
                ("Split right", Item::SplitRight),
                ("Split down", Item::SplitDown),
                ("Zoom", Item::Zoom),
                (
                    if right_click_passthrough {
                        "Use Herdr right-click menu"
                    } else {
                        "Send right-clicks to pane"
                    },
                    Item::ToggleRightClickPassthrough { enabled: !right_click_passthrough },
                ),
                ("Close pane", Item::ClosePane),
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
