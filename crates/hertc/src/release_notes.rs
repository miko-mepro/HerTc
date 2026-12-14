//! hertc 的发行数据。文件格式沿用 herdr 0.9.5 的 release_notes.rs 和
//! product_announcements.rs（Apache-2.0）。发行方维护正文，TUI 只写自己的已读偏好。

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::config::prefs;

use crate::update::{self, CURRENT};

#[derive(Debug, PartialEq, Eq)]
pub enum ReleaseContent {
    ProductAnnouncement {
        version: String,
        id: String,
        title: String,
        body: String,
    },
    ReleaseNotes {
        version: String,
        body: String,
        preview: bool,
        update_install_command: Option<String>,
    },
}

impl ReleaseContent {
    pub fn body(&self) -> &str {
        match self {
            Self::ProductAnnouncement { body, .. } | Self::ReleaseNotes { body, .. } => body,
        }
    }

    pub fn mark_seen(&self) -> io::Result<()> {
        match self {
            Self::ProductAnnouncement { version, id, .. } => {
                prefs::mark_release_seen(&prefs::path(), version, Some(id))
            }
            Self::ReleaseNotes {
                version,
                preview: false,
                ..
            } if version.strip_prefix('v').unwrap_or(version) == update::current_label() => {
                prefs::mark_release_seen(
                    &prefs::path(),
                    version.strip_prefix('v').unwrap_or(version),
                    None,
                )
            }
            Self::ReleaseNotes { .. } => Ok(()),
        }
    }
}

#[derive(Default, PartialEq, Eq)]
pub struct ReleaseData {
    pub announcement: Option<Arc<ReleaseContent>>,
    pub notes: Option<Arc<ReleaseContent>>,
    pub update_available: bool,
}

#[derive(Deserialize)]
struct StoredReleaseNotes {
    version: String,
    #[serde(default)]
    revision: u32,
    #[serde(default)]
    body: String,
    update_install_command: Option<String>,
}

#[derive(Deserialize)]
struct StoredProductAnnouncement {
    version: String,
    id: String,
    title: Option<String>,
    body: String,
}

#[derive(Deserialize)]
struct AnnouncementStore {
    latest: Option<StoredProductAnnouncement>,
    #[serde(default)]
    seen: BTreeSet<String>,
}

fn normalize_body(value: &str) -> String {
    let lines = value
        .lines()
        .map(|line| {
            line.trim_end()
                .chars()
                .filter(|&c| c == '\t' || !c.is_control())
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    lines.join("\n").trim().to_owned()
}

fn one_line(value: &str) -> String {
    value.trim().chars().filter(|c| !c.is_control()).collect()
}

type FileContents = Result<Option<Vec<u8>>, String>;

fn file_contents(path: &Path) -> FileContents {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn decode<T: DeserializeOwned>(
    path: &Path,
    contents: &FileContents,
    errors: &mut Vec<String>,
) -> Option<T> {
    let result = match contents {
        Ok(Some(bytes)) => serde_json::from_slice(bytes).map_err(|error| error.to_string()),
        Ok(None) => return None,
        Err(error) => Err(error.clone()),
    };
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            errors.push(format!("读取 {} 失败（{error}）", path.display()));
            None
        }
    }
}

/// 启动和配置轮询时读取已安装版本的说明、公告和更新预览。
pub struct ReleaseFiles {
    paths: [PathBuf; 4],
    contents: Option<[FileContents; 3]>,
    seen: Result<BTreeSet<String>, String>,
}

impl ReleaseFiles {
    pub fn new() -> Self {
        let dir = prefs::state_dir();
        Self {
            paths: [
                dir.join("release-notes.json"),
                dir.join("product-announcements.json"),
                prefs::path(),
                dir.join("update.json"),
            ],
            contents: None,
            seen: Ok(BTreeSet::new()),
        }
    }

    pub fn poll(&mut self) -> Option<(ReleaseData, Vec<String>)> {
        let [notes, announcements, preferences, cache] = &self.paths;
        let contents = [
            file_contents(notes),
            file_contents(announcements),
            file_contents(cache),
        ];
        let seen = if matches!(contents[1], Ok(Some(_))) {
            prefs::try_load(preferences)
                .map(|prefs| prefs.product_announcements_seen)
                .map_err(|error| error.to_string())
        } else {
            Ok(BTreeSet::new())
        };
        if self.contents.as_ref() == Some(&contents) && self.seen == seen {
            return None;
        }
        self.seen = seen;
        let [notes_bytes, announcement_bytes, update_bytes] = self.contents.insert(contents);
        let mut data = ReleaseData::default();
        let mut errors = Vec::new();
        let installed = decode::<StoredReleaseNotes>(notes, notes_bytes, &mut errors);
        let preview = decode::<StoredReleaseNotes>(cache, update_bytes, &mut errors)
            .filter(|m| update::compare(&m.version, m.revision).is_some_and(|o| o.is_gt()));
        if let Some(stored) = preview.or(installed) {
            let raw = stored.version.trim();
            data.update_available =
                update::compare(raw, stored.revision).is_some_and(|o| o.is_gt());
            let version = update::label(raw, stored.revision);
            let body = normalize_body(&stored.body);
            if !version.is_empty() && !version.chars().any(char::is_control) && !body.is_empty() {
                data.notes = Some(Arc::new(ReleaseContent::ReleaseNotes {
                    version,
                    body,
                    preview: data.update_available,
                    update_install_command: stored
                        .update_install_command
                        .map(|s| one_line(&s))
                        .filter(|s| !s.is_empty()),
                }));
            }
        }
        if let Some(store) =
            decode::<AnnouncementStore>(announcements, announcement_bytes, &mut errors)
            && let Some(stored) = store.latest.filter(|a| a.version == CURRENT)
        {
            let id = stored.id.trim();
            let key = format!("{CURRENT}/{id}");
            let body = normalize_body(&stored.body);
            if !id.is_empty()
                && !id.chars().any(char::is_control)
                && !body.is_empty()
                && !store.seen.contains(&key)
            {
                match &self.seen {
                    Ok(seen) if !seen.contains(&key) => {
                        data.announcement = Some(Arc::new(ReleaseContent::ProductAnnouncement {
                            version: stored.version,
                            id: id.to_owned(),
                            body,
                            title: stored
                                .title
                                .map(|s| one_line(&s))
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| "announcement".into()),
                        }));
                    }
                    Ok(_) => {}
                    Err(error) => {
                        errors.push(format!("读取 {} 失败（{error}）", preferences.display()))
                    }
                }
            }
        }
        Some((data, errors))
    }
}
