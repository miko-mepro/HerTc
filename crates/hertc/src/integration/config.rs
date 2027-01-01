//! 四处用户配置的登记与撤销：读—合并—整文件写回。
//!
//! 纯变换（`install_*` / `uninstall_*`）只接收配置文本与命令，输出新文本；
//! 读写驱动（[`install`] / [`uninstall`]）在 core 的 `file.*` 与 `machine.exec`
//! 上执行它们。安装只插入本 integration 的条目，撤销只删除本 integration 的
//! 条目，配置文件本身不删除。
//!
//! 前置条件：安装前的容器（`hooks` 对象、插件数组、`[features]` 段）要么不存在，
//! 要么含有本 integration 之外的条目；空容器视为本 integration 创建，
//! 撤销到空时一并移除，从而让安装再撤销回到安装前的字节。

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use hertc_agent::Agent;
use hertc_engine::file::{File, FileError};
use hertc_engine::terminal::Terminals;

use crate::agent::foreground_agent;
use crate::integration::registry;
use crate::integration::targets::{self, TargetPaths};

/// 一次 `machine.exec` 的超时；目录探测、`chmod` 与删除都很快。
const EXEC_TIMEOUT: Duration = Duration::from_secs(30);

/// 纯变换的解析失败；路径由驱动层补上。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// 配置文本无法解析。
    Parse(String),
    /// JSON 结构与期望不符。
    Shape(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Parse(reason) => write!(f, "配置解析失败：{reason}"),
            ConfigError::Shape(reason) => write!(f, "配置结构不符：{reason}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// 读—合并—写回驱动的失败；文本同时给出文件与原因。
#[derive(Debug)]
pub enum InstallError {
    /// core 不提供 `machine.exec`。
    ExecUnavailable { reason: String },
    /// 目标机器的配置目录不存在（agent 未安装）。
    DirectoryMissing { path: String },
    /// 读取配置失败。
    Read { path: String, reason: String },
    /// 写入配置失败。
    Write { path: String, reason: String },
    /// 配置变换失败。
    Config { path: String, reason: ConfigError },
    /// `chmod +x` 失败。
    Chmod { path: String, reason: String },
    /// 删除或其它 `machine.exec` 失败。
    Exec { path: String, reason: String },
    /// 读取终端列表失败。
    List { reason: String },
    /// 清除终端标签失败。
    Label { terminal: String, reason: String },
    /// target 尚未落地实现。
    Unsupported { target: &'static str },
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InstallError::ExecUnavailable { reason } => {
                write!(f, "machine.exec 不可用：{reason}")
            }
            InstallError::DirectoryMissing { path } => write!(f, "配置目录不存在：{path}"),
            InstallError::Read { path, reason } => write!(f, "读取 {path} 失败：{reason}"),
            InstallError::Write { path, reason } => write!(f, "写入 {path} 失败：{reason}"),
            InstallError::Config { path, reason } => write!(f, "{path}：{reason}"),
            InstallError::Chmod { path, reason } => {
                write!(f, "设置 {path} 可执行失败：{reason}")
            }
            InstallError::Exec { path, reason } => write!(f, "在 {path} 上执行失败：{reason}"),
            InstallError::List { reason } => write!(f, "读取终端列表失败：{reason}"),
            InstallError::Label { terminal, reason } => {
                write!(f, "清除 {terminal} 的 integration 标签失败：{reason}")
            }
            InstallError::Unsupported { target } => {
                write!(f, "{target} integration 尚未实现")
            }
        }
    }
}

impl std::error::Error for InstallError {}

// ---------------------------------------------------------------------------
// JSON / JSONC 的带跨度解析：只用于定位本 integration 条目的插入与删除位置，
// 未触碰的字节原样保留。
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: usize,
    end: usize,
}

#[derive(Debug, Clone)]
struct Member {
    key: String,
    key_span: Span,
    value: Node,
}

#[derive(Debug, Clone)]
enum Node {
    Object { members: Vec<Member>, span: Span },
    Array { elements: Vec<Node>, span: Span },
    Scalar(Span),
}

impl Node {
    fn span(&self) -> Span {
        match self {
            Node::Object { span, .. } | Node::Array { span, .. } | Node::Scalar(span) => *span,
        }
    }

    fn object_members(&self) -> Option<&[Member]> {
        match self {
            Node::Object { members, .. } => Some(members),
            _ => None,
        }
    }

    fn array_elements(&self) -> Option<&[Node]> {
        match self {
            Node::Array { elements, .. } => Some(elements),
            _ => None,
        }
    }

