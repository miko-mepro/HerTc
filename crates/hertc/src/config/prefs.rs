//! TUI 偏好：独立于用户 herdr 配置文件的存储。

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use hc_proto::endpoint::Endpoint;

use serde::Deserialize;

/// TUI 自己的偏好。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Preferences {
    /// 上次的会话名。
    #[serde(default)]
    pub session: Option<String>,
    /// 侧栏是否可见；`None` 表示用户还没改过，启动时取配置初值。
    #[serde(default)]
    pub sidebar_visible: Option<bool>,
    /// 侧栏展开宽度（列）；为空时取配置初值。
    #[serde(default)]
    pub sidebar_width: Option<u16>,
    /// space 区占 sidebar 高度的比例。
    #[serde(default)]
    pub sidebar_section_split: Option<f32>,
    /// 按启动 endpoint 保存手动切换过的 agent 排序。
    #[serde(default)]
    pub agent_panel_sort: BTreeMap<String, super::AgentPanelSort>,
    #[serde(default)]
    pub product_announcements_seen: BTreeSet<String>,
    #[serde(default)]
    pub release_notes_seen: BTreeSet<String>,
}

/// 启动时的侧栏展开态：已保存的开关优先，否则取 `ui.sidebar_start_collapsed` 的反值。
pub fn sidebar_expanded(preferences: &Preferences, ui: &super::Ui) -> bool {
    preferences
        .sidebar_visible
        .unwrap_or(!ui.sidebar_start_collapsed)
}

/// 生效的侧栏宽度：偏好优先，否则用配置初值；两者都夹到上下限之间。
pub fn sidebar_width(preferences: &Preferences, ui: &super::Ui) -> u16 {
    preferences
        .sidebar_width
        .unwrap_or(ui.sidebar_width)
        .clamp(ui.sidebar_min_width, ui.sidebar_max_width)
}

/// 偏好文件路径：`$XDG_STATE_HOME/hertc/preferences.toml`。
pub fn path() -> PathBuf {
    state_dir().join("preferences.toml")
}

/// 本地使用 socket，SSH 使用稳定的 target 与 session。
pub fn endpoint_key(endpoint: &Endpoint) -> String {
    let (kind, parts) = match endpoint {
        Endpoint::Local(local) => (
            "local",
            [local.socket.as_os_str().as_encoded_bytes(), &[][..]],
        ),
        Endpoint::Remote(remote) => (
            "remote",
            [remote.target.as_bytes(), remote.session.as_bytes()],
        ),
    };
    let mut hash = 0xcbf29ce484222325u64;
    for part in parts {
        for byte in (part.len() as u64)
            .to_le_bytes()
            .into_iter()
            .chain(part.iter().copied())
        {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }
    format!("{kind}-{hash:016x}")
}

/// hertc 的状态目录。
pub(crate) fn state_dir() -> PathBuf {
    state_home().join("hertc")
}

/// 改名前的偏好文件路径：`$XDG_STATE_HOME/herdrtui/preferences.toml`。
pub fn legacy_path() -> PathBuf {
    state_home().join("herdrtui").join("preferences.toml")
}

fn state_home() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| {
                    if cfg!(windows) {
                        std::env::var_os("USERPROFILE")
                    } else {
                        None
                    }
                })
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(".local")
                .join("state")
        })
}

/// 读取偏好：`path` 没有文件而改名前的文件有时读旧文件；返回是否走了旧文件。
/// 旧文件的内容由退出时的写回落成 `path`。
pub fn restore() -> (Preferences, bool) {
    let path = path();
    if !path.is_file() {
        let legacy = legacy_path();
        if legacy.is_file() {
            return (load(&legacy), true);
        }
    }
    (load(&path), false)
}

/// 读取偏好；文件不存在或内容无效时返回默认值。
pub fn load(path: &Path) -> Preferences {
    try_load(path).unwrap_or_default()
}

/// 公告需要区分首次启动与已有偏好读取失败，以免重复展示已读内容。
pub(crate) fn try_load(path: &Path) -> std::io::Result<Preferences> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Preferences::default());
        }
        Err(error) => return Err(error),
    };
    file.lock_shared()?;
    read_preferences(&mut file)
}

/// 更新 sidebar 与 session 偏好，同时保留其他实例写入的 endpoint 排序。
pub fn save(path: &Path, preferences: &Preferences) -> std::io::Result<()> {
    update(path, |current| {
        current.session.clone_from(&preferences.session);
        current.sidebar_visible = preferences.sidebar_visible;
        current.sidebar_width = preferences.sidebar_width;
        current.sidebar_section_split = preferences.sidebar_section_split;
    })
}

pub fn save_agent_panel_sort(
    path: &Path,
    endpoint: &str,
    sort: super::AgentPanelSort,
) -> std::io::Result<()> {
    update(path, |current| {
        current.agent_panel_sort.insert(endpoint.to_owned(), sort);
    })
}

pub(crate) fn mark_release_seen(
    path: &Path,
    version: &str,
    id: Option<&str>,
) -> std::io::Result<()> {
    update(path, |current| match id {
        Some(id) => {
            current
                .product_announcements_seen
                .insert(format!("{version}/{id}"));
        }
        None => {
            current.release_notes_seen.insert(version.to_owned());
        }
    })
}

fn read_preferences(file: &mut File) -> std::io::Result<Preferences> {
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    toml::from_str(&text).map_err(|error: toml::de::Error| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, error.message().to_owned())
    })
}

fn update(path: &Path, change: impl FnOnce(&mut Preferences)) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.lock()?;
    let mut preferences = read_preferences(&mut file)?;
    change(&mut preferences);
    let mut text = String::new();
    if let Some(session) = &preferences.session {
        text.push_str(&format!("session = {session:?}\n"));
    }
    if let Some(visible) = preferences.sidebar_visible {
        text.push_str(&format!("sidebar_visible = {visible}\n"));
    }
    if let Some(width) = preferences.sidebar_width {
        text.push_str(&format!("sidebar_width = {width}\n"));
    }
    if let Some(split) = preferences.sidebar_section_split {
        text.push_str(&format!("sidebar_section_split = {split:?}\n"));
    }
    for (key, seen) in [
        (
            "product_announcements_seen",
            &preferences.product_announcements_seen,
        ),
        ("release_notes_seen", &preferences.release_notes_seen),
    ] {
        if !seen.is_empty() {
            let values = serde_json::to_string(seen).map_err(std::io::Error::other)?;
            text.push_str(&format!("{key} = {values}\n"));
        }
    }
    if !preferences.agent_panel_sort.is_empty() {
        text.push_str("\n[agent_panel_sort]\n");
        for (key, sort) in &preferences.agent_panel_sort {
            let key = serde_json::to_string(key).map_err(std::io::Error::other)?;
            let sort = match sort {
                super::AgentPanelSort::Spaces => "spaces",
                super::AgentPanelSort::Priority => "priority",
            };
            text.push_str(&format!("{key} = {sort:?}\n"));
        }
    }
    file.rewind()?;
    file.write_all(text.as_bytes())?;
    file.set_len(text.len() as u64)
}
