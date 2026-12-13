//! 浮层：文本输入、可过滤列表、状态机与三个 worktree 浮层。
//!
//! 浮层持有焦点时按键只作用于浮层；对外只暴露 [`overlay::OverlayOutcome`]。

pub mod context_menu;
pub mod global_menu;
pub mod help;
pub mod integration;
pub mod list;
pub mod navigator;
#[allow(clippy::module_inception)]
pub mod overlay;
pub mod settings;
pub mod slot;
pub mod text_input;
pub mod worktree;