    fn member(&self, key: &str) -> Option<&Member> {
        self.object_members()?
            .iter()
            .find(|member| member.key == key)
    }
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    jsonc: bool,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str, jsonc: bool) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            pos: 0,
            jsonc,
        }
    }

    fn error<T>(&self, message: &str) -> Result<T, ConfigError> {
        Err(ConfigError::Parse(format!(
            "第 {} 字节附近：{message}",
            self.pos
        )))
    }

    fn skip_ws(&mut self) -> Result<(), ConfigError> {
        loop {
            while let Some(&byte) = self.bytes.get(self.pos) {
                if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if !self.jsonc {
                return Ok(());
            }
            if self.bytes.get(self.pos) == Some(&b'/')
                && self.bytes.get(self.pos + 1) == Some(&b'/')
            {
                self.pos += 2;
                while let Some(&byte) = self.bytes.get(self.pos) {
                    if byte == b'\n' {
                        break;
                    }
                    self.pos += 1;
                }
                continue;
            }
            if self.bytes.get(self.pos) == Some(&b'/')
                && self.bytes.get(self.pos + 1) == Some(&b'*')
            {
                self.pos += 2;
                loop {
                    match self.bytes.get(self.pos) {
                        None => return self.error("块注释未结束"),
                        Some(&b'*') if self.bytes.get(self.pos + 1) == Some(&b'/') => {
                            self.pos += 2;
                            break;
                        }
                        _ => self.pos += 1,
                    }
                }
                continue;
            }
            return Ok(());
        }
    }

    fn parse_value(&mut self) -> Result<Node, ConfigError> {
        self.skip_ws()?;
        match self.bytes.get(self.pos) {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => Ok(Node::Scalar(self.parse_string()?)),
            Some(b'/') if !self.jsonc => self.error("不允许注释"),
            Some(_) => self.parse_scalar(),
            None => self.error("意外的文件结尾"),
        }
    }

    fn parse_string(&mut self) -> Result<Span, ConfigError> {
        let start = self.pos;
        if self.bytes.get(self.pos) != Some(&b'"') {
            return self.error("应为字符串");
        }
        self.pos += 1;
        while let Some(&byte) = self.bytes.get(self.pos) {
            match byte {
                b'\\' => self.pos += 2,
                b'"' => {
                    self.pos += 1;
                    return Ok(Span {
                        start,
                        end: self.pos,
                    });
                }
                _ => self.pos += 1,
            }
        }
        self.error("字符串未结束")
    }

    fn parse_scalar(&mut self) -> Result<Node, ConfigError> {
        let start = self.pos;
        while let Some(&byte) = self.bytes.get(self.pos) {
            if matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b',' | b'}' | b']') {
                break;
            }
            if self.jsonc && byte == b'/' {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return self.error("应为值");
        }
        Ok(Node::Scalar(Span {
            start,
            end: self.pos,
        }))
    }

    fn parse_object(&mut self) -> Result<Node, ConfigError> {
        let start = self.pos;
        self.pos += 1;
        let mut members = Vec::new();
        loop {
            self.skip_ws()?;
            match self.bytes.get(self.pos) {
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                None => return self.error("对象未结束"),
                _ => {}
            }
            let key_span = self.parse_string()?;
            let key = decode_string(self.text, key_span)?;
            self.skip_ws()?;
            if self.bytes.get(self.pos) != Some(&b':') {
                return self.error("键后应为冒号");
            }
            self.pos += 1;
            let value = self.parse_value()?;
            members.push(Member {
                key,
                key_span,
                value,
            });
            self.skip_ws()?;
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                    if !self.jsonc {
                        self.skip_ws()?;
                        if self.bytes.get(self.pos) == Some(&b'}') {
                            return self.error("不允许尾逗号");
                        }
                    }
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return self.error("对象成员之间应为逗号"),
            }
        }
        Ok(Node::Object {
            members,
            span: Span {
                start,
                end: self.pos,
            },
        })
    }

    fn parse_array(&mut self) -> Result<Node, ConfigError> {
        let start = self.pos;
        self.pos += 1;
        let mut elements = Vec::new();
        loop {
            self.skip_ws()?;
            match self.bytes.get(self.pos) {
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                None => return self.error("数组未结束"),
                _ => {}
            }
            elements.push(self.parse_value()?);
            self.skip_ws()?;
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                    if !self.jsonc {
                        self.skip_ws()?;
                        if self.bytes.get(self.pos) == Some(&b']') {
                            return self.error("不允许尾逗号");
                        }
                    }
                }
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return self.error("数组元素之间应为逗号"),
            }
        }
        Ok(Node::Array {
            elements,
            span: Span {
                start,
                end: self.pos,
            },
        })
    }
}

fn decode_string(text: &str, span: Span) -> Result<String, ConfigError> {
    serde_json::from_str(&text[span.start..span.end])
        .map_err(|error| ConfigError::Parse(error.to_string()))
}

fn parse_json(content: &str, jsonc: bool) -> Result<Node, ConfigError> {
    if !jsonc {
        if let Err(error) = serde_json::from_str::<Value>(content) {
            return Err(ConfigError::Parse(error.to_string()));
        }
    }
    let mut parser = Parser::new(content, jsonc);
    let node = parser.parse_value()?;
    parser.skip_ws()?;
    if parser.pos != content.len() {
        return Err(ConfigError::Parse(format!(
            "第 {} 字节附近：根值之后还有内容",
            parser.pos
        )));
    }
    Ok(node)
}

