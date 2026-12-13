//! 外层终端窗口标题：模板解析、token 取值与 `OSC 0` 写出。
//!
//! 标题由 hertc 自己维护：pane 里的 `OSC 0`/`OSC 2` 被 VT 消费，不会到达外层
//! 终端。模板与净化口径沿用上游 `herdr/src/config/window_title.rs`，活动符号的
//! 处理沿用 `herdr/src/terminal/title.rs::stripped_terminal_title`。

use crate::workspace::model::Workspace;

/// 外层终端标题最多保留的字符数。
pub const MAX_WINDOW_TITLE_CHARS: usize = 200;

/// 缺省模板。
pub const DEFAULT_TEMPLATE: &str = "{hostname}: {workspace}";

/// terminal title 开头可出现的 agent 活动符号；每个标题最多去掉一个。
const ACTIVITY_GLYPHS: &str = "·✢✳✶✻✽◐◓◑◒";

/// 模板里可用的 token。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowTitleToken {
    /// 连接的 core 所在的 OS hostname。
    Hostname,
    /// 当前 space 的显示名。
    Workspace,
    /// 当前 tab 的显示名。
    Tab,
    /// 聚焦 pane 的手工名。
    Pane,
    /// 聚焦 pane 的 terminal title，已去掉活动符号。
    TerminalTitle,
}

impl WindowTitleToken {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "hostname" => Some(Self::Hostname),
            "workspace" => Some(Self::Workspace),
            "tab" => Some(Self::Tab),
            "pane" => Some(Self::Pane),
            "terminal_title" => Some(Self::TerminalTitle),
            _ => None,
        }
    }
}

/// 模板的一段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowTitlePart {
    /// 字面文本。
    Literal(String),
    /// 一个 token。
    Token(WindowTitleToken),
}

/// 解析后的 `ui.window_title`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowTitleTemplate {
    parts: Vec<WindowTitlePart>,
}

impl WindowTitleTemplate {
    /// 解析模板；空串表示关闭标题并返回 `Ok(None)`。
    ///
    /// 语法：`{{` 与 `}}` 是字面括号，`{name}` 是 token；token 名允许首尾空白。
    /// 未闭合的 `{`、多余的 `}` 与未知 token 都返回原因。
    pub fn parse(template: &str) -> Result<Option<Self>, String> {
        if template.is_empty() {
            return Ok(None);
        }

        let mut parts = Vec::new();
        let mut literal = String::new();
        let mut chars = template.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '{' if chars.peek() == Some(&'{') => {
                    chars.next();
                    literal.push('{');
                }
                '}' if chars.peek() == Some(&'}') => {
                    chars.next();
                    literal.push('}');
                }
                '{' => {
                    let mut name = String::new();
                    let mut closed = false;
                    for ch in chars.by_ref() {
                        if ch == '}' {
                            closed = true;
                            break;
                        }
                        name.push(ch);
                    }
                    if !closed {
                        return Err("has an unclosed '{'".to_string());
                    }
                    let Some(token) = WindowTitleToken::parse(name.trim()) else {
                        return Err(format!("has unknown token '{{{name}}}'"));
                    };
                    if !literal.is_empty() {
                        parts.push(WindowTitlePart::Literal(std::mem::take(&mut literal)));
                    }
                    parts.push(WindowTitlePart::Token(token));
                }
                '}' => return Err("has an unmatched '}'".to_string()),
                _ => literal.push(ch),
            }
        }
        if !literal.is_empty() {
            parts.push(WindowTitlePart::Literal(literal));
        }

        Ok((!parts.is_empty()).then_some(Self { parts }))
    }

    /// 模板的段。
    pub fn parts(&self) -> &[WindowTitlePart] {
        &self.parts
    }

    /// 模板是否用到某个 token。
    pub fn uses(&self, token: WindowTitleToken) -> bool {
        self.parts
            .iter()
            .any(|part| matches!(part, WindowTitlePart::Token(other) if *other == token))
    }
}

/// 模板诊断：非法模板给出原因，合法或空模板返回 `None`。
pub fn diagnostics(template: &str) -> Option<String> {
    WindowTitleTemplate::parse(template)
        .err()
        .map(|err| format!("ui.window_title {err}; leaving the outer terminal title alone"))
}

/// 净化标题文本：去掉控制字符，限制到 [`MAX_WINDOW_TITLE_CHARS`]，去掉首尾空白；
/// 结果为空时返回 `None`。
pub fn sanitize_title_text(value: &str) -> Option<String> {
    let sanitized = value
        .chars()
        .filter(|ch| !matches!(*ch, '\u{1b}' | '\u{7}' | '\u{9c}') && !ch.is_control())
        .take(MAX_WINDOW_TITLE_CHARS)
        .collect::<String>()
        .trim()
        .to_string();
    (!sanitized.is_empty()).then_some(sanitized)
}

/// 去掉 terminal title 开头的一个 agent 活动符号，再按 [`sanitize_title_text`] 净化。
pub fn stripped_terminal_title(title: &str) -> Option<String> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }

    let first = title.chars().next()?;
    let after_first = &title[first.len_utf8()..];
    let recognized = matches!(first, '\u{2800}'..='\u{28ff}') || ACTIVITY_GLYPHS.contains(first);
    let stripped = if recognized
        && (after_first.is_empty() || after_first.chars().next().is_some_and(char::is_whitespace))
    {
        after_first.trim()
    } else {
        title
    };
    sanitize_title_text(stripped)
}

