//! 断线重连：固定会话、指数退避，成功即清零。

use std::time::Duration;

use hc_proto::endpoint::Endpoint;

use crate::session::{self, Connection};

/// 退避上限。
const MAX_DELAY: Duration = Duration::from_secs(8);

/// 一次连接的尝试结果。
pub enum Attempt {
    /// 连上并完成 hello。
    Ready(Connection),
    /// 失败；调用方等待 `delay` 后再次调用 [`Reconnect::attempt`]。
    Waiting {
        attempt: u32,
        delay: Duration,
        error: session::Error,
    },
}

/// 一个会话的重连器。
pub struct Reconnect {
    target: Target,
    attempt: u32,
}

enum Target {
    Arguments {
        session: Option<String>,
        remote: Option<String>,
    },
    Resolved(Endpoint),
}

impl Reconnect {
    /// `session` 与 `remote` 的含义同 [`session::connect`]。
    pub fn new(session: Option<String>, remote: Option<String>) -> Self {
        Self {
            target: Target::Arguments { session, remote },
            attempt: 0,
        }
    }

    /// 重连时沿用同一解析结果。
    pub fn for_endpoint(endpoint: Endpoint) -> Self {
        Self {
            target: Target::Resolved(endpoint),
            attempt: 0,
        }
    }

    /// 尝试连接一次。成功时清零退避，失败时返回下一次等待时间。
    pub async fn attempt(&mut self) -> Attempt {
        let result = match &self.target {
            Target::Arguments { session, remote } => {
                session::connect(session.as_deref(), remote.as_deref()).await
            }
            Target::Resolved(endpoint) => session::connect_endpoint(endpoint.clone()).await,
        };
        match result {
            Ok(connection) => {
                self.attempt = 0;
                Attempt::Ready(connection)
            }
            Err(error) => {
                let delay = self.failed();
                Attempt::Waiting {
                    attempt: self.attempt,
                    delay,
                    error,
                }
            }
        }
    }

    /// 清零退避，下一次 `attempt` 从最短等待开始。
    pub fn reset(&mut self) {
        self.attempt = 0;
    }

    /// 连接后的同步失败也按相同的规则等待下一次尝试。
    pub fn failed(&mut self) -> Duration {
        self.attempt = self.attempt.saturating_add(1);
        delay(self.attempt)
    }
}

fn delay(attempt: u32) -> Duration {
    let shift = attempt.clamp(1, 6) - 1;
    let millis = 250u64.saturating_mul(1u64 << shift);
    Duration::from_millis(millis).min(MAX_DELAY)
}