fn scalar_string(node: &Node, text: &str) -> Option<String> {
    match node {
        Node::Scalar(span) => serde_json::from_str(&text[span.start..span.end]).ok(),
        _ => None,
    }
}

/// 在一个对象里插入属性：排在最后一个成员之后，空对象则紧跟 `{`。
fn insert_object_property(
    content: &str,
    object: &Node,
    property: &str,
) -> Result<String, ConfigError> {
    let Node::Object { members, span } = object else {
        return Err(ConfigError::Shape("期望一个 JSON 对象".into()));
    };
    let (at, lead) = match members.last() {
        Some(member) => (member.value.span().end, ","),
        None => (span.start + 1, ""),
    };
    let mut result = String::with_capacity(content.len() + property.len() + 1);
    result.push_str(&content[..at]);
    result.push_str(lead);
    result.push_str(property);
    result.push_str(&content[at..]);
    Ok(result)
}

/// 在一个数组里追加元素：排在最后一个元素之后，空数组则紧跟 `[`。
fn insert_array_element(
    content: &str,
    array: &Node,
    element: &str,
) -> Result<String, ConfigError> {
    let Node::Array { elements, span } = array else {
        return Err(ConfigError::Shape("期望一个 JSON 数组".into()));
    };
    let (at, lead) = match elements.last() {
        Some(node) => (node.span().end, ","),
        None => (span.start + 1, ""),
    };
    let mut result = String::with_capacity(content.len() + element.len() + 1);
    result.push_str(&content[..at]);
    result.push_str(lead);
    result.push_str(element);
    result.push_str(&content[at..]);
    Ok(result)
}

/// 删除数组里的一项：只动这一项与它前面的分隔符。
fn remove_array_element(content: &str, array: &Node, index: usize) -> Result<String, ConfigError> {
    let Node::Array { elements, .. } = array else {
        return Err(ConfigError::Shape("期望一个 JSON 数组".into()));
    };
    let element = elements
        .get(index)
        .ok_or_else(|| ConfigError::Shape("数组下标越界".into()))?;
    let (start, end) = if index > 0 {
        (elements[index - 1].span().end, element.span().end)
    } else if elements.len() > 1 {
        (element.span().start, elements[1].span().start)
    } else {
        (element.span().start, element.span().end)
    };
    Ok(format!("{}{}", &content[..start], &content[end..]))
}

/// 删除对象里的一个成员：只动这个成员与它前面的分隔符。
fn remove_object_member(content: &str, object: &Node, key: &str) -> Result<String, ConfigError> {
    let Node::Object { members, .. } = object else {
        return Err(ConfigError::Shape("期望一个 JSON 对象".into()));
    };
    let index = members
        .iter()
        .position(|member| member.key == key)
        .ok_or_else(|| ConfigError::Shape(format!("对象里没有 {key}")))?;
    let member = &members[index];
    let (start, end) = if index > 0 {
        (members[index - 1].value.span().end, member.value.span().end)
    } else if members.len() > 1 {
        (member.key_span.start, members[1].key_span.start)
    } else {
        (member.key_span.start, member.value.span().end)
    };
    Ok(format!("{}{}", &content[..start], &content[end..]))
}

fn hook_matches(hook: &Node, text: &str, command: &str) -> bool {
    let Some(members) = hook.object_members() else {
        return false;
    };
    let kind = members
        .iter()
        .find(|member| member.key == "type")
        .and_then(|member| scalar_string(&member.value, text));
    let found = members
        .iter()
        .find(|member| member.key == "command")
        .and_then(|member| scalar_string(&member.value, text));
    kind.as_deref() == Some("command") && found.as_deref() == Some(command)
}

/// 事件条目里本 integration 命令的下标与 `hooks` 数组长度。
fn entry_matching_hook(entry: &Node, text: &str, command: &str) -> Option<(usize, usize)> {
    let members = entry.object_members()?;
    let hooks = members
        .iter()
        .find(|member| member.key == "hooks")?
        .value
        .array_elements()?;
    let index = hooks
        .iter()
        .position(|hook| hook_matches(hook, text, command))?;
    Some((index, hooks.len()))
}

const DEFAULT_HOOK_TIMEOUT: u64 = 10;

fn hook_entry_json(command: &str, matcher: Option<&str>, timeout: u64) -> String {
    let mut entry = serde_json::Map::new();
    if let Some(matcher) = matcher {
        entry.insert("matcher".into(), json!(matcher));
    }
    entry.insert(
        "hooks".into(),
        json!([{
            "type": "command",
            "command": command,
            "timeout": timeout,
        }]),
    );
    Value::Object(entry).to_string()
}

