//! `file.read`、`file.write`、`file.edit` 的类型化封装。
//!
//! 三个方法都接受 `on` 指向已添加的机器；读回整文件，写入按整文件原子替换，
//! 精确替换要求每个 `old` 在调用时的文件内容里恰好出现一次且编辑区间不重叠。

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hc_proto::client::{CallError, Client};
use hc_proto::jsonrpc::RpcError;
use serde_json::{Map, Value};

const METHOD_READ: &str = "file.read";
const METHOD_WRITE: &str = "file.write";
const METHOD_EDIT: &str = "file.edit";

/// `file.*` 的调用面：生产实现是 [`Client`]，检查示例可以替换成桩。
#[allow(async_fn_in_trait)]
pub trait FileCall {
    /// 发一次 `file.*` 调用，方法与参数原样交给实现。
    async fn call(&self, method: &'static str, params: Option<Value>) -> Result<Value, CallError>;
}

impl FileCall for Client {
    async fn call(&self, method: &'static str, params: Option<Value>) -> Result<Value, CallError> {
        Client::call(self, method, params).await
    }
}

/// `file.read` 的结果：`text` 保留行尾，`first`/`last` 是给出的首末行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileReadResult {
    /// 文件里的原文行，行尾保留。
    pub text: String,
    /// 给出的第一行，从 1 起。
    pub first: usize,
    /// 给出的最后一行；小于 `first` 表示没有给出。
    pub last: usize,
    /// 文件总行数。
    pub lines: usize,
}

/// `file.write` 与 `file.edit` 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileResult {
    /// 写入的文件，绝对路径。
    pub path: String,
    /// 写入的字节数。
    pub bytes: usize,
}

/// 一次精确替换：`old` 必须在该次调用的文件内容里恰好出现一次。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// 被替换的原文。
    pub old: String,
    /// 替换成的文本。
    pub new: String,
}

/// 文件调用失败。
#[derive(Debug)]
pub enum FileError {
    /// core 返回的结构化错误，错误码经 [`FileError::kind`] 读取。
    Rpc(RpcError),
    /// core 不提供该方法：带方法名与 core 给出的原因。
    Unavailable {
        /// 缺失的方法名。
        method: &'static str,
        /// core 给出的不可用原因。
        reason: String,
    },
    /// 调用本身失败：超时、连接断开、请求过大、结果形状不符等。
    Call(CallError),
    /// 回复缺少该方法的结果字段。
    Shape {
        /// 方法名。
        method: &'static str,
        /// 缺失或类型不符的字段。
        field: &'static str,
    },
}

impl FileError {
    /// core 的错误码；客户端侧失败没有错误码。
    pub fn kind(&self) -> Option<&str> {
        match self {
            FileError::Rpc(error) => error.kind(),
            FileError::Unavailable { .. } => Some("unavailable"),
            FileError::Call(_) | FileError::Shape { .. } => None,
        }
    }

    /// `true` 表示这次失败的 core 错误码等于 `kind`。
    pub fn is_kind(&self, kind: &str) -> bool {
        self.kind() == Some(kind)
    }

    fn from_call(method: &'static str, error: CallError) -> Self {
        match error {
            CallError::Unsupported { reason, .. } => FileError::Unavailable { method, reason },
            CallError::Rpc(error) => FileError::Rpc(error),
            other => FileError::Call(other),
        }
    }
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FileError::Rpc(error) => write!(f, "{error}"),
            FileError::Unavailable { method, reason } => {
                write!(f, "`{method}` 不可用：{reason}")
            }
            FileError::Call(error) => write!(f, "{error}"),
            FileError::Shape { method, field } => {
                write!(f, "`{method}` 的回复缺少字段 {field}")
            }
        }
    }
}

impl std::error::Error for FileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FileError::Rpc(error) => Some(error),
            FileError::Call(error) => Some(error),
            FileError::Unavailable { .. } | FileError::Shape { .. } => None,
        }
    }
}

/// 文件读写方法，全部走同一条 framed 连接。
pub struct File<'a, C: FileCall = Client> {
    client: &'a C,
}

impl<'a, C: FileCall> File<'a, C> {
    pub fn new(client: &'a C) -> Self {
        Self { client }
    }

    /// 读整个文本文件；`on` 为另一台机器。
    pub async fn read(&self, path: &str, on: Option<&str>) -> Result<FileReadResult, FileError> {
        let value = self
            .client
            .call(METHOD_READ, Some(Value::Object(at(path, on))))
            .await
            .map_err(|error| FileError::from_call(METHOD_READ, error))?;
        Ok(FileReadResult {
            text: string_field(&value, METHOD_READ, "text")?,
            first: number_field(&value, METHOD_READ, "first")?,
            last: number_field(&value, METHOD_READ, "last")?,
            lines: number_field(&value, METHOD_READ, "lines")?,
        })
    }

    /// 整文件写入；core 创建缺失的父目录，已有文件保留权限位。
    pub async fn write(
        &self,
        path: &str,
        text: &str,
        on: Option<&str>,
    ) -> Result<FileResult, FileError> {
        let mut params = at(path, on);
        params.insert(
            "data".to_owned(),
            Value::String(STANDARD.encode(text.as_bytes())),
        );
        let value = self
            .client
            .call(METHOD_WRITE, Some(Value::Object(params)))
            .await
            .map_err(|error| FileError::from_call(METHOD_WRITE, error))?;
        result_fields(&value, METHOD_WRITE)
    }

    /// 精确替换：每个 `old` 必须在该次调用的文件内容里恰好出现一次，
    /// 编辑区间不得重叠；全部成功或全部不改。
    pub async fn edit(
        &self,
        path: &str,
        edits: &[Edit],
        on: Option<&str>,
    ) -> Result<FileResult, FileError> {
        let mut params = at(path, on);
        params.insert(
            "edits".to_owned(),
            Value::Array(
                edits
                    .iter()
                    .map(|edit| {
                        let mut value = Map::new();
                        value.insert("old".to_owned(), Value::String(edit.old.clone()));
                        value.insert("new".to_owned(), Value::String(edit.new.clone()));
                        Value::Object(value)
                    })
                    .collect(),
            ),
        );
        let value = self
            .client
            .call(METHOD_EDIT, Some(Value::Object(params)))
            .await
            .map_err(|error| FileError::from_call(METHOD_EDIT, error))?;
        result_fields(&value, METHOD_EDIT)
    }
}

/// `FileAt` 的公共部分：路径与目标机器；省略 `on` 即本机。
fn at(path: &str, on: Option<&str>) -> Map<String, Value> {
    let mut params = Map::new();
    params.insert("path".to_owned(), Value::String(path.to_owned()));
    if let Some(on) = on {
        params.insert("on".to_owned(), Value::String(on.to_owned()));
    }
    params
}

fn result_fields(value: &Value, method: &'static str) -> Result<FileResult, FileError> {
    Ok(FileResult {
        path: string_field(value, method, "path")?,
        bytes: number_field(value, method, "bytes")?,
    })
}

fn string_field(
    value: &Value,
    method: &'static str,
    field: &'static str,
) -> Result<String, FileError> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(FileError::Shape { method, field })
}

fn number_field(
    value: &Value,
    method: &'static str,
    field: &'static str,
) -> Result<usize, FileError> {
    value
        .get(field)
        .and_then(Value::as_u64)
        .map(|number| number as usize)
        .ok_or(FileError::Shape { method, field })
}
