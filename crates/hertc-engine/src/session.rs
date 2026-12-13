//! 与 core 的会话连接：会话发现、hello 握手与连接错误分类。
//!
//! 本地会话走 Unix socket，远程会话走 `ssh <target> hc connect`；两者都由
//! `hc-proto` 的 endpoint 解析与 transport 实现，本模块只负责选择目标并把
//! 失败分类成用户可读的错误。

use std::ffi::OsStr;
use std::fmt;

use hc_proto::client::Client;
use hc_proto::endpoint::{self, Endpoint, Sys};
use hc_proto::hello::HelloResult;
use hc_proto::jsonrpc::RpcError;

/// 一个已完成 hello 握手的 core 会话。
#[derive(Clone)]
pub struct Connection {
    client: Client,
    session: String,
    endpoint: Endpoint,
}

impl Connection {
    /// 解析后的会话名。
    pub fn session(&self) -> &str {
        &self.session
    }

    /// 连接使用的端点。
    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// 端点的可读描述：本地 socket 路径或 ssh 目标。
    pub fn target(&self) -> String {
        describe(&self.endpoint)
    }

    /// hello 的结果。
    pub fn hello(&self) -> &HelloResult {
        self.client.hello()
    }

    /// 后续 RPC 与 attach 使用的客户端。
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// core 声明的特性列表。
    pub fn features(&self) -> &[String] {
        &self.hello().features
    }

    /// core 是否声明了该特性。
    pub fn supports_feature(&self, feature: &str) -> bool {
        self.features().iter().any(|item| item == feature)
    }

    /// core 声明的方法列表。
    pub fn methods(&self) -> &[String] {
        &self.hello().methods
    }

    /// core 是否声明了该方法。
    pub fn supports_method(&self, method: &str) -> bool {
        self.methods().iter().any(|item| item == method)
    }
}

/// 连接失败的原因。
#[derive(Debug)]
pub enum Error {
    /// 会话名或端点无法解析。
    Endpoint(RpcError),
    /// 会话不可达或握手失败。
    Connect {
        session: String,
        target: String,
        source: hc_proto::client::Error,
    },
    /// core 的协议代不受支持。
    Incompatible {
        session: String,
        target: String,
        found: u32,
        supported: u32,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Endpoint(source) => write!(f, "无法解析会话：{source}"),
            Error::Connect {
                session,
                target,
                source,
            } => write!(f, "会话 {session} 不可达（{target}）：{source}"),
            Error::Incompatible {
                session,
                target,
                found,
                supported,
            } => write!(
                f,
                "会话 {session} 协议代不兼容（{target}）：core 报 {found}，本客户端支持 {supported}"
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Endpoint(source) => Some(source),
            Error::Connect { source, .. } => Some(source),
            Error::Incompatible { .. } => None,
        }
    }
}

/// 按 `session`（`None` 用 `HC_SESSION` 或默认会话）与 `remote`（`None`
/// 走本机 socket）连接 core 并完成 hello。
///
/// 只连接，不启动 core：目标不存在时按不可达失败。
pub async fn connect(session: Option<&str>, remote: Option<&str>) -> Result<Connection, Error> {
    connect_endpoint(resolve(session, remote)?).await
}

/// 解析一次 endpoint，以便重连沿用同一个会话目标。
pub fn resolve(session: Option<&str>, remote: Option<&str>) -> Result<Endpoint, Error> {
    let env = endpoint::env_snapshot();
    endpoint::resolve(&env, session.map(OsStr::new), remote, &Sys).map_err(Error::Endpoint)
}

/// 使用已解析的 endpoint 完成连接及 hello。
pub async fn connect_endpoint(endpoint: Endpoint) -> Result<Connection, Error> {
    let (name, target) = match &endpoint {
        Endpoint::Local(local) => (local.session.clone(), describe(&endpoint)),
        Endpoint::Remote(remote) => (remote.session.clone(), describe(&endpoint)),
    };
    let client = match Client::connect(&endpoint, None).await {
        Ok(client) => client,
        Err(hc_proto::client::Error::Generation(details)) => {
            return Err(Error::Incompatible {
                session: name,
                target,
                found: details.found,
                supported: hc_proto::PROTOCOL_GENERATION,
            });
        }
        Err(source) => {
            return Err(Error::Connect {
                session: name,
                target,
                source,
            });
        }
    };
    Ok(Connection {
        client,
        session: name,
        endpoint,
    })
}

fn describe(endpoint: &Endpoint) -> String {
    match endpoint {
        Endpoint::Local(local) => format!("本地 socket {}", local.socket.display()),
        Endpoint::Remote(remote) => format!("ssh {}", remote.target),
    }
}
