//! target 的路径求值、可用性判定与三档状态共享工具。
//!
//! 具体 target 的差异分派到 `targets/<label>.rs` 并由 [`crate::integration::registry::OPS`]
//! 统一驱动；本模块只保留环境与可用性探测脚本、解析器、路径结构以及版本/JSONC 共享判定。

pub mod antigravity_cli;
pub mod claude;
pub mod codex;
pub mod copilot;
pub mod cursor;
pub mod devin;
pub mod droid;
pub mod grok;
pub mod hermes;
pub mod kilo;
pub mod kimi;
pub mod mastracode;
pub mod omp;
pub mod opencode;
pub mod pi;
pub mod qodercli;
pub mod qwen;

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::integration::assets;
use crate::integration::registry;
use crate::integration::{Status, Target};

/// 一次 `machine.exec` 求值路径与环境变量；输出 NUL 分隔的 `KEY=value`。
pub const ENV_SCRIPT: &str = concat!(
    // file.read/file.write 需要 Windows 路径，不能使用 MSYS 的 /c/...。
    r#"case "$OSTYPE" in msys*) HOME=$(cygpath -am "$HOME") || exit 1 ;; esac; "#,
    "printf 'HOME=%s\\0' \"${HOME-}\";",
    "printf 'CLAUDE_CONFIG_DIR=%s\\0' \"${CLAUDE_CONFIG_DIR-}\";",
    "printf 'CODEX_HOME=%s\\0' \"${CODEX_HOME-}\";",
    "printf 'OPENCODE_CONFIG_DIR=%s\\0' \"${OPENCODE_CONFIG_DIR-}\";",
    "printf 'XDG_CONFIG_HOME=%s\\0' \"${XDG_CONFIG_HOME-}\";",
    "printf 'XDG_STATE_HOME=%s\\0' \"${XDG_STATE_HOME-}\";",
    "printf 'PI_CODING_AGENT_DIR=%s\\0' \"${PI_CODING_AGENT_DIR-}\";",
    "printf 'PI_CONFIG_DIR=%s\\0' \"${PI_CONFIG_DIR-}\";",
    "printf 'KIMI_CODE_HOME=%s\\0' \"${KIMI_CODE_HOME-}\";",
    "printf 'COPILOT_HOME=%s\\0' \"${COPILOT_HOME-}\";",
    "printf 'HERMES_HOME=%s\\0' \"${HERMES_HOME-}\";",
    "printf 'QODER_CONFIG_DIR=%s\\0' \"${QODER_CONFIG_DIR-}\";",
    "printf 'QWEN_HOME=%s\\0' \"${QWEN_HOME-}\";",
    "printf 'CURSOR_CONFIG_DIR=%s\\0' \"${CURSOR_CONFIG_DIR-}\";",
    "printf 'ANTIGRAVITY_CLI_CONFIG_DIR=%s\\0' \"${ANTIGRAVITY_CLI_CONFIG_DIR-}\";",
    "printf 'GROK_CONFIG_DIR=%s\\0' \"${GROK_CONFIG_DIR-}\";",
    "printf 'GROK_HOME=%s\\0' \"${GROK_HOME-}\"",
);

/// 一次 `machine.exec` 求值可用性；输出 NUL 分隔的 `target=0|1`。
pub const AVAILABILITY_SCRIPT: &str = concat!(
    "for pair in ",
    "pi:pi omp:omp claude:claude codex:codex copilot:copilot devin:devin droid:droid ",
    "kimi:kimi opencode:opencode kilo:kilo,kilo-code hermes:hermes qodercli:qodercli ",
    "qwen:qwen cursor:cursor-agent mastracode:mastracode antigravity-cli:agy grok:grok; do ",
    "label=${pair%%:*}; cmds=${pair#*:}; found=0; ",
    "old_ifs=$IFS; IFS=,; ",
    "for cmd in $cmds; do ",
    "if command -v \"$cmd\" >/dev/null 2>&1; then found=1; break; fi; ",
    r#"case "$OSTYPE" in msys*) if command -v "$cmd.cmd" >/dev/null 2>&1; then found=1; break; fi ;; esac; "#,
    "done; IFS=$old_ifs; ",
    "printf '%s=%s\\0' \"$label\" \"$found\"; ",
    "done",
);

