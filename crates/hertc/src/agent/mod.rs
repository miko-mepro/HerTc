//! Agent 信号：身份与状态判定、OSC 采集、仲裁与结果板。

pub mod aggregate;
pub mod arbiter;
pub mod board;
pub mod detect;
pub mod osc;
pub mod view;
mod view_eval;

pub use board::{AgentBoard, Attention, PaneAgent};
pub use detect::{Detection, TextSource, foreground_agent, self_report, self_report_state};
pub use osc::AgentOscTracker;
