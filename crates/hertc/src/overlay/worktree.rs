//! 三个 worktree 浮层的构造：新建、打开、删除。

use crate::overlay::list::List;
use crate::overlay::overlay::{Overlay, OverlayKind};
use crate::overlay::text_input::TextInput;
use crate::worktree::model::{Source, WorktreeEntry, generated_branch_slug};

/// 新建浮层：分支名输入与 checkout 路径预览。
pub fn open_create(source: &Source, directory: &str) -> Overlay {
    let mut overlay = Overlay::new(OverlayKind::WorktreeCreate);
    overlay.set_source(source.clone());
    overlay.set_directory(directory);
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_micros() as u64).unwrap_or_default();
    overlay.set_input(TextInput::new_prefilled(&generated_branch_slug(seed)));
    overlay
}

/// 打开浮层：已取到的列表。
pub fn open_list(source: &Source, entries: Vec<WorktreeEntry>) -> Overlay {
    let items = entries.iter().map(entry_text).collect();
    let mut overlay = Overlay::new(OverlayKind::WorktreeOpen);
    overlay.set_source(source.clone());
    overlay.set_list(List::new(items), entries);
    overlay
}

/// 删除浮层：目标项的确认与脏提示。
pub fn open_remove(source: &Source, entry: &WorktreeEntry) -> Overlay {
    let mut overlay = Overlay::new(OverlayKind::WorktreeRemove);
    overlay.set_source(source.clone());
    overlay.set_remove(entry.clone());
    overlay.set_remove_blocked(!entry.is_linked);
    overlay
}

/// 列表里一项的显示：分支（或 detached）、路径与状态标记。
fn entry_text(entry: &WorktreeEntry) -> String {
    format!("{} {} {} {}", entry.label(), entry.branch.as_deref().unwrap_or_default(),
        entry.path, entry.status_label())
}
