//! core 会话、RPC、attach、events、文档 CAS 与重连。
//!
//! 本 crate 不依赖任何 UI：输入是调用与字节流，输出是事件与快照。

pub mod attach;
pub mod document;
pub mod events;
pub mod file;
pub mod reconnect;
/// 与 core 的会话连接。
pub mod session;
pub mod terminal;
