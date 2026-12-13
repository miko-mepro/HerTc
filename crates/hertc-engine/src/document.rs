//! 文档读取与带版本的写入。

use std::borrow::Cow;

use serde_json::Value;

use hc_proto::client::{CallError, Client};
use hc_proto::doc::{DocGetParams, DocGetResult, DocSetParams, DocSetResult};
use hc_proto::jsonrpc::error_kind;

/// 文档操作失败。
#[derive(Debug)]
pub enum Error {
    /// core 返回的调用错误。
    Call(CallError),
    /// 版本已变：调用方必须重新读取后重放变换。
    Conflict,
    /// 变换函数拒绝了当前内容。
    Transform(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Call(e) => write!(f, "文档调用失败：{e}"),
            Error::Conflict => write!(f, "文档版本已变化：重新读取后重放变换"),
            Error::Transform(reason) => write!(f, "文档变换被拒绝：{reason}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Call(e) => Some(e),
            _ => None,
        }
    }
}

/// 文档相关方法。
pub struct Documents<'a> {
    client: Cow<'a, Client>,
}

impl Documents<'static> {
    pub fn owned(client: Client) -> Self {
        Self { client: Cow::Owned(client) }
    }
}

impl<'a> Documents<'a> {
    pub fn new(client: &'a Client) -> Self {
        Documents { client: Cow::Borrowed(client) }
    }

    pub async fn read(&self, name: &str) -> Result<DocGetResult, CallError> {
        self.client
            .doc_get(DocGetParams {
                name: name.to_string(),
                on: None,
            })
            .await
    }

    /// 带版本的写入；版本必须是最近一次读取的结果。
    pub async fn write(
        &self,
        name: &str,
        value: Value,
        version: u64,
    ) -> Result<DocSetResult, CallError> {
        self.client
            .doc_set(DocSetParams {
                name: name.to_string(),
                on: None,
                value,
                version,
            })
            .await
    }

    /// 读 → 变换 → CAS 写。冲突返回 `Error::Conflict`，不重试。
    pub async fn update<F>(&self, name: &str, transform: F) -> Result<DocSetResult, Error>
    where
        F: FnOnce(&Value) -> Result<Value, String>,
    {
        let current = self.read(name).await.map_err(Error::Call)?;
        let value = transform(&current.value).map_err(Error::Transform)?;
        self.write(name, value, current.version)
            .await
            .map_err(|e| {
                if e.is_kind(error_kind::CONFLICT) {
                    Error::Conflict
                } else {
                    Error::Call(e)
                }
            })
    }
}
