//! space 的自动名，移植 herdr app 的命名规则。
//!
//! 规则来源：`herdrsource/herdr/src/workspace/git/discovery.rs:30`
//! 的 `fallback_label_from_cwd`、同文件 `:66` 的 `automatic_workspace_label`，
//! 以及 `herdrsource/herdr/src/workspace.rs:1049` 的 `display_name_from`：
//! 用户命名的 space 保留自定义名，其余 space 取首个 pane 当前所在项目的名字，
//! 即 cwd 在 git 仓库内取仓库根目录名，否则取 cwd 目录名，home 目录为 `~`。

/// 路径末段；空路径或根目录取不到末段时为 `None`。
fn file_name(path: &str) -> Option<&str> {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
}

/// 没有仓库事实时的 space 名：home 目录为 `~`，否则取 cwd 的目录名；
/// 没有 cwd 或取不到名字（根目录）时为 `workspace`。
pub fn fallback_label(cwd: Option<&str>) -> String {
    let Some(cwd) = cwd else {
        return "workspace".to_string();
    };
    let trimmed = cwd.trim_end_matches('/');
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy();
        let home = home.trim_end_matches('/');
        if !home.is_empty() && trimmed == home {
            return "~".to_string();
        }
    }
    match file_name(trimmed) {
        Some(name) => name.to_string(),
        None => "workspace".to_string(),
    }
}

/// cwd 在仓库内时取仓库根目录的名字；取不到根目录名时退回 [`fallback_label`]。
pub fn project_label(repo_root: Option<&str>, cwd: Option<&str>) -> String {
    match repo_root.and_then(file_name) {
        Some(name) => name.to_string(),
        None => fallback_label(cwd),
    }
}
