//! 侧栏配置：行组成、token 词表、样式与按值规则。

use std::collections::BTreeMap;

use ratatui::style::Color;

/// 一段侧栏最多几行。
pub const MAX_SIDEBAR_ROWS: usize = 16;
/// 一行最多几个 token。
pub const MAX_SIDEBAR_TOKENS_PER_ROW: usize = 16;
/// 一个 token 最多几条按值规则。
pub const MAX_SIDEBAR_RULES: usize = 16;
/// 自定义 token 名字的最大长度。
pub const MAX_CUSTOM_TOKEN_NAME: usize = 32;

/// `[ui.sidebar]` 参数。
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarConfig {
    /// space 区的行。
    pub spaces: SpacesSidebar,
    /// agent 区的行。
    pub agents: AgentsSidebar,
}

impl Default for SidebarConfig {
    fn default() -> Self {
        Self {
            spaces: SpacesSidebar::default(),
            agents: AgentsSidebar::default(),
        }
    }
}

/// 一行侧栏：按顺序绘制的 token。
pub type SidebarRow = Vec<SidebarToken>;

/// 一个被配置的 token：词、样式与按值规则。
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarToken {
    /// token 词。
    pub kind: SidebarTokenKind,
    /// 基础样式覆盖。
    pub style: SidebarTokenStyle,
    /// 按值命中的规则，按顺序首条生效。
    pub rules: Vec<SidebarRule>,
}

/// token 词。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarTokenKind {
    /// 状态标记。
    StateIcon,
    /// 状态词。
    StateText,
    /// 机器前缀。
    Machine,
    /// space 名。
    Workspace,
    /// tab 名。
    Tab,
    /// pane 标签，无标签时用 pane 标识。
    Pane,
    /// agent 名。
    Agent,
    /// 终端标题。
    TerminalTitle,
    /// 去掉控制序列的终端标题。
    TerminalTitleStripped,
    /// 分支名。
    Branch,
    /// 领先/落后。
    GitStatus,
    /// 自定义 token：取该 pane 终端的同名标签。
    Custom(String),
}

/// token 的样式字段；未设置的字段沿用基础样式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SidebarTokenStyle {
    /// 前景色。
    pub fg: Option<Color>,
    /// 是否加粗。
    pub bold: Option<bool>,
    /// 是否变暗。
    pub dim: Option<bool>,
}

/// 一条按值规则。
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarRule {
    /// 命中条件。
    pub condition: SidebarCondition,
    /// 字符串条件是否按 ASCII 大小写不敏感比较。
    pub ignore_case: bool,
    /// 命中后的样式覆盖。
    pub style: SidebarTokenStyle,
    /// 命中后是否隐藏该 token。
    pub hide: bool,
}

/// 规则条件；等于、包含、前缀是字符串条件，大于、小于是数值条件。
#[derive(Debug, Clone, PartialEq)]
pub enum SidebarCondition {
    /// 与值相等。
    Equals(String),
    /// 值包含该段。
    Contains(String),
    /// 值以该段开头。
    StartsWith(String),
    /// 值的数值大于阈值。
    GreaterThan(f64),
    /// 值的数值小于阈值。
    LessThan(f64),
}

/// `[ui.sidebar.spaces]` 参数。
#[derive(Debug, Clone, PartialEq)]
pub struct SpacesSidebar {
    /// 每个 space 的行。
    pub rows: Vec<SidebarRow>,
    /// 相邻 space 之间空的行数。
    pub row_gap: u16,
}

impl Default for SpacesSidebar {
    fn default() -> Self {
        Self {
            rows: vec![
                vec![token(SidebarTokenKind::StateIcon), token(SidebarTokenKind::Workspace)],
                vec![token(SidebarTokenKind::Branch), token(SidebarTokenKind::GitStatus)],
            ],
            row_gap: 0,
        }
    }
}

/// `[ui.sidebar.agents]` 参数。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentsSidebar {
    /// 每个 pane 的行。
    pub rows: Vec<SidebarRow>,
    /// 配置文件是否显式设置了 `[ui.sidebar.agents] rows`。
    pub rows_customized: bool,
    /// 按 agent 覆盖的行；键是 `agent_label` 的取值。
    pub rows_by_agent: BTreeMap<String, Vec<SidebarRow>>,
    /// 相邻 pane 之间空的行数。
    pub row_gap: u16,
}

/// `[ui.sidebar.agents]` 的默认平铺行模板。
pub fn default_agent_rows() -> Vec<SidebarRow> {
    vec![
        vec![
            token(SidebarTokenKind::StateIcon),
            token(SidebarTokenKind::Machine),
            token(SidebarTokenKind::Workspace),
            token(SidebarTokenKind::Tab),
        ],
        vec![token(SidebarTokenKind::Agent)],
    ]
}

/// `agents` 分组树在未自定义 `rows` / `rows_by_agent` 时使用的紧凑单行模板。
pub fn default_grouped_agent_rows() -> Vec<SidebarRow> {
    vec![vec![
        token(SidebarTokenKind::StateIcon),
        token(SidebarTokenKind::Tab),
        token(SidebarTokenKind::Agent),
    ]]
}

impl Default for AgentsSidebar {
    fn default() -> Self {
        Self {
            rows: default_agent_rows(),
            rows_customized: false,
            rows_by_agent: BTreeMap::new(),
            row_gap: 0,
        }
    }
}

impl AgentsSidebar {
    /// 某个 agent 使用的行：有覆盖用覆盖，否则用 `rows`。
    pub fn rows_for_agent(&self, agent: Option<hertc_agent::Agent>) -> &[SidebarRow] {
        agent
            .map(hertc_agent::agent_label)
            .and_then(|label| self.rows_by_agent.get(label))
            .map_or(self.rows.as_slice(), Vec::as_slice)
    }

    /// 该 agent 是否未命中 `rows_by_agent` 且未自定义 `rows`。
    pub fn uses_default_rows(&self, agent: Option<hertc_agent::Agent>) -> bool {
        let has_override = agent
            .map(hertc_agent::agent_label)
            .is_some_and(|label| self.rows_by_agent.contains_key(label));
        !has_override && !self.rows_customized && self.rows == default_agent_rows()
    }
}

/// 一个没有样式覆盖的 token。
fn token(kind: SidebarTokenKind) -> SidebarToken {
    SidebarToken {
        kind,
        style: SidebarTokenStyle::default(),
        rules: Vec::new(),
    }
}
