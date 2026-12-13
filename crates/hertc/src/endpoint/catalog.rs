// SPDX-License-Identifier: Apache-2.0
// 登记格式参考 herdr 0.9.5 的 client/endpoint/catalog.rs。

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use hc_proto::endpoint;
use serde::{Deserialize, Serialize};

use crate::config::prefs;

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 64 * 1024;
const MAX_PROFILES: usize = 64;

/// SSH 登记项的持久化标识。格式沿用 herdr 的 `ProfileId`。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(transparent)]
pub struct ProfileId(String);

impl ProfileId {
    /// 从登记数据或启动入口解析标识。
    pub fn parse(value: String) -> Result<Self, String> {
        if value.len() != 32
            || !value
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err("ProfileId 必须为 32 个小写十六进制字符".into());
        }
        Ok(Self(value))
    }

    fn generate() -> io::Result<Self> {
        let mut bytes = [0; 16];
        #[cfg(unix)]
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        #[cfg(windows)]
        getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Self(format!("{:032x}", u128::from_be_bytes(bytes))))
    }
}

impl fmt::Display for ProfileId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// `EndpointCatalog` 中可独立选择的一项。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SavedSshEndpoint {
    pub id: ProfileId,
    pub label: String,
    pub target: String,
    pub session: String,
    pub enabled: bool,
}

impl SavedSshEndpoint {
    fn validate(&self) -> Result<(), String> {
        ProfileId::parse(self.id.0.clone())?;
        let label = self.label.trim();
        if label.is_empty() || label.len() > 128 || self.label.chars().any(char::is_control) {
            return Err("endpoint 标签须为 1 至 128 字节的可见文本".into());
        }
        let authority = self.target.strip_prefix("ssh://").unwrap_or(&self.target);
        if self.target.len() > 1024
            || authority
                .rsplit_once('@')
                .is_some_and(|(user, _)| user.contains(':'))
            || endpoint::remote(&self.target, &self.session).is_err()
        {
            return Err("SSH 目标无效".into());
        }
        validate_session(&self.session)?;
        Ok(())
    }
}

/// 已登记的 endpoint，按登记顺序恢复。
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointCatalog {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected_profile: Option<ProfileId>,
    #[serde(default)]
    ssh: Vec<SavedSshEndpoint>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct EndpointSelection {
    version: u32,
    selected_profile: Option<ProfileId>,
}

impl EndpointCatalog {
    /// 从 hertc 状态目录恢复登记与下次启动所选的 endpoint。
    pub fn load() -> Result<Self, String> {
        let dir = catalog_dir();
        let selection = read_json::<EndpointSelection>(&selection_path(&dir))?;
        let mut catalog = Self::load_profiles(&dir)?;
        if let Some(selection) = selection {
            if selection.version != VERSION {
                return Err("endpoint 选择文件的版本不受支持".into());
            }
            catalog.selected_profile = selection.selected_profile;
        }
        if let Some(id) = &catalog.selected_profile {
            catalog.enabled(id)?;
        }
        Ok(catalog)
    }

    /// SSH 登记项，含停用的项。
    pub fn profiles(&self) -> &[SavedSshEndpoint] {
        &self.ssh
    }

    /// 本次启动所选的 SSH endpoint。空值表示 Local。
    pub fn selected(&self) -> Option<&SavedSshEndpoint> {
        let id = self.selected_profile.as_ref()?;
        self.ssh.iter().find(|profile| &profile.id == id)
    }

    /// 为已可连接的 SSH 目标保存一条登记。显式标签可以重名。
    pub fn add(
        target: String,
        label: Option<String>,
        session: Option<String>,
    ) -> Result<ProfileId, String> {
        let session = validate_session(session.as_deref().unwrap_or("default"))?;
        let default_label = label.is_none();
        let label = label.unwrap_or_else(|| label_for(&target, &session));
        let profile = SavedSshEndpoint {
            id: ProfileId::generate().map_err(|error| format!("无法生成 ProfileId（{error}）"))?,
            label,
            target,
            session,
            enabled: true,
        };
        profile.validate()?;

        let dir = catalog_dir();
        let _lock = lock_catalog(&dir)?;
        let mut catalog = Self::load_profiles(&dir)?;
        if catalog.ssh.len() >= MAX_PROFILES {
            return Err(format!("endpoint 登记上限为 {MAX_PROFILES} 项"));
        }
        if default_label && catalog.ssh.iter().any(|entry| entry.label == profile.label) {
            return Err("同名 endpoint 已登记，请用 --label 指定标签".into());
        }
        if catalog.ssh.iter().any(|entry| entry.id == profile.id) {
            return Err("生成的 ProfileId 重复".into());
        }
        let id = profile.id.clone();
        catalog.ssh.push(profile);
        write_json(&profiles_path(&dir), &catalog)?;
        Ok(id)
    }

    /// 保存以后启动时所用的 endpoint，已经打开的实例各自持有选择。
    pub fn select(id: Option<ProfileId>) -> Result<(), String> {
        let dir = catalog_dir();
        let _lock = lock_catalog(&dir)?;
        let catalog = Self::load_profiles(&dir)?;
        if let Some(id) = &id {
            catalog.enabled(id)?;
        }
        write_json(
            &selection_path(&dir),
            &EndpointSelection {
                version: VERSION,
                selected_profile: id,
            },
        )
    }

    fn enabled(&self, id: &ProfileId) -> Result<&SavedSshEndpoint, String> {
        self.ssh
            .iter()
            .find(|profile| &profile.id == id && profile.enabled)
            .ok_or_else(|| "所选 endpoint 未登记或已停用".into())
    }

    fn load_profiles(dir: &Path) -> Result<Self, String> {
        let catalog = read_json::<Self>(&profiles_path(dir))?.unwrap_or(Self {
            version: VERSION,
            selected_profile: None,
            ssh: Vec::new(),
        });
        if catalog.version != VERSION || catalog.ssh.len() > MAX_PROFILES {
            return Err("endpoint 登记文件的版本或条目数无效".into());
        }
        let mut ids = HashSet::new();
        for profile in &catalog.ssh {
            profile.validate()?;
            if !ids.insert(&profile.id) {
                return Err("endpoint 登记包含重复的 ProfileId".into());
            }
        }
        Ok(catalog)
    }
}

fn validate_session(name: &str) -> Result<String, String> {
    endpoint::session(&endpoint::Env::new(), Some(OsStr::new(name)))
        .map_err(|_| "endpoint 的会话名无效".into())
}

fn label_for(target: &str, session: &str) -> String {
    let url = target
        .strip_prefix("ssh://")
        .map(|url| url.trim_end_matches('/'));
    let authority = url.unwrap_or(target);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match (url, host.strip_prefix('[')) {
        (Some(_), Some(bracketed)) => bracketed.split_once(']').map_or(host, |(ip, _)| ip),
        (Some(_), None) => host.split_once(':').map_or(host, |(host, _)| host),
        (None, _) => host,
    };
    if session == "default" {
        host.to_owned()
    } else {
        format!("{host}/{session}")
    }
}

fn private_file() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    options
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(windows)]
    options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    options
}