/// 在 `hooks.<event_name>` 数组里登记一条命令 hook，使用默认超时（10），保留其余键与未触碰字节。
pub fn install_command_hook_event(
    content: &str,
    event_name: &str,
    command: &str,
    matcher: Option<&str>,
) -> Result<String, ConfigError> {
    install_command_hook_event_with_timeout(
        content,
        event_name,
        command,
        matcher,
        DEFAULT_HOOK_TIMEOUT,
    )
}

/// 在 `hooks.<event_name>` 数组里登记一条命令 hook，指定 `timeout` 数值，保留其余键与未触碰字节。
pub fn install_command_hook_event_with_timeout(
    content: &str,
    event_name: &str,
    command: &str,
    matcher: Option<&str>,
    timeout: u64,
) -> Result<String, ConfigError> {
    let root = parse_json(content, false)?;
    root.object_members()
        .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;
    let entry = hook_entry_json(command, matcher, timeout);
    let event_key = serde_json::to_string(event_name).expect("事件名是可序列化字符串");
    match root.member("hooks") {
        Some(hooks) => {
            hooks
                .value
                .object_members()
                .ok_or_else(|| ConfigError::Shape("\"hooks\" 必须是 JSON 对象".into()))?;
            match hooks.value.member(event_name) {
                Some(event) => {
                    let elements = event.value.array_elements().ok_or_else(|| {
                        ConfigError::Shape(format!("{event_key} 必须是数组"))
                    })?;
                    if elements
                        .iter()
                        .any(|element| entry_matching_hook(element, content, command).is_some())
                    {
                        return Ok(content.to_string());
                    }
                    insert_array_element(content, &event.value, &entry)
                }
                None => {
                    let property = format!("{event_key}:[{entry}]");
                    insert_object_property(content, &hooks.value, &property)
                }
            }
        }
        None => {
            let property = format!("\"hooks\":{{{event_key}:[{entry}]}}");
            insert_object_property(content, &root, &property)
        }
    }
}

/// 从 `hooks.<event_name>` 撤销本 integration 的命令 hook；数组/对象变空时一并清理。
pub fn uninstall_command_hook_event(
    content: &str,
    event_name: &str,
    command: &str,
) -> Result<String, ConfigError> {
    let mut current = content.to_string();
    let mut removed = false;
    let event_key = serde_json::to_string(event_name).expect("事件名是可序列化字符串");

    loop {
        let root = parse_json(&current, false)?;
        root.object_members()
            .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;
        let Some(hooks) = root.member("hooks") else {
            break;
        };
        hooks
            .value
            .object_members()
            .ok_or_else(|| ConfigError::Shape("\"hooks\" 必须是 JSON 对象".into()))?;
        let Some(event) = hooks.value.member(event_name) else {
            break;
        };
        let elements = event
            .value
            .array_elements()
            .ok_or_else(|| ConfigError::Shape(format!("{event_key} 必须是数组")))?;
        let mut found = None;
        for (index, element) in elements.iter().enumerate() {
            if let Some((hook_index, hook_count)) =
                entry_matching_hook(element, &current, command)
            {
                found = Some((index, hook_index, hook_count));
                break;
            }
        }
        let Some((index, hook_index, hook_count)) = found else {
            break;
        };
        removed = true;
        current = if hook_count == 1 {
            remove_array_element(&current, &event.value, index)?
        } else {
            let hook_node = &elements[index]
                .member("hooks")
                .ok_or_else(|| ConfigError::Shape("\"hooks\" 必须是数组".into()))?
                .value;
            remove_array_element(&current, hook_node, hook_index)?
        };
    }

    if !removed {
        return Ok(content.to_string());
    }

    let root = parse_json(&current, false)?;
    let Some(hooks) = root.member("hooks") else {
        return Ok(current);
    };
    let empty_event = hooks
        .value
        .member(event_name)
        .and_then(|event| event.value.array_elements())
        .is_some_and(|elements| elements.is_empty());
    if empty_event {
        let without_event = remove_object_member(&current, &hooks.value, event_name)?;
        let root = parse_json(&without_event, false)?;
        if root
            .member("hooks")
            .and_then(|hooks| hooks.value.object_members())
            .is_some_and(|members| members.is_empty())
        {
            return remove_object_member(&without_event, &root, "hooks");
        }
        return Ok(without_event);
    }
    Ok(current)
}

fn direct_command_field() -> &'static str {
    if cfg!(windows) {
        "powershell"
    } else {
        "bash"
    }
}

fn direct_hook_matches(entry: &Node, text: &str, command: &str) -> bool {
    let Some(members) = entry.object_members() else {
        return false;
    };
    let kind = members
        .iter()
        .find(|member| member.key == "type")
        .and_then(|member| scalar_string(&member.value, text));
    if kind.as_deref() != Some("command") {
        return false;
    }
    members.iter().any(|member| {
        matches!(member.key.as_str(), "bash" | "command" | "powershell")
            && scalar_string(&member.value, text).as_deref() == Some(command)
    })
}