/// 展开模板所需的输入；缺失的 token 值为空串。
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowTitleInputs<'a> {
    /// OS hostname。
    pub hostname: &'a str,
    /// 当前 space 的显示名。
    pub workspace: &'a str,
    /// 当前 tab 的显示名。
    pub tab: &'a str,
    /// 聚焦 pane 的手工名。
    pub pane: &'a str,
    /// 聚焦 pane 的 terminal title。
    pub terminal_title: &'a str,
}

/// 按模板展开标题，并按 [`sanitize_title_text`] 净化。
pub fn render(template: &WindowTitleTemplate, inputs: &WindowTitleInputs<'_>) -> Option<String> {
    let mut title = String::new();
    for part in template.parts() {
        match part {
            WindowTitlePart::Literal(literal) => title.push_str(literal),
            WindowTitlePart::Token(WindowTitleToken::Hostname) => title.push_str(inputs.hostname),
            WindowTitlePart::Token(WindowTitleToken::Workspace) => {
                title.push_str(inputs.workspace);
            }
            WindowTitlePart::Token(WindowTitleToken::Tab) => title.push_str(inputs.tab),
            WindowTitlePart::Token(WindowTitleToken::Pane) => title.push_str(inputs.pane),
            WindowTitlePart::Token(WindowTitleToken::TerminalTitle) => {
                title.push_str(inputs.terminal_title);
            }
        }
    }
    sanitize_title_text(&title)
}

/// `OSC 0` 序列：`ESC ] 0 ; <标题> BEL`。
///
/// 标题里的 `ESC`、`BEL` 与 `ST` 会提前终止序列，写出前滤掉。
pub fn osc0(title: &str) -> Vec<u8> {
    let safe_title = title
        .chars()
        .filter(|ch| !matches!(*ch, '\u{1b}' | '\u{7}' | '\u{9c}'))
        .collect::<String>();
    format!("\x1b]0;{safe_title}\x07").into_bytes()
}

/// 生效中的窗口标题：模板、hostname 与上一次写出的文本。
pub struct WindowTitle {
    template: Option<WindowTitleTemplate>,
    hostname: String,
    last_sent: Option<String>,
}

impl Default for WindowTitle {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowTitle {
    /// 关闭状态。
    pub fn new() -> Self {
        Self {
            template: None,
            hostname: String::new(),
            last_sent: None,
        }
    }

    /// 应用模板；返回需要写进状态行的诊断。
    ///
    /// `hostname` 来自活动 endpoint 的 `hello` 或该 endpoint 上的系统查询。
    /// 非法模板关闭标题并给出诊断；空模板关闭标题且不给诊断。
    pub fn configure(&mut self, template: &str, hostname: &str) -> Option<String> {
        let diagnostic = diagnostics(template);
        self.template = WindowTitleTemplate::parse(template).ok().flatten();
        self.hostname = if self.uses_hostname() {
            hostname.to_string()
        } else {
            String::new()
        };
        diagnostic
    }

    /// 生效模板是否需要目标 endpoint 的 OS hostname。
    pub fn uses_hostname(&self) -> bool {
        self.template.as_ref().is_some_and(|template| template.uses(WindowTitleToken::Hostname))
    }

    /// 模板是否用到 `{terminal_title}`；不用时调用方不必取 terminal title。
    pub fn uses_terminal_title(&self) -> bool {
        self.template
            .as_ref()
            .is_some_and(|template| template.uses(WindowTitleToken::TerminalTitle))
    }

    /// 本帧的标题；关闭或全部 token 为空时为 `None`。
    ///
    /// 前置条件：`space` 与 `tab` 是当前生效位置的显示下标；`terminal_title` 是
    /// 聚焦 pane 的原始 terminal title，活动符号在展开前去掉。
    pub fn title(
        &self,
        workspace: &Workspace,
        space: usize,
        tab: usize,
        terminal_title: &str,
    ) -> Option<String> {
        let template = self.template.as_ref()?;
        let space = workspace.spaces.get(space);
        let tab = space.and_then(|space| space.tabs.get(tab));
        let pane = tab
            .and_then(|tab| tab.tree.pane_label(&tab.focus))
            .unwrap_or_default();
        let terminal_title = stripped_terminal_title(terminal_title).unwrap_or_default();
        let inputs = WindowTitleInputs {
            hostname: &self.hostname,
            workspace: space.map_or("", |space| space.label.as_str()),
            tab: tab.map_or("", |tab| tab.label.as_str()),
            pane,
            terminal_title: &terminal_title,
        };
        render(template, &inputs)
    }

    /// 模板生效期间，文本变化时写一次 `OSC 0`。最后一个值消失时清空已发出的标题。
    pub fn pending(&mut self, title: Option<String>) -> Option<Vec<u8>> {
        if self.template.is_none() || self.last_sent == title {
            return None;
        }
        let bytes = osc0(title.as_deref().unwrap_or_default());
        self.last_sent = title;
        Some(bytes)
    }
}