/// 本阶段 `AVAILABILITY_SCRIPT` 必报的 target 列表（随组 1–3 逐步扩充至全部 17 项）。
pub const PROBED_TARGETS: &[Target] = &Target::ALL;

/// 路径或可用性求值的解析失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// 目标机器没有给出 `HOME`。
    MissingHome,
    /// 输出不是 UTF-8。
    NonUtf8,
    /// 一项既不是 `KEY=value` 也不是空项。
    Malformed(String),
    /// 缺少脚本应输出的键。
    MissingKey(&'static str),
    /// 可用性取值不是 `0` 或 `1`。
    InvalidValue { key: &'static str, value: String },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::MissingHome => f.write_str("目标机器没有给出 HOME"),
            ParseError::NonUtf8 => f.write_str("目标机器的环境输出不是 UTF-8"),
            ParseError::Malformed(value) => write!(f, "无法解析环境项 {value:?}"),
            ParseError::MissingKey(key) => write!(f, "环境输出缺少 {key}"),
            ParseError::InvalidValue { key, value } => {
                write!(f, "可用性 {key} 的取值 {value:?} 不是 0 或 1")
            }
        }
    }
}

impl std::error::Error for ParseError {}

/// 目标机器上与 integration 相关的一组环境变量；空值按未设置处理。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Environment {
    /// 目标机器的家目录。
    pub home: Option<PathBuf>,
    /// `claude` 的配置目录覆盖。
    pub claude_config_dir: Option<PathBuf>,
    /// `codex` 的配置目录覆盖。
    pub codex_home: Option<PathBuf>,
    /// `opencode` 的配置目录覆盖。
    pub opencode_config_dir: Option<PathBuf>,
    /// XDG 配置父目录。
    pub xdg_config_home: Option<PathBuf>,
    /// XDG state 父目录。
    pub xdg_state_home: Option<PathBuf>,
    /// `pi` 的 agent 目录覆盖。
    pub pi_coding_agent_dir: Option<PathBuf>,
    /// `omp` 的配置目录名覆盖（`PI_CONFIG_DIR`，缺省 `.omp`）。
    pub pi_config_dir: Option<PathBuf>,
    /// `kimi` 的配置目录覆盖（`KIMI_CODE_HOME`）。
    pub kimi_code_home: Option<PathBuf>,
    /// `copilot` 的配置目录覆盖（`COPILOT_HOME`）。
    pub copilot_home: Option<PathBuf>,
    /// `hermes` 的配置目录覆盖（`HERMES_HOME`）。
    pub hermes_home: Option<PathBuf>,
    /// `qodercli` 的配置目录覆盖（`QODER_CONFIG_DIR`）。
    pub qoder_config_dir: Option<PathBuf>,
    /// `qwen` 的配置目录覆盖（`QWEN_HOME`）。
    pub qwen_home: Option<PathBuf>,
    /// `cursor` 的配置目录覆盖（`CURSOR_CONFIG_DIR`）。
    pub cursor_config_dir: Option<PathBuf>,
    /// `antigravity-cli` 的配置目录覆盖（`ANTIGRAVITY_CLI_CONFIG_DIR`）。
    pub antigravity_cli_config_dir: Option<PathBuf>,
    /// `grok` 的配置目录覆盖（`GROK_CONFIG_DIR`，优先于 `GROK_HOME`）。
    pub grok_config_dir: Option<PathBuf>,
    /// `grok` 的家目录覆盖（`GROK_HOME`）。
    pub grok_home: Option<PathBuf>,
}

