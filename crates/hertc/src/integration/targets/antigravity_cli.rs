//! `antigravity-cli` integration：`hooks.json` 的 `"herdr"` 块（`PreInvocation`），只报 OSC 7577 会话恢复。

use std::sync::OnceLock;

use serde_json::{json, Value};

use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;

use crate::integration::config::{self, ConfigError, InstallError};
use crate::integration::hook::{self, HookGuard, HookSpec, ResumeArg};
use crate::integration::registry::{BoxFuture, HookEvent, TargetOps};
use crate::integration::targets::{self, Environment, ParseError, StatusInput, TargetPaths};
use crate::integration::{Status, Target};

pub const VERSION: u32 = 1;
pub const RELATIVE_PATH: &str = "hooks/herdr-agent-state.sh";

/// `hooks.json` 顶层归属本 integration 的块名（上游 `ANTIGRAVITY_CLI_HOOK_BLOCK_NAME`）。
pub const HOOK_BLOCK_NAME: &str = "herdr";

/// handler 超时秒数（上游 `ANTIGRAVITY_CLI_HOOK_TIMEOUT_SEC`）。
pub const HOOK_TIMEOUT_SEC: u64 = 10;

pub const HOOK_SPEC: HookSpec = HookSpec {
    id: "antigravity-cli",
    version: VERSION,
    session_field: &["conversationId"],
    resume_argv: &[
        ResumeArg::Literal("agy"),
        ResumeArg::Literal("--conversation"),
        ResumeArg::Session,
    ],
    state_events: &[],
    guards: &[HookGuard::TtyOutputAndEmptyJson],
};

const EVENTS: &[HookEvent] = &[HookEvent {
    event: "PreInvocation",
    action: "session",
    matcher: None,
}];

static CONTENT: OnceLock<String> = OnceLock::new();

pub fn content() -> &'static str {
    CONTENT.get_or_init(|| HOOK_SPEC.render()).as_str()
}

pub fn resolve_paths(env: &Environment) -> Result<TargetPaths, ParseError> {
    let home = env.require_home()?;
    let config_dir = env
        .antigravity_cli_config_dir
        .clone()
        .unwrap_or_else(|| home.join(".gemini").join("config"));
    let mut paths = TargetPaths::new(
        Target::AntigravityCli,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    );
    paths.config_paths = vec![config_dir.join("hooks.json")];
    Ok(paths)
}

pub fn events() -> &'static [HookEvent] {
    EVENTS
}

/// 构造 `hooks.json` 中 `"herdr"` 块的完整 JSON 值（扁平 handler 列表，不用 `matcher`/`hooks` 包装）。
fn herdr_block_value(command: &str) -> Value {
    json!({
        "PreInvocation": [
            {
                "type": "command",
                "command": command,
                "timeout": HOOK_TIMEOUT_SEC,
            }
        ]
    })
}

struct TopMember {
    key: String,
    key_span: (usize, usize),
    value_span: (usize, usize),
}

struct TopScanner<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> TopScanner<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while let Some(&byte) = self.bytes.get(self.pos) {
            if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_string(&mut self) -> Result<(usize, usize), ConfigError> {
        let start = self.pos;
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(ConfigError::Parse(format!(
                "第 {} 字节附近：应为字符串",
                self.pos
            )));
        }
        self.pos += 1;
        while let Some(&byte) = self.bytes.get(self.pos) {
            match byte {
                b'\\' => self.pos += 2,
                b'"' => {
                    self.pos += 1;
                    return Ok((start, self.pos));
                }
                _ => self.pos += 1,
            }
        }
        Err(ConfigError::Parse(format!(
            "第 {} 字节附近：字符串未结束",
            self.pos
        )))
    }

    fn skip_value(&mut self) -> Result<(usize, usize), ConfigError> {
        self.skip_ws();
        let start = self.pos;
        match self.bytes.get(self.pos) {
            Some(b'"') => self.parse_string(),
            Some(b'{' | b'[') => {
                let mut depth = 0usize;
                while let Some(&byte) = self.bytes.get(self.pos) {
                    match byte {
                        b'"' => {
                            self.parse_string()?;
                        }
                        b'{' | b'[' => {
                            depth += 1;
                            self.pos += 1;
                        }
                        b'}' | b']' => {
                            depth -= 1;
                            self.pos += 1;
                            if depth == 0 {
                                return Ok((start, self.pos));
                            }
                        }
                        _ => self.pos += 1,
                    }
                }
                Err(ConfigError::Parse(format!(
                    "第 {} 字节附近：复合值未结束",
                    self.pos
                )))
            }
            Some(_) => {
                while let Some(&byte) = self.bytes.get(self.pos) {
                    if matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b',' | b'}' | b']') {
                        break;
                    }
                    self.pos += 1;
                }
                Ok((start, self.pos))
            }
            None => Err(ConfigError::Parse(format!(
                "第 {} 字节附近：意外的文件结尾",
                self.pos
            ))),
        }
    }

    fn scan_object(&mut self) -> Result<(usize, Vec<TopMember>), ConfigError> {
        self.skip_ws();
        if self.bytes.get(self.pos) != Some(&b'{') {
            return Err(ConfigError::Shape("配置根必须是 JSON 对象".into()));
        }
        let open_brace = self.pos;
        self.pos += 1;
        let mut members = Vec::new();
        loop {
            self.skip_ws();
            if self.bytes.get(self.pos) == Some(&b'}') {
                self.pos += 1;
                break;
            }
            let key_span = self.parse_string()?;
            let key: String = serde_json::from_str(&self.text[key_span.0..key_span.1])
                .map_err(|error| ConfigError::Parse(error.to_string()))?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(ConfigError::Parse(format!(
                    "第 {} 字节附近：键后应为冒号",
                    self.pos
                )));
            }
            self.pos += 1;
            let value_span = self.skip_value()?;
            members.push(TopMember {
                key,
                key_span,
                value_span,
            });
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => {
                    return Err(ConfigError::Parse(format!(
                        "第 {} 字节附近：对象成员之间应为逗号",
                        self.pos
                    )));
                }
            }
        }
        Ok((open_brace, members))
    }
}