fn direct_hook_entry_json(command: &str, timeout_sec: u64) -> String {
    let mut entry = serde_json::Map::new();
    entry.insert("type".into(), json!("command"));
    entry.insert(direct_command_field().into(), json!(command));
    entry.insert("timeoutSec".into(), json!(timeout_sec));
    Value::Object(entry).to_string()
}

/// 在 `hooks.<event_name>` 数组里登记一条扁平命令 hook（`type`/`bash`/`timeoutSec`），保留其余键与未触碰字节。
pub fn install_direct_command_hook_event(
    content: &str,
    event_name: &str,
    command: &str,
    timeout_sec: u64,
) -> Result<String, ConfigError> {
    let root = parse_json(content, false)?;
    root.object_members()
        .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;
    let entry = direct_hook_entry_json(command, timeout_sec);
    let event_key = serde_json::to_string(event_name).expect("事件名是可序列化字符串");
    match root.member("hooks") {
        Some(hooks) => {
            hooks
                .value
                .object_members()
                .ok_or_else(|| ConfigError::Shape("\"hooks\" 必须是 JSON 对象".into()))?;
            match hooks.value.member(event_name) {
                Some(event) => {
                    let elements = event
                        .value
                        .array_elements()
                        .ok_or_else(|| ConfigError::Shape(format!("{event_key} 必须是数组")))?;
                    if elements
                        .iter()
                        .any(|element| direct_hook_matches(element, content, command))
                    {
                        return Ok(content.to_string());
                    }
                    insert_array_element(content, &event.value, &entry)
                }
                None => {
                    let property = format!("{event_key}:[{entry}]");
                    insert_object_property(content, &hooks.value, &property)
                }
            }
        }
        None => {
            let property = format!("\"hooks\":{{{event_key}:[{entry}]}}");
            insert_object_property(content, &root, &property)
        }
    }
}

/// 从 `hooks.<event_name>` 撤销本 integration 的扁平命令 hook；数组/对象变空时一并清理。
pub fn uninstall_direct_command_hook_event(
    content: &str,
    event_name: &str,
    command: &str,
) -> Result<String, ConfigError> {
    let mut current = content.to_string();
    let mut removed = false;
    let event_key = serde_json::to_string(event_name).expect("事件名是可序列化字符串");

    loop {
        let root = parse_json(&current, false)?;
        root.object_members()
            .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;
        let Some(hooks) = root.member("hooks") else {
            break;
        };
        hooks
            .value
            .object_members()
            .ok_or_else(|| ConfigError::Shape("\"hooks\" 必须是 JSON 对象".into()))?;
        let Some(event) = hooks.value.member(event_name) else {
            break;
        };
        let elements = event
            .value
            .array_elements()
            .ok_or_else(|| ConfigError::Shape(format!("{event_key} 必须是数组")))?;
        let Some(index) = elements
            .iter()
            .position(|element| direct_hook_matches(element, &current, command))
        else {
            break;
        };
        removed = true;
        current = remove_array_element(&current, &event.value, index)?;
    }

    if !removed {
        return Ok(content.to_string());
    }

    let root = parse_json(&current, false)?;
    let Some(hooks) = root.member("hooks") else {
        return Ok(current);
    };
    let empty_event = hooks
        .value
        .member(event_name)
        .and_then(|event| event.value.array_elements())
        .is_some_and(|elements| elements.is_empty());
    if empty_event {
        let without_event = remove_object_member(&current, &hooks.value, event_name)?;
        let root = parse_json(&without_event, false)?;
        if root
            .member("hooks")
            .and_then(|hooks| hooks.value.object_members())
            .is_some_and(|members| members.is_empty())
        {
            return remove_object_member(&without_event, &root, "hooks");
        }
        return Ok(without_event);
    }
    Ok(current)
}

// ---------------------------------------------------------------------------
// claude / codex 的配置变换（转调各自 target 模块，保留兼容导出）
// ---------------------------------------------------------------------------

/// `claude` 的 `settings.json`：登记 `SessionStart` 命令，其余键原样保留。
pub fn install_claude_settings(content: &str, command: &str) -> Result<String, ConfigError> {
    targets::claude::install_settings(content, command)
}

/// `claude` 撤销：只删本 integration 的 `SessionStart` 条目。
pub fn uninstall_claude_settings(content: &str, command: &str) -> Result<String, ConfigError> {
    targets::claude::uninstall_settings(content, command)
}

/// `codex` 的 `hooks.json`：登记 `SessionStart` 命令，其余事件与条目原样保留。
pub fn install_codex_hooks(content: &str, command: &str) -> Result<String, ConfigError> {
    targets::codex::install_hooks(content, command)
}

/// `codex` 撤销：只删本 integration 的 `SessionStart` 条目。
pub fn uninstall_codex_hooks(content: &str, command: &str) -> Result<String, ConfigError> {
    targets::codex::uninstall_hooks(content, command)
}

