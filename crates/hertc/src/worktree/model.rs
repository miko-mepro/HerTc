//! worktree 的取值对象与路径规则。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::git::probe::RepoFacts;

/// space 在所属 endpoint 的结构文档里保存的 checkout 归属。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeSpaceMembership {
    /// Git common directory 的规范化绝对路径。
    pub key: String,
    pub label: String,
    pub checkout_path: String,
    pub is_linked_worktree: bool,
    /// core 登记的 machine ID。本 endpoint 自身为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

impl WorktreeSpaceMembership {
    pub fn from_facts(facts: &RepoFacts, machine: Option<String>) -> Self {
        let common_dir = Path::new(&facts.common_dir);
        let label_path = if common_dir.ends_with(".git") {
            common_dir.parent().unwrap_or(common_dir)
        } else {
            common_dir
        };
        let label = label_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&facts.repo_root)
            .to_owned();
        Self {
            key: facts.common_dir.clone(),
            label,
            checkout_path: facts.repo_root.clone(),
            is_linked_worktree: facts.git_dir != facts.common_dir,
            machine,
        }
    }

    pub fn same_checkout(&self, other: &Self) -> bool {
        self.key == other.key
            && self.checkout_path == other.checkout_path
            && self.machine == other.machine
    }

    pub fn group(&self) -> WorktreeGroup {
        WorktreeGroup {
            machine: self.machine.clone(),
            key: self.key.clone(),
        }
    }
}

/// 同一 endpoint 下，位于同一 machine 的仓库。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WorktreeGroup {
    machine: Option<String>,
    key: String,
}

/// 仓库来源：仓库根、仓库名与所在机器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// 与同仓库其他 checkout 共用的归属标识。
    pub repo_key: String,
    /// 仓库根的绝对路径。
    pub repo_root: String,
    /// 仓库目录名，用于拼默认 checkout 路径。
    pub repo_name: String,
    /// core 登记的 machine ID。本 endpoint 自身为 `None`。
    pub machine: Option<String>,
}

/// `git worktree list --porcelain` 中的一个块，字段原样保留。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawEntry {
    /// `worktree` 行给出的 checkout 路径。
    pub path: String,
    /// 目标 machine 上解析出的物理目录，目录不可访问时为空。
    pub checkout_path: Option<String>,
    /// `branch` 行给出的完整 ref；detached 时为 `None`。
    pub branch: Option<String>,
    /// 是否为 bare 仓库。
    pub is_bare: bool,
    /// 是否处于 detached HEAD。
    pub is_detached: bool,
    /// 目录已被手工删除。
    pub is_prunable: bool,
    /// 是否被 locked。
    pub is_locked: bool,
}

/// 列表里的一项，附带它是否已被某个 space 打开。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    /// 列表显示和筛选使用 Git 给出的路径。
    pub path: String,
    /// 取得列表时在目标 machine 上解析出的物理目录。
    pub checkout_path: Option<String>,
    /// 分支短名；detached 时为 `None`。
    pub branch: Option<String>,
    /// 是否为 bare 仓库。
    pub is_bare: bool,
    /// 是否处于 detached HEAD。
    pub is_detached: bool,
    /// 目录已被手工删除。
    pub is_prunable: bool,
    pub is_locked: bool,
    /// 是否为 linked worktree（列表首项是主工作树）。
    pub is_linked: bool,
    /// 已打开它的 space 标识。
    pub open_space: Option<String>,
}

impl WorktreeEntry {
    pub fn label(&self) -> &str {
        self.branch.as_deref().unwrap_or_else(|| {
            self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path)
        })
    }

    pub fn status_label(&self) -> String {
        let mut labels = Vec::new();
        if self.open_space.is_some() { labels.push(crate::i18n::text("open", "已打开")); }
        if !self.is_linked { labels.push(crate::i18n::text("root", "主工作树")); }
        if self.is_detached { labels.push("detached"); }
        if self.is_bare { labels.push("bare"); }
        if self.is_prunable { labels.push(crate::i18n::text("prunable", "可清理")); }
        if self.is_locked { labels.push(crate::i18n::text("locked", "已锁定")); }
        labels.join(" · ")
    }
}

/// 一次创建：仓库根、分支、起点、checkout 路径与显示名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatePlan {
    /// 仓库根的绝对路径；命令以它为 `git -C` 的落点。
    pub repo_root: String,
    /// 分支名。
    pub branch: String,
    /// 新建分支时的起点；`None` 表示从 HEAD 起。
    pub base: Option<String>,
    /// checkout 路径。
    pub path: String,
    /// space 的显示名。
    pub label: String,
    /// 分支已存在：检出它而不是新建。
    pub existing_branch: bool,
}

/// 与 herdr `worktree::generated_branch_slug` 共用的默认分支规则（Apache-2.0）。
pub fn generated_branch_slug(seed: u64) -> String {
    let adjectives = ["brave", "calm", "clear", "green", "lucky", "quiet", "rapid", "silver"];
    let nouns = ["river", "cloud", "field", "forest", "harbor", "meadow", "stone", "valley"];
    let adjective = adjectives[(seed % adjectives.len() as u64) as usize];
    let noun = nouns[(seed / adjectives.len() as u64 % nouns.len() as u64) as usize];
    format!("worktree/{adjective}-{noun}-{:04x}", seed & 0xffff)
}

/// 路径段沿用 herdr `branch_to_path_slug` 的小写 ASCII 与分隔符规则。
pub fn branch_slug(branch: &str) -> String {
    let mut slug = String::new();
    let mut pending_dash = false;
    for ch in branch.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash && !slug.is_empty() {
                slug.push('-');
            }
            pending_dash = false;
            slug.push(ch.to_ascii_lowercase());
        } else {
            pending_dash = true;
        }
    }
    if slug.is_empty() {
        "worktree".to_string()
    } else {
        slug
    }
}

/// 默认 checkout 路径：`<directory>/<repo_name>/<slug>`。
///
/// `directory` 原样保留（含 `~`），展开由目标机器的 shell 完成。
pub fn default_path(directory: &str, repo_name: &str, branch: &str) -> String {
    let directory = directory.trim_end_matches('/');
    format!("{directory}/{repo_name}/{}", branch_slug(branch))
}