/// `antigravity-cli` 的 `hooks.json`：写入或更新 `"herdr"` 块，块外其它条目逐字保留。
pub fn install_hooks(content: &str, command: &str) -> Result<String, ConfigError> {
    let parsed: Value =
        serde_json::from_str(content).map_err(|error| ConfigError::Parse(error.to_string()))?;
    let object = parsed
        .as_object()
        .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;
    let desired = herdr_block_value(command);
    let (open_brace, members) = TopScanner::new(content).scan_object()?;

    if let Some(existing) = members.iter().find(|member| member.key == HOOK_BLOCK_NAME) {
        if object.get(HOOK_BLOCK_NAME) == Some(&desired) {
            return Ok(content.to_string());
        }
        let replacement = desired.to_string();
        return Ok(format!(
            "{}{}{}",
            &content[..existing.value_span.0],
            replacement,
            &content[existing.value_span.1..]
        ));
    }

    let property = format!("\"{HOOK_BLOCK_NAME}\":{desired}");
    let (at, lead) = match members.last() {
        Some(member) => (member.value_span.1, ","),
        None => (open_brace + 1, ""),
    };
    let mut result = String::with_capacity(content.len() + property.len() + 1);
    result.push_str(&content[..at]);
    result.push_str(lead);
    result.push_str(&property);
    result.push_str(&content[at..]);
    Ok(result)
}

/// `antigravity-cli` 撤销：只删除 `"herdr"` 块，其余命名 hook 块逐字保留。
pub fn uninstall_hooks(content: &str) -> Result<String, ConfigError> {
    let mut current = content.to_string();
    loop {
        let parsed: Value = serde_json::from_str(&current)
            .map_err(|error| ConfigError::Parse(error.to_string()))?;
        if !parsed.is_object() {
            return Err(ConfigError::Shape("配置根必须是 JSON 对象".into()));
        }
        let (_, members) = TopScanner::new(&current).scan_object()?;
        let Some(index) = members
            .iter()
            .position(|member| member.key == HOOK_BLOCK_NAME)
        else {
            return Ok(current);
        };
        let (start, end) = if index > 0 {
            (
                members[index - 1].value_span.1,
                members[index].value_span.1,
            )
        } else if members.len() > 1 {
            (members[0].key_span.0, members[1].key_span.0)
        } else {
            (members[0].key_span.0, members[0].value_span.1)
        };
        current = format!("{}{}", &current[..start], &current[end..]);
    }
}

/// 校验 `hooks.json` 中的 `"herdr"` 块是否与当前命令一致（忽略格式与键序）。
pub fn hooks_is_valid(content: &str, command: &str) -> bool {
    let Ok(parsed) = serde_json::from_str::<Value>(content) else {
        return false;
    };
    parsed
        .as_object()
        .and_then(|object| object.get(HOOK_BLOCK_NAME))
        .is_some_and(|block| block == &herdr_block_value(command))
}

pub fn install<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let command = hook::direct_command(&paths.asset_path, "session");
        let hooks_path = config::config_path(paths, 0)?;
        let existing = config::read_optional(file, &hooks_path, on)
            .await?
            .unwrap_or_else(|| "{}\n".to_string());
        let updated = install_hooks(&existing, &command)
            .map_err(|reason| config::config_error(&hooks_path, reason))?;

        config::write_text(file, &paths.asset_path, content(), on).await?;
        config::chmod_executable(terminals, &paths.asset_path, on).await?;
        if updated != existing {
            config::write_text(file, &hooks_path, &updated, on).await?;
        }
        Ok(())
    })
}

pub fn uninstall<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let hooks_path = config::config_path(paths, 0)?;
        if let Some(existing) = config::read_optional(file, &hooks_path, on).await? {
            let updated = uninstall_hooks(&existing)
                .map_err(|reason| config::config_error(&hooks_path, reason))?;
            if updated != existing {
                config::write_text(file, &hooks_path, &updated, on).await?;
            }
        }
        config::remove_file(terminals, &paths.asset_path, on).await?;
        Ok(())
    })
}

pub fn status(input: StatusInput<'_>) -> Status {
    targets::version_status(input.asset, VERSION)
}

pub const OPS: TargetOps = TargetOps {
    target: Target::AntigravityCli,
    command_names: &["agy"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