impl Environment {
    /// 解析 [`ENV_SCRIPT`] 的输出。
    pub fn parse(stdout: &[u8]) -> Result<Self, ParseError> {
        let mut environment = Environment::default();
        for field in stdout.split(|byte| *byte == 0) {
            if field.is_empty() {
                continue;
            }
            let text = std::str::from_utf8(field).map_err(|_| ParseError::NonUtf8)?;
            let (key, value) = text
                .split_once('=')
                .ok_or_else(|| ParseError::Malformed(text.to_owned()))?;
            let slot = match key {
                "HOME" => &mut environment.home,
                "CLAUDE_CONFIG_DIR" => &mut environment.claude_config_dir,
                "CODEX_HOME" => &mut environment.codex_home,
                "OPENCODE_CONFIG_DIR" => &mut environment.opencode_config_dir,
                "XDG_CONFIG_HOME" => &mut environment.xdg_config_home,
                "XDG_STATE_HOME" => &mut environment.xdg_state_home,
                "PI_CODING_AGENT_DIR" => &mut environment.pi_coding_agent_dir,
                "PI_CONFIG_DIR" => &mut environment.pi_config_dir,
                "KIMI_CODE_HOME" => &mut environment.kimi_code_home,
                "COPILOT_HOME" => &mut environment.copilot_home,
                "HERMES_HOME" => &mut environment.hermes_home,
                "QODER_CONFIG_DIR" => &mut environment.qoder_config_dir,
                "QWEN_HOME" => &mut environment.qwen_home,
                "CURSOR_CONFIG_DIR" => &mut environment.cursor_config_dir,
                "ANTIGRAVITY_CLI_CONFIG_DIR" => &mut environment.antigravity_cli_config_dir,
                "GROK_CONFIG_DIR" => &mut environment.grok_config_dir,
                "GROK_HOME" => &mut environment.grok_home,
                _ => continue,
            };
            *slot = (!value.is_empty()).then(|| PathBuf::from(value));
        }
        let home = environment.home.clone();
        for (slot, expand) in [
            (&mut environment.claude_config_dir, true),
            (&mut environment.codex_home, true),
            (&mut environment.opencode_config_dir, false),
            (&mut environment.xdg_config_home, false),
            (&mut environment.xdg_state_home, true),
            (&mut environment.pi_coding_agent_dir, true),
            (&mut environment.pi_config_dir, false),
            (&mut environment.kimi_code_home, true),
            (&mut environment.copilot_home, true),
            (&mut environment.hermes_home, true),
            (&mut environment.qoder_config_dir, true),
            (&mut environment.qwen_home, true),
            (&mut environment.cursor_config_dir, true),
            (&mut environment.antigravity_cli_config_dir, true),
            (&mut environment.grok_config_dir, true),
            (&mut environment.grok_home, true),
        ] {
            if !expand {
                continue;
            }
            if let Some(path) = slot.as_deref() {
                let expanded = expand_tilde(path, home.as_deref())?;
                *slot = Some(expanded);
            }
        }
        Ok(environment)
    }

    /// 取得目标机器的 `HOME`，缺失时返回 [`ParseError::MissingHome`]。
    pub fn require_home(&self) -> Result<&Path, ParseError> {
        self.home.as_deref().ok_or(ParseError::MissingHome)
    }

    /// 全部内置 target 的配置目录与文件绝对路径，行序与 [`Target::ALL`] 一致。
    pub fn paths(&self) -> Result<[TargetPaths; Target::ALL.len()], ParseError> {
        let mut paths = Vec::with_capacity(Target::ALL.len());
        for target in Target::ALL {
            paths.push(self.target_paths(target)?);
        }
        Ok(paths.try_into().expect("all target paths"))
    }

    /// 一个 target 的配置目录与文件绝对路径。
    pub fn target_paths(&self, target: Target) -> Result<TargetPaths, ParseError> {
        (registry::ops(target).resolve_paths)(self)
    }
}

