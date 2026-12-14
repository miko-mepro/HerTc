//! hertc 更新。自动检查只读发行清单，安装由显式命令触发。
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::process::Command;

use crate::config::prefs;

pub(crate) const CURRENT: &str = env!("CARGO_PKG_VERSION");

const REVISION: u32 = include!("revision.rs");
const ROOT: &str = "https://raw.githubusercontent.com/miko-mepro/HerTc/";
const INTERVAL: Duration = Duration::from_secs(86400);
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub enum Mode {
    Check,
    Install,
    Force,
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    revision: u32,
    notes: String,
    announcement: Option<Value>,
    core_min_version: String,
    assets: BTreeMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    url: String,
    sha256: String,
}

fn version_parts(label: &str) -> Option<[u32; 3]> {
    let mut parts = label.strip_prefix('v').unwrap_or(label).split('.');
    let version = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(version)
}

pub(crate) fn label(version: &str, revision: u32) -> String {
    match revision {
        0 => version.to_owned(),
        1 => format!("{version} (fix)"),
        n => format!("{version} (fix {n})"),
    }
}

pub fn current_label() -> String {
    label(CURRENT, REVISION)
}

pub(crate) fn compare(version: &str, revision: u32) -> Option<std::cmp::Ordering> {
    Some((version_parts(version)?, revision).cmp(&(version_parts(CURRENT)?, REVISION)))
}

fn curl(url: &str, seconds: &str, limit: &str, progress: bool) -> Command {
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    cmd.args([
        "-q",
        if progress && io::stderr().is_terminal() {
            "-f#"
        } else {
            "-fsS"
        },
        "--proto",
        "=https",
        "--connect-timeout",
        "5",
        "--max-time",
        seconds,
        "--max-filesize",
        limit,
        "--",
        url,
    ])
    .stdin(Stdio::null())
    .kill_on_drop(true);
    cmd
}

async fn fetch() -> Result<Manifest> {
    let url = format!("{ROOT}public/distribution/latest.json");
    let out = curl(&url, "12", "1048576", false)
        .output()
        .await
        .map_err(|e| format!("无法运行 curl：{e}"))?;
    if !out.status.success() {
        return Err(format!(
            "读取发行清单失败：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    let manifest: Manifest = serde_json::from_slice(&out.stdout)?;
    if manifest.notes.trim().is_empty()
        || version_parts(&manifest.version).is_none()
        || version_parts(&manifest.core_min_version).is_none()
    {
        return Err("发行清单的版本或更新说明无效".into());
    }
    asset(&manifest)?;
    Ok(manifest)
}

// 临时文件和目标在同一目录，读者只会看到完整文件。
struct Pending(PathBuf);

impl Pending {
    fn create(path: &Path) -> io::Result<(Self, File)> {
        let tmp = path.with_added_extension(format!("{}.tmp", std::process::id()));
        let file = File::create_new(&tmp)?;
        Ok((Self(tmp), file))
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn save(path: &Path, value: Value) -> Result<()> {
    let (tmp, mut file) = Pending::create(path)?;
    serde_json::to_writer(&mut file, &value)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp.0, path)?;
    Ok(())
}

fn notes(m: &Manifest) -> Value {
    json!({"version":m.version, "revision":m.revision, "body":m.notes,
        "update_install_command":"hertc update"})
}

fn cache(m: &Manifest) -> Result<()> {
    let dir = prefs::state_dir();
    fs::create_dir_all(&dir)?;
    save(&dir.join("update.json"), notes(m))
}

// 在网络请求之前记录尝试时间，离线时多个 TUI 也只会发起一次检查。
fn claim_check() -> Result<bool> {
    let dir = prefs::state_dir();
    fs::create_dir_all(&dir)?;
    let mut stamp = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("update-check"))?;
    stamp.try_lock()?;
    let meta = stamp.metadata()?;
    if meta.len() > 0
        && SystemTime::now()
            .duration_since(meta.modified()?)
            .is_ok_and(|age| age < INTERVAL)
    {
        return Ok(false);
    }
    stamp.write_all(b"1")?;
    Ok(true)
}

pub async fn background() {
    tokio::time::sleep(Duration::from_secs(2)).await;
    if matches!(claim_check(), Ok(true))
        && let Ok(manifest) = fetch().await
    {
        // 自动检查失败时保留上次成功的结果，手动命令会显示错误。
        let _ = cache(&manifest);
    }
}

fn asset(m: &Manifest) -> Result<&Asset> {
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let a = m
        .assets
        .get(&platform)
        .ok_or_else(|| format!("没有 {platform} 的安装文件"))?;
    let suffix = format!(
        "/distribution/hertc-{platform}{}",
        std::env::consts::EXE_SUFFIX
    );
    let commit = a
        .url
        .strip_prefix(ROOT)
        .and_then(|s| s.strip_suffix(&suffix))
        .unwrap_or("");
    if commit.len() != 40
        || !commit.bytes().all(|b| b.is_ascii_hexdigit())
        || a.sha256.len() != 64
        || !a.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("发行清单中的下载地址或 SHA-256 无效".into());
    }
    Ok(a)
}

async fn verify(path: &Path, expected: &str) -> Result<()> {
    #[cfg(windows)]
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-FileHash -LiteralPath $env:HERTC_FILE -Algorithm SHA256).Hash",
        ])
        .env("HERTC_FILE", path)
        .output()
        .await?;
    #[cfg(unix)]
    let output = {
        let mut result = None;
        for (program, args) in [
            ("sha256sum", &[][..]),
            ("shasum", &["-a", "256"][..]),
            ("openssl", &["dgst", "-sha256", "-r"][..]),
        ] {
            match Command::new(program)
                .args(args)
                .stdin(File::open(path)?)
                .output()
                .await
            {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                other => {
                    result = Some(other?);
                    break;
                }
            }
        }
        result.ok_or("需要 sha256sum、shasum 或 openssl")?
    };
    if !output.status.success()
        || !String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case(expected))
    {
        return Err("SHA-256 校验失败，已保留原程序".into());
    }
    Ok(())
}