// ---------------------------------------------------------------------------
// codex 的 config.toml：逐行处理，只改 [features] 段的 hooks 键。
// ---------------------------------------------------------------------------

fn split_lines(content: &str) -> (Vec<String>, bool) {
    let trailing = content.ends_with('\n');
    let mut lines: Vec<String> = if content.is_empty() {
        Vec::new()
    } else {
        content.split('\n').map(str::to_string).collect()
    };
    if trailing {
        lines.pop();
    }
    (lines, trailing)
}

fn join_lines(lines: &[String], trailing: bool) -> String {
    let mut result = lines.join("\n");
    if trailing {
        result.push('\n');
    }
    result
}

fn table_header(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || !trimmed.starts_with('[') {
        return None;
    }
    let header_end = if trimmed.starts_with("[[") {
        trimmed.find("]]")? + 2
    } else {
        trimmed.find(']')? + 1
    };
    let rest = trimmed[header_end..].trim_start();
    if !rest.is_empty() && !rest.starts_with('#') {
        return None;
    }
    Some(&trimmed[..header_end])
}

fn features_header_index(lines: &[String]) -> Option<usize> {
    lines
        .iter()
        .position(|line| table_header(line) == Some("[features]"))
}

fn section_end(lines: &[String], header: usize) -> usize {
    (header + 1..lines.len())
        .find(|&index| table_header(&lines[index]).is_some())
        .unwrap_or(lines.len())
}

fn toml_key_is(line: &str, key: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || !trimmed.starts_with(key) {
        return false;
    }
    trimmed[key.len()..].trim_start().starts_with('=')
}

fn toml_value_is_true(line: &str) -> bool {
    line.split_once('=')
        .map(|(_, value)| value.split('#').next().unwrap_or("").trim() == "true")
        .unwrap_or(false)
}

fn toml_significant_line(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty() && !trimmed.starts_with('#')
}

/// `codex` 的 `config.toml`：确保 `[features]` 段里 `hooks = true`。
pub fn install_codex_config(content: &str) -> Result<String, ConfigError> {
    let (mut lines, trailing) = split_lines(content);
    if let Some(header) = features_header_index(&lines) {
        let end = section_end(&lines, header);
        let hooks = (header + 1..end).find(|&index| toml_key_is(&lines[index], "hooks"));
        if let Some(index) = hooks {
            if toml_value_is_true(&lines[index]) {
                return Ok(content.to_string());
            }
            lines[index] = "hooks = true".to_string();
            return Ok(join_lines(&lines, trailing));
        }
        lines.insert(header + 1, "hooks = true".to_string());
        return Ok(join_lines(&lines, trailing));
    }

    let mut result = content.trim_end_matches('\n').to_string();
    if !result.is_empty() {
        result.push_str("\n\n");
    }
    result.push_str("[features]\nhooks = true\n");
    Ok(result)
}

/// `codex` 撤销：删掉本 integration 登记在 `[features]` 里的 `hooks = true`。
pub fn uninstall_codex_config(content: &str) -> Result<String, ConfigError> {
    let (mut lines, trailing) = split_lines(content);
    let Some(header) = features_header_index(&lines) else {
        return Ok(content.to_string());
    };
    let end = section_end(&lines, header);
    let Some(index) = (header + 1..end)
        .find(|&index| toml_key_is(&lines[index], "hooks") && toml_value_is_true(&lines[index]))
    else {
        return Ok(content.to_string());
    };
    lines.remove(index);

    let new_end = section_end(&lines, header);
    let has_keys = (header + 1..new_end).any(|index| toml_significant_line(&lines[index]));
    if !has_keys {
        lines.remove(header);
        while lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
    }
    Ok(join_lines(&lines, trailing))
}

// ---------------------------------------------------------------------------
// opencode 的 tui / cli 配置：在插件数组里登记本 integration 的插件。
// ---------------------------------------------------------------------------

fn plugin_entry_matches(node: &Node, text: &str, spec: &str) -> bool {
    match node {
        Node::Scalar(_) => scalar_string(node, text).as_deref() == Some(spec),
        Node::Array { elements, .. } => elements
            .first()
            .and_then(|first| scalar_string(first, text))
            .as_deref()
            == Some(spec),
        Node::Object { members, .. } => members
            .iter()
            .find(|member| member.key == "package")
            .and_then(|member| scalar_string(&member.value, text))
            .as_deref()
            == Some(spec),
    }
}

/// 插件配置里是否已经登记了本 integration 的插件。
pub fn plugin_entry_configured(
    content: &str,
    key: &str,
    spec: &str,
) -> Result<bool, ConfigError> {
    let root = parse_json(content, true)?;
    root.object_members()
        .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;
    let Some(member) = root.member(key) else {
        return Ok(false);
    };
    let elements = member
        .value
        .array_elements()
        .ok_or_else(|| ConfigError::Shape(format!("\"{key}\" 必须是数组")))?;
    Ok(elements
        .iter()
        .any(|element| plugin_entry_matches(element, content, spec)))
}