/// 覆盖变量里的 `~` 展开到目标机器的家目录。
pub(crate) fn expand_tilde(path: &Path, home: Option<&Path>) -> Result<PathBuf, ParseError> {
    let Some(raw) = path.to_str() else {
        return Ok(path.to_path_buf());
    };
    if raw == "~" {
        return home.map(Path::to_path_buf).ok_or(ParseError::MissingHome);
    }
    if let Some(rest) = raw
        .strip_prefix("~/")
        .or_else(|| raw.strip_prefix("~\\"))
        .or_else(|| raw.strip_prefix('~'))
    {
        return Ok(home.ok_or(ParseError::MissingHome)?.join(rest));
    }
    Ok(path.to_path_buf())
}

/// 一个 target 在目标机器上的落点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetPaths {
    /// 对应的 target。
    pub target: Target,
    /// 配置目录。
    pub config_dir: PathBuf,
    /// asset 的绝对路径。
    pub asset_path: PathBuf,
    /// 状态判定与配置登记关心的文件。
    pub config_paths: Vec<PathBuf>,
    /// `opencode` 的 tui 配置候选，按查找顺序。
    pub tui_configs: Vec<PathBuf>,
    /// `opencode` 的 cli 配置。
    pub cli_config: Option<PathBuf>,
    /// `opencode` 的 XDG state 目录。
    pub state_dir: Option<PathBuf>,
}

impl TargetPaths {
    /// 构造默认只带 `config_dir` 与 `asset_path` 的落点描述。
    pub fn new(target: Target, config_dir: PathBuf, asset_path: PathBuf) -> Self {
        Self {
            target,
            config_dir,
            asset_path,
            config_paths: Vec::new(),
            tui_configs: Vec::new(),
            cli_config: None,
            state_dir: None,
        }
    }
}

/// 全部内置 target 在目标机器上的可用性。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Availability {
    flags: [bool; Target::ALL.len()],
}

impl Availability {
    /// 构造给定 target 为可用的集合。
    pub fn from_available(targets: &[Target]) -> Self {
        let mut out = Self::default();
        for &target in targets {
            out.set(target, true);
        }
        out
    }

    /// 设置单个 target 的可用性。
    pub fn set(&mut self, target: Target, available: bool) {
        self.flags[target.index()] = available;
    }

    /// 一个 target 的可用性。
    pub fn get(self, target: Target) -> bool {
        self.flags[target.index()]
    }

    /// 解析 [`AVAILABILITY_SCRIPT`] 的输出。
    pub fn parse(stdout: &[u8]) -> Result<Self, ParseError> {
        let mut values: [Option<bool>; Target::ALL.len()] = [None; Target::ALL.len()];
        for field in stdout.split(|byte| *byte == 0) {
            if field.is_empty() {
                continue;
            }
            let text = std::str::from_utf8(field).map_err(|_| ParseError::NonUtf8)?;
            let (key, value) = text
                .split_once('=')
                .ok_or_else(|| ParseError::Malformed(text.to_owned()))?;
            let Some(target) = Target::ALL.into_iter().find(|t| t.label() == key) else {
                return Err(ParseError::Malformed(text.to_owned()));
            };
            let flag = match value {
                "1" => true,
                "0" => false,
                _ => {
                    return Err(ParseError::InvalidValue {
                        key: target.label(),
                        value: value.to_owned(),
                    });
                }
            };
            values[target.index()] = Some(flag);
        }
        for &target in PROBED_TARGETS {
            if values[target.index()].is_none() {
                return Err(ParseError::MissingKey(target.label()));
            }
        }
        let mut availability = Availability::default();
        for target in Target::ALL {
            if let Some(flag) = values[target.index()] {
                availability.set(target, flag);
            }
        }
        Ok(availability)
    }
}

/// 状态判定的输入全文；文件不存在时对应项为 `None`。
#[derive(Debug, Clone, Copy, Default)]
pub struct StatusInput<'a> {
    /// asset 文件全文。
    pub asset: Option<&'a str>,
    /// `opencode` 的 tui 配置全文，按 `tui.jsonc`、`tui.json` 的查找顺序。
    pub tui_configs: &'a [&'a str],
    /// `opencode` 的 cli 配置全文。
    pub cli_config: Option<&'a str>,
    /// 按 `TargetPaths::config_paths` 顺序对应的配置文件全文。
    pub configs: &'a [Option<&'a str>],
}

