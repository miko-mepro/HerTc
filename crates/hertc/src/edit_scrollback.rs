//! scrollback 编辑：把聚焦 pane 的全部历史写进临时文件。

use std::path::PathBuf;
use std::process::{Command as ProcessCommand, ExitStatus};
use std::sync::atomic::{AtomicU64, Ordering};

/// 临时文件序号，保证同一进程内多次编辑不撞名。
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 一次编辑请求：临时文件路径与要写入的文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRequest {
    /// 临时文件路径。
    pub path: PathBuf,
    /// 要写进文件的文本。
    pub text: String,
}

/// 取 `$EDITOR`；未设置或为空时为 `None`。
pub fn editor() -> Option<String> {
    std::env::var("EDITOR")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// 把 scrollback 行拼成写入临时文件的文本：行间一个换行，末尾不追加空行。
///
/// 每个元素代表 pane 的一行，行尾空白与空行按原样保留。
pub fn text(lines: &[String]) -> String {
    lines.join("\n")
}

/// 按当前进程号生成临时文件路径并拼好文本。
pub fn request(lines: &[String]) -> EditRequest {
    EditRequest {
        path: temp_path(),
        text: text(lines),
    }
}

/// 把请求的文本写入它的临时文件。
pub fn write(request: &EditRequest) -> Result<(), String> {
    std::fs::write(&request.path, &request.text).map_err(|error| {
        format!(
            "写入 scrollback 临时文件 {} 失败: {error}",
            request.path.display()
        )
    })
}

/// 用 `$EDITOR` 打开临时文件并等它退出，返回退出状态。
///
/// `$EDITOR` 未设置或进程起不来时返回带原因的 `Err`。
pub fn launch(request: &EditRequest) -> Result<ExitStatus, String> {
    let editor = editor().ok_or_else(|| "EDITOR 未设置，无法打开 scrollback".to_string())?;
    ProcessCommand::new(&editor)
        .arg(&request.path)
        .status()
        .map_err(|error| format!("启动编辑器 {editor} 失败: {error}"))
}

fn temp_path() -> PathBuf {
    let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("hertc-scrollback-{}-{id}.txt", std::process::id()))
}