/// 在 `key` 指向的插件数组里登记 `spec`；重复登记不产生第二条。
pub fn install_plugin_entry(content: &str, key: &str, spec: &str) -> Result<String, ConfigError> {
    let root = parse_json(content, true)?;
    root.object_members()
        .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;
    let entry = serde_json::to_string(spec).expect("插件路径是可序列化字符串");
    match root.member(key) {
        Some(member) => {
            let elements = member
                .value
                .array_elements()
                .ok_or_else(|| ConfigError::Shape(format!("\"{key}\" 必须是数组")))?;
            if elements
                .iter()
                .any(|element| plugin_entry_matches(element, content, spec))
            {
                return Ok(content.to_string());
            }
            insert_array_element(content, &member.value, &entry)
        }
        None => {
            let property = format!("{}:[{}]", serde_json::to_string(key).expect("键名"), entry);
            insert_object_property(content, &root, &property)
        }
    }
}

/// 撤销插件登记：只删本 integration 的条目，数组空了连键一起移除。
pub fn uninstall_plugin_entry(content: &str, key: &str, spec: &str) -> Result<String, ConfigError> {
    let mut current = content.to_string();
    let mut removed = false;
    loop {
        let root = parse_json(&current, true)?;
        root.object_members()
            .ok_or_else(|| ConfigError::Shape("配置根必须是 JSON 对象".into()))?;
        let Some(member) = root.member(key) else {
            break;
        };
        let elements = member
            .value
            .array_elements()
            .ok_or_else(|| ConfigError::Shape(format!("\"{key}\" 必须是数组")))?;
        let Some(index) = elements
            .iter()
            .position(|element| plugin_entry_matches(element, &current, spec))
        else {
            break;
        };
        removed = true;
        current = remove_array_element(&current, &member.value, index)?;
    }
    if !removed {
        return Ok(content.to_string());
    }
    let root = parse_json(&current, true)?;
    let empty = root
        .member(key)
        .and_then(|member| member.value.array_elements())
        .is_some_and(|elements| elements.is_empty());
    if empty {
        return remove_object_member(&current, &root, key);
    }
    Ok(current)
}

// ---------------------------------------------------------------------------
// 读写驱动：在目标机器上读配置、变换、整文件写回，并设置可执行位与删除 asset。
// ---------------------------------------------------------------------------

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn exec_reason(result: &hertc_engine::terminal::ExecResult) -> String {
    let stderr = String::from_utf8_lossy(&result.stderr).trim().to_string();
    if !stderr.is_empty() {
        stderr
    } else {
        match result.code {
            Some(code) => format!("退出码 {code}"),
            None => "进程被信号结束".to_string(),
        }
    }
}

fn file_error(error: FileError) -> String {
    error.to_string()
}

pub(crate) async fn read_optional(
    file: &File<'_>,
    path: &Path,
    on: Option<&str>,
) -> Result<Option<String>, InstallError> {
    match file.read(&path.to_string_lossy(), on).await {
        Ok(result) => Ok(Some(result.text)),
        Err(error) if error.is_kind("not_found") => Ok(None),
        Err(error) => Err(InstallError::Read {
            path: path.display().to_string(),
            reason: file_error(error),
        }),
    }
}

pub(crate) async fn write_text(
    file: &File<'_>,
    path: &Path,
    text: &str,
    on: Option<&str>,
) -> Result<(), InstallError> {
    file.write(&path.to_string_lossy(), text, on)
        .await
        .map(|_| ())
        .map_err(|error| InstallError::Write {
            path: path.display().to_string(),
            reason: file_error(error),
        })
}

pub(crate) async fn ensure_directory(
    terminals: &Terminals<'_>,
    path: &Path,
    on: Option<&str>,
) -> Result<(), InstallError> {
    let line = format!("test -d {}", shell_quote(&path.to_string_lossy()));
    let result = terminals
        .exec_sh(&line, None, BTreeMap::new(), on, EXEC_TIMEOUT)
        .await
        .map_err(|error| InstallError::Exec {
            path: path.display().to_string(),
            reason: error.to_string(),
        })?;
    if result.code == Some(0) {
        Ok(())
    } else {
        Err(InstallError::DirectoryMissing {
            path: path.display().to_string(),
        })
    }
}

pub(crate) async fn chmod_executable(
    terminals: &Terminals<'_>,
    path: &Path,
    on: Option<&str>,
) -> Result<(), InstallError> {
    let line = format!("chmod +x -- {}", shell_quote(&path.to_string_lossy()));
    let result = terminals
        .exec_sh(&line, None, BTreeMap::new(), on, EXEC_TIMEOUT)
        .await
        .map_err(|error| InstallError::Exec {
            path: path.display().to_string(),
            reason: error.to_string(),
        })?;
    if result.code == Some(0) {
        Ok(())
    } else {
        Err(InstallError::Chmod {
            path: path.display().to_string(),
            reason: exec_reason(&result),
        })
    }
}