/// 三档状态：按注册表分派到对应 target 的状态判定函数。
pub fn status(target: Target, input: StatusInput<'_>) -> Status {
    (registry::ops(target).status)(input)
}

/// 仅依据 asset 文件头的版本号判定三档状态。
pub fn version_status(asset: Option<&str>, expected_version: u32) -> Status {
    let Some(content) = asset else {
        return Status::NotInstalled;
    };
    if parse_version(content) != Some(expected_version) {
        return Status::Outdated;
    }
    Status::Current
}

/// 文件头里的 integration 版本。
pub fn parse_version(content: &str) -> Option<u32> {
    content.lines().find_map(|line| {
        let line = line
            .trim()
            .trim_start_matches('/')
            .trim_start_matches('#')
            .trim();
        line.strip_prefix(assets::INTEGRATION_VERSION_MARKER)?
            .trim()
            .parse()
            .ok()
    })
}

/// 文件头里的 integration 标识。
pub fn parse_id(content: &str) -> Option<&str> {
    content.lines().find_map(|line| {
        let line = line
            .trim()
            .trim_start_matches('/')
            .trim_start_matches('#')
            .trim();
        line.strip_prefix(assets::INTEGRATION_ID_MARKER)
            .map(str::trim)
    })
}

/// `opencode` 的 tui 配置候选里必须有一个指向插件；cli 配置存在时也必须指向插件。
pub fn opencode_config_is_valid(tui_configs: &[&str], cli: Option<&str>) -> bool {
    opencode::config_is_valid(tui_configs, cli)
}

pub(crate) fn json_array_has(text: &str, key: &str, spec: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(&strip_jsonc(text)) else {
        return false;
    };
    value
        .get(key)
        .and_then(Value::as_array)
        .is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| plugin_entry_matches(entry, spec))
        })
}

fn plugin_entry_matches(entry: &Value, spec: &str) -> bool {
    entry.as_str() == Some(spec)
        || entry.get("package").and_then(Value::as_str) == Some(spec)
        || entry
            .as_array()
            .and_then(|tuple| tuple.first())
            .and_then(Value::as_str)
            == Some(spec)
}

/// 去掉 JSONC 的注释与尾逗号，保留字符串内容。
pub(crate) fn strip_jsonc(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;
    while index < chars.len() {
        let current = chars[index];
        if in_string {
            out.push(current);
            if escaped {
                escaped = false;
            } else if current == '\\' {
                escaped = true;
            } else if current == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if current == '"' {
            in_string = true;
            out.push(current);
            index += 1;
            continue;
        }
        if current == '/' && chars.get(index + 1) == Some(&'/') {
            index += 2;
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        if current == '/' && chars.get(index + 1) == Some(&'*') {
            index += 2;
            while index + 1 < chars.len() && !(chars[index] == '*' && chars[index + 1] == '/') {
                index += 1;
            }
            index = (index + 2).min(chars.len());
            continue;
        }
        if current == ',' {
            let next = skip_jsonc_space(&chars, index + 1);
            if matches!(chars.get(next), Some(&']') | Some(&'}')) {
                index += 1;
                continue;
            }
        }
        out.push(current);
        index += 1;
    }
    out
}

fn skip_jsonc_space(chars: &[char], mut index: usize) -> usize {
    loop {
        while index < chars.len() && chars[index].is_whitespace() {
            index += 1;
        }
        if chars.get(index) == Some(&'/') && chars.get(index + 1) == Some(&'/') {
            index += 2;
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        if chars.get(index) == Some(&'/') && chars.get(index + 1) == Some(&'*') {
            index += 2;
            while index + 1 < chars.len() && !(chars[index] == '*' && chars[index + 1] == '/') {
                index += 1;
            }
            index = (index + 2).min(chars.len());
            continue;
        }
        return index;
    }
}