fn catalog_dir() -> PathBuf {
    prefs::state_dir().join("client")
}

fn profiles_path(dir: &Path) -> PathBuf {
    dir.join("endpoints.json")
}

fn selection_path(dir: &Path) -> PathBuf {
    dir.join("endpoint-selection.json")
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let file = match private_file().read(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "无法打开 endpoint 状态文件 {}（{error}）",
                path.display()
            ));
        }
    };
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err(format!("endpoint 状态文件 {} 须为普通文件", path.display()));
    }
    let mut data = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|error| format!("无法读取 endpoint 状态文件 {}（{error}）", path.display()))?;
    if data.len() as u64 > MAX_BYTES {
        return Err(format!("endpoint 状态文件 {} 超出大小限制", path.display()));
    }
    serde_json::from_slice(&data).map(Some).map_err(|error| {
        format!(
            "endpoint 状态文件 {} 的格式无效（第 {} 行，第 {} 列）",
            path.display(),
            error.line(),
            error.column()
        )
    })
}

fn lock_catalog(dir: &Path) -> Result<File, String> {
    let lock = (|| -> io::Result<File> {
        fs::create_dir_all(dir)?;
        let file = private_file()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("endpoints.lock"))?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("endpoint 登记锁须为普通文件"));
        }
        file.lock()?;
        Ok(file)
    })();
    lock.map_err(|error| format!("无法锁定 endpoint 登记（{error}）"))
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let data = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    if data.len() as u64 > MAX_BYTES {
        return Err("endpoint 状态超出文件大小限制".into());
    }
    let parent = path.parent().expect("endpoint 状态目录");
    let id = ProfileId::generate().map_err(|error| error.to_string())?;
    let temp = parent.join(format!(".endpoints-{id}.tmp"));
    let save = (|| -> io::Result<()> {
        match path.symlink_metadata() {
            Ok(metadata) if metadata.is_file() => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Ok(_) => return Err(io::Error::other("endpoint 状态文件须为普通文件")),
            Err(error) => return Err(error),
        }
        let mut file = private_file().write(true).create_new(true).open(&temp)?;
        let replace = file.write_all(&data).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = replace.and_then(|()| fs::rename(&temp, path)) {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        File::open(parent)?.sync_all()
    })();
    save.map_err(|error| format!("无法保存 endpoint 状态文件 {}（{error}）", path.display()))
}
