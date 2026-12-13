//! mtime 轮询热重载：失败时保留上一份有效配置。

use std::path::PathBuf;
use std::time::SystemTime;

use crate::config::{self, Config, Diagnostic};

/// 一次轮询的结果。
#[derive(Debug, Clone)]
pub enum Reload {
    /// 文件未变化。
    Unchanged,
    /// 已应用的新配置。
    Applied(Config, Vec<Diagnostic>),
    /// 重新读取失败；当前配置保持上一份。
    Failed(String),
}

/// 一个配置文件的轮询器。
pub struct Watcher {
    path: PathBuf,
    mtime: Option<SystemTime>,
    config: Config,
}

impl Watcher {
    /// 记录当前 mtime 与配置。
    pub fn new(path: PathBuf, config: Config) -> Self {
        let mtime = mtime_of(&path);
        Self {
            path,
            mtime,
            config,
        }
    }

    /// 当前生效的配置。
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// 比较 mtime；有变化时重新读取并应用或报告失败。
    pub fn poll(&mut self) -> Reload {
        let current = mtime_of(&self.path);
        if current == self.mtime {
            return Reload::Unchanged;
        }
        self.reload_now()
    }

    /// 显式重读：不等 mtime 变化，失败时保留上一份有效配置。
    ///
    /// 图形键的诊断意味着新值不合法：保持上一份生效值，其余键照既有行为。
    pub fn reload_now(&mut self) -> Reload {
        self.mtime = mtime_of(&self.path);
        match config::load(&self.path) {
            Ok((mut config, diagnostics)) => {
                for diagnostic in &diagnostics {
                    match diagnostic.key.as_str() {
                        "ui.graphics" => config.ui.graphics = self.config.ui.graphics,
                        "ui.graphics_cell_px" => {
                            config.ui.graphics_cell_px = self.config.ui.graphics_cell_px;
                        }
                        _ => {}
                    }
                }
                self.config = config.clone();
                Reload::Applied(config, diagnostics)
            }
            Err(error) => Reload::Failed(error.to_string()),
        }
    }
}

fn mtime_of(path: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
}