#[cfg(unix)]
fn replace(tmp: &Path, exe: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(
        tmp,
        fs::Permissions::from_mode(fs::metadata(exe)?.permissions().mode() & 0o777),
    )?;
    fs::rename(tmp, exe)
}

#[cfg(windows)]
fn replace(tmp: &Path, exe: &Path) -> io::Result<()> {
    // Windows 允许重命名正在运行的映像。下一次更新前清理上一份备份。
    let old = exe.with_added_extension("hertc-update.previous");
    if old.try_exists()? {
        fs::remove_file(&old)?;
    }
    fs::rename(exe, &old)?;
    if let Err(error) = fs::rename(tmp, exe) {
        fs::rename(&old, exe)
            .map_err(|e| io::Error::other(format!("{error}，恢复 {} 失败：{e}", old.display())))?;
        return Err(error);
    }
    Ok(())
}

async fn install(m: &Manifest) -> Result<()> {
    let a = asset(m)?;
    let hc = Command::new("hc")
        .arg("--version")
        .output()
        .await
        .map_err(|e| format!("无法检查 hc 版本：{e}"))?;
    let installed = String::from_utf8_lossy(&hc.stdout)
        .split_whitespace()
        .find_map(version_parts);
    if !hc.status.success() || installed < version_parts(&m.core_min_version) {
        return Err(format!(
            "需要 hc {} 或更高版本，请先运行 hc update",
            m.core_min_version
        )
        .into());
    }
    let exe = std::env::current_exe()?.canonicalize()?;
    let (tmp, file) = Pending::create(&exe)?;
    println!("正在下载 hertc {}…", label(&m.version, m.revision));
    let status = curl(&a.url, "300", "268435456", true)
        .stdout(file.try_clone()?)
        .status()
        .await?;
    if !status.success() {
        return Err(format!("下载失败，curl {status}").into());
    }
    file.sync_all()?;
    drop(file);
    verify(&tmp.0, &a.sha256).await?;
    replace(&tmp.0, &exe)?;
    Ok(())
}

fn save_installed(m: &Manifest) -> Result<()> {
    let dir = prefs::state_dir();
    fs::create_dir_all(&dir)?;
    save(&dir.join("release-notes.json"), notes(m))?;
    let path = dir.join("product-announcements.json");
    let seen = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)?["seen"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    save(&path, json!({"latest":m.announcement, "seen":seen}))
}

pub async fn run(mode: Mode) -> Result<()> {
    println!("正在检查更新…");
    let m = fetch().await?;
    let order = compare(&m.version, m.revision).ok_or("版本无效")?;
    println!(
        "当前版本 {}\n最新版本 {}",
        current_label(),
        label(&m.version, m.revision)
    );
    if let Err(e) = cache(&m) {
        eprintln!("无法保存更新检查结果：{e}");
    }
    if order.is_lt() {
        println!("当前版本高于公开版本，已跳过降级。");
    } else if order.is_eq() && !matches!(mode, Mode::Force) {
        println!("hertc 已是最新版本。");
    } else if matches!(mode, Mode::Check) {
        println!("可运行 hertc update 安装更新。");
    } else {
        install(&m).await?;
        println!("SHA-256 校验通过，更新成功。请重新启动 hertc。");
        if let Err(e) = save_installed(&m) {
            eprintln!("程序已更新，保存更新说明失败：{e}");
        }
    }
    Ok(())
}