pub(crate) async fn remove_file(
    terminals: &Terminals<'_>,
    path: &Path,
    on: Option<&str>,
) -> Result<(), InstallError> {
    let line = format!("rm -f -- {}", shell_quote(&path.to_string_lossy()));
    let result = terminals
        .exec_sh(&line, None, BTreeMap::new(), on, EXEC_TIMEOUT)
        .await
        .map_err(|error| InstallError::Exec {
            path: path.display().to_string(),
            reason: error.to_string(),
        })?;
    if result.code == Some(0) {
        Ok(())
    } else {
        Err(InstallError::Exec {
            path: path.display().to_string(),
            reason: exec_reason(&result),
        })
    }
}

pub(crate) async fn remove_dir(
    terminals: &Terminals<'_>,
    path: &Path,
    on: Option<&str>,
) -> Result<(), InstallError> {
    let line = format!("rm -rf -- {}", shell_quote(&path.to_string_lossy()));
    let result = terminals
        .exec_sh(&line, None, BTreeMap::new(), on, EXEC_TIMEOUT)
        .await
        .map_err(|error| InstallError::Exec {
            path: path.display().to_string(),
            reason: error.to_string(),
        })?;
    if result.code == Some(0) {
        Ok(())
    } else {
        Err(InstallError::Exec {
            path: path.display().to_string(),
            reason: exec_reason(&result),
        })
    }
}

pub(crate) fn config_error(path: &Path, reason: ConfigError) -> InstallError {
    InstallError::Config {
        path: path.display().to_string(),
        reason,
    }
}

pub(crate) fn missing_path(path: &Path) -> InstallError {
    InstallError::Config {
        path: path.display().to_string(),
        reason: ConfigError::Shape("目标缺少配置路径".into()),
    }
}

pub(crate) fn config_path(paths: &TargetPaths, index: usize) -> Result<PathBuf, InstallError> {
    paths
        .config_paths
        .get(index)
        .cloned()
        .ok_or_else(|| missing_path(&paths.config_dir))
}

/// 安装一个 target：检查配置目录存在后经注册表分派安装逻辑。
pub async fn install(
    file: &File<'_>,
    terminals: &Terminals<'_>,
    paths: &TargetPaths,
    on: Option<&str>,
) -> Result<(), InstallError> {
    if let Some(reason) = terminals.exec_unavailable() {
        return Err(InstallError::ExecUnavailable { reason });
    }
    ensure_directory(terminals, &paths.config_dir, on).await?;
    (registry::ops(paths.target).install)(file, terminals, paths, on).await
}

/// 本 integration 写入的上下文用量标签名。
pub const CONTEXT_LABEL: &str = "context";

/// 卸载时清除的标签：只有 `context`，空值即删键。
pub fn context_clear_labels() -> BTreeMap<String, String> {
    BTreeMap::from([(CONTEXT_LABEL.to_string(), String::new())])
}

/// 终端地址里的机器前缀；本机终端没有前缀。
fn address_machine(address: &str) -> Option<&str> {
    address
        .split_once('/')
        .filter(|(machine, rest)| !machine.is_empty() && !rest.is_empty())
        .map(|(machine, _)| machine)
}

/// 清除目标机器上所有跑指定 agent 的 live 终端的 `context` 标签。
///
/// 仅由写入 `context` 标签的 integration（`pi`、`opencode`）在卸载时调用。
pub(crate) async fn clear_context_labels(
    terminals: &Terminals<'_>,
    agent: Agent,
    on: Option<&str>,
) -> Result<(), InstallError> {
    let list = terminals.list(false).await.map_err(|error| InstallError::List {
        reason: error.to_string(),
    })?;
    let targets: Vec<String> = list
        .terminals
        .into_iter()
        .filter(|terminal| {
            address_machine(&terminal.address) == on && foreground_agent(terminal) == Some(agent)
        })
        .map(|terminal| terminal.address)
        .collect();
    for terminal in targets {
        terminals
            .label(&terminal, context_clear_labels())
            .await
            .map_err(|error| InstallError::Label {
                terminal,
                reason: error.to_string(),
            })?;
    }
    Ok(())
}

/// 撤销一个 target：经注册表分派撤销逻辑，删本 integration 的配置条目与 asset 文件。
pub async fn uninstall(
    file: &File<'_>,
    terminals: &Terminals<'_>,
    paths: &TargetPaths,
    on: Option<&str>,
) -> Result<(), InstallError> {
    if let Some(reason) = terminals.exec_unavailable() {
        return Err(InstallError::ExecUnavailable { reason });
    }
    (registry::ops(paths.target).uninstall)(file, terminals, paths, on).await
}
