//! 验证 `file.read`、`file.write`、`file.edit` 的类型化封装。
//!
//! 用法：cargo run -p hertc-engine --example file-check

use hc_proto::client::CallError;
use hertc_engine::file::{Edit, File, FileCall};
use hertc_engine::session;
use serde_json::Value;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

/// core 未提供方法时的桩：每次调用都按 `Unsupported` 失败。
struct Unsupported {
    reason: String,
}

impl FileCall for Unsupported {
    async fn call(&self, method: &'static str, _params: Option<Value>) -> Result<Value, CallError> {
        Err(CallError::Unsupported {
            method: method.to_owned(),
            reason: self.reason.clone(),
        })
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut failures = 0;

    // 1.2 core 不提供 file.read：错误文本含方法名与 core 给出的原因。
    let reason = "core stub does not offer `file.read`";
    let stub = Unsupported {
        reason: reason.to_owned(),
    };
    match File::new(&stub).read("/unused", None).await {
        Err(error) => {
            let text = error.to_string();
            check(
                &mut failures,
                "1.2 unavailable 错误码",
                error.is_kind("unavailable"),
            );
            check(
                &mut failures,
                "1.2 unavailable 文本含方法名与原因",
                text.contains("file.read") && text.contains(reason),
            );
        }
        Ok(_) => {
            check(&mut failures, "1.2 unavailable 错误码", false);
            check(&mut failures, "1.2 unavailable 文本含方法名与原因", false);
        }
    }

    let connection = session::connect(None, None).await?;
    let files = File::new(connection.client());

    let dir = std::env::temp_dir().join(format!("hertc-file-check-{}", std::process::id()));
    let path = dir.join("nested/note.txt");
    let path = path.to_str().ok_or("临时路径不是 UTF-8")?;

    // 1.3 写入：core 建缺失的父目录，返回绝对路径与字节数。
    let text = "alpha\nbeta\ngamma\n";
    let written = files.write(path, text, None).await?;
    check(
        &mut failures,
        "1.3 写入返回绝对路径与字节数",
        written.path == path && written.bytes == text.len(),
    );
    let read = files.read(path, None).await?;
    check(
        &mut failures,
        "1.3 读回全文与行号",
        read.text == text && read.first == 1 && read.last == 3 && read.lines == 3,
    );

    // 1.3 精确替换：唯一命中后按原文替换。
    let replaced = files
        .edit(
            path,
            &[Edit {
                old: "beta".to_owned(),
                new: "BETA".to_owned(),
            }],
            None,
        )
        .await?;
    let read = files.read(path, None).await?;
    check(
        &mut failures,
        "1.3 精确替换成功",
        replaced.bytes == text.len() && read.text == "alpha\nBETA\ngamma\n",
    );

    // 1.3 old 不唯一：报 edit_failed，且文件保持原样。
    files.write(path, "same\nsame\n", None).await?;
    let duplicate = files
        .edit(
            path,
            &[Edit {
                old: "same".to_owned(),
                new: "once".to_owned(),
            }],
            None,
        )
        .await;
    match duplicate {
        Err(error) => check(
            &mut failures,
            "1.3 old 不唯一报 edit_failed",
            error.is_kind("edit_failed") && error.to_string().contains("2 times"),
        ),
        Ok(_) => check(&mut failures, "1.3 old 不唯一报 edit_failed", false),
    }
    let read = files.read(path, None).await?;
    check(
        &mut failures,
        "1.3 替换失败不重试成整文件覆盖",
        read.text == "same\nsame\n",
    );

    // 1.3 文件不存在：报 not_found 并带路径。
    let missing = dir.join("nested/missing.txt");
    let missing = missing.to_str().ok_or("临时路径不是 UTF-8")?;
    match files.read(missing, None).await {
        Err(error) => check(
            &mut failures,
            "1.3 文件不存在报 not_found",
            error.is_kind("not_found") && error.to_string().contains(missing),
        ),
        Ok(_) => check(&mut failures, "1.3 文件不存在报 not_found", false),
    }

    // 1.3 非文本文件：报 not_text，不把二进制当文本返回。
    let binary = dir.join("nested/binary.bin");
    std::fs::write(&binary, [0xff_u8, 0xfe, 0x00, 0x01])?;
    let binary = binary.to_str().ok_or("临时路径不是 UTF-8")?;
    match files.read(binary, None).await {
        Err(error) => check(
            &mut failures,
            "1.3 非文本文件报 not_text",
            error.is_kind("not_text"),
        ),
        Ok(result) => {
            check(&mut failures, "1.3 非文本文件报 not_text", false);
            println!(
                "binary read unexpectedly returned {} bytes",
                result.text.len()
            );
        }
    }

    std::fs::remove_dir_all(&dir)?;
    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
    Ok(())
}
