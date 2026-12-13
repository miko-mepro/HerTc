//! Agent 身份与屏幕状态检测：纯逻辑，不依赖 UI 与 core。
//!
//! 入口分三层：`agent` 负责从进程信息识别 agent；`manifest` 负责把 agent 的
//! 屏幕文本匹配到随代码发布的规则；本模块提供两者之间的胶水与公开类型。

pub mod agent;
pub mod manifest;

pub use agent::{
    Agent, ForegroundJob, ForegroundProcess, agent_label, foreground_job, identify_agent,
    identify_agent_in_job, parse_agent_label,
};
pub use manifest::{
    DetectionExplain, DetectionInput, EvaluatedRule, ManifestSummary, MatchedRule, RuleEvidence,
    agent_state_label, detect, detect_with_osc, explain, explain_for_label, explain_text,
    explain_with_input, manifest_summaries,
};

/// 屏幕判定出的 agent 状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AgentState {
    /// agent 已结束，输入提示可见，没有正在进行的动作。
    Idle,
    /// agent 正在处理。
    Working,
    /// agent 需要在等人工回答。
    Blocked,
    /// 普通 shell 或无法识别的程序。
    Unknown,
}

/// 屏幕判定结果与来源仲裁所需的可见证据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentDetection {
    pub state: AgentState,
    /// 当前屏幕是 agent 的历史/转录视图，不应据此更新状态。
    pub skip_state_update: bool,
    /// 当前屏幕可见空闲界面。
    pub visible_idle: bool,
    /// 当前屏幕可见需要人工输入的界面。
    pub visible_blocker: bool,
    /// 当前屏幕可见处理中的界面。
    pub visible_working: bool,
}

/// 从屏幕文本判定 agent 状态；未提供 OSC 文本。
pub fn detect_agent(agent: Option<Agent>, screen_content: &str) -> AgentDetection {
    detect_agent_with_osc(agent, screen_content, "", "")
}

/// 从屏幕文本与 OSC 标题/进度判定 agent 状态。
pub fn detect_agent_with_osc(
    agent: Option<Agent>,
    screen_content: &str,
    osc_title: &str,
    osc_progress: &str,
) -> AgentDetection {
    let Some(agent) = agent else {
        return AgentDetection {
            state: AgentState::Unknown,
            skip_state_update: false,
            visible_idle: false,
            visible_blocker: false,
            visible_working: false,
        };
    };
    manifest::detect_with_osc(
        agent,
        DetectionInput {
            screen: screen_content,
            osc_title,
            osc_progress,
        },
    )
}
