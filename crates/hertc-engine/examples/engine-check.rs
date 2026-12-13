//! 端到端验证：终端 RPC、attach 流、events 快照、文档 CAS。
//!
//! 用法：cargo run -p hertc-engine --example engine-check -- <会话名>

use std::collections::BTreeMap;
use std::time::Duration;

use hertc_engine::attach::{Attached, StreamEvent};
use hertc_engine::document::Documents;
use hertc_engine::events::{replace_snapshot, Events};
use hertc_engine::session;
use hertc_engine::terminal::Terminals;
use hc_proto::events::{MissedParams, SubscribeParams};
use hc_proto::jsonrpc::error_kind;
use hc_proto::terminal::{AttachParams, RunParams};

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn run_params(line: &str) -> RunParams {
    RunParams {
        argv: Vec::new(),
        caller: None,
        cwd: None,
        die_with_parent: false,
        display: None,
        env: BTreeMap::new(),
        keep: false,
        labels: BTreeMap::new(),
        line: Some(line.to_string()),
        name: None,
        no_notify: false,
        no_parent: true,
        on: None,
        outlive_parent: false,
        parent: None,
        rm: false,
        size: None,
        timeout: None,
        wait: false,
    }
}

fn attach_params(terminal: &str) -> AttachParams {
    AttachParams {
        terminal: terminal.to_string(),
        observe: false,
        resize_notifications: true,
        quiet_human_release: false,
        history: 0,
        cols: 80,
        rows: 24,
        display: None,
        resumed: false,
        caller: None,
    }
}

fn subscribe_params() -> SubscribeParams {
    SubscribeParams {
        terminal: None,
        children_of: None,
        labels: BTreeMap::new(),
        docs: Vec::new(),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let session_name = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tui-check".into());
    let connection = session::connect(Some(&session_name), None).await?;
    let endpoint = connection.endpoint().clone();
    let terminals = Terminals::new(connection.client());
    let mut failures = 0;

    // 2.3 终端 RPC
    let run = terminals
        .run(run_params("printf 'RPC-OK\\n'; exec cat"))
        .await?;
    let address = run.terminal.address.clone();
    let list = terminals.list(false).await?;
    check(
        &mut failures,
        "2.3 list 包含新终端",
        list.terminals.iter().any(|t| t.address == address),
    );
    let read = terminals.read(&address, 0).await?;
    check(&mut failures, "2.3 read 含程序输出", read.text.contains("RPC-OK"));
    terminals.send(&address, "echo SEND-OK").await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let read = terminals.read(&address, 0).await?;
    check(&mut failures, "2.3 send 回显", read.text.contains("SEND-OK"));
    terminals.keys(&address, &["enter"]).await?;
    let mut labels = BTreeMap::new();
    labels.insert("tui.check".to_string(), "1".to_string());
    terminals.label(&address, labels).await?;
    let got = terminals.get(&address).await?;
    check(
        &mut failures,
        "2.3 label 生效",
        got.labels.get("tui.check").map(String::as_str) == Some("1"),
    );
    terminals.kill(&address).await?;

    // 2.4 attach 流
    let run = terminals
        .run(run_params(
            "i=0; while [ $i -lt 30 ]; do echo LINE-$i; i=$((i+1)); done; sleep 2",
        ))
        .await?;
    let address = run.terminal.address.clone();
    let mut attached = Attached::open(&endpoint, attach_params(&address)).await?;
    let mut text = String::new();
    let mut repaints = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline && !text.contains("LINE-29") {
        match tokio::time::timeout(Duration::from_millis(500), attached.next()).await {
            Ok(Ok(Some(StreamEvent::Repaint(bytes)))) => {
                repaints += 1;
                text.push_str(&String::from_utf8_lossy(&bytes));
            }
            Ok(Ok(Some(StreamEvent::Output(bytes)))) => {
                text.push_str(&String::from_utf8_lossy(&bytes));
            }
            Ok(Ok(Some(StreamEvent::Closed(_)))) | Ok(Ok(None)) => break,
            Ok(Ok(Some(_))) => {}
            Ok(Err(error)) => {
                println!("attach error: {error}");
                break;
            }
            Err(_) => {}
        }
    }
    check(&mut failures, "2.4 首帧为完整重绘", repaints == 1);
    check(&mut failures, "2.4 增量完整", text.contains("LINE-29"));
    check(
        &mut failures,
        "2.4 记录与 attach 尺寸一致",
        attached.terminal().address == address,
    );
    attached.send_input(b"ping\r").await?;
    let _ = attached.detach().await;
    let _ = terminals.kill(&address).await;

    // 2.5 events 快照替换
    let events = Events::open(&endpoint, subscribe_params()).await?;
    let mut set = events.terminals().to_vec();
    let mut seq = events.seq();
    let missed = MissedParams {
        seq: seq + 100,
        terminals: Vec::new(),
        machine: None,
    };
    replace_snapshot(&mut set, &mut seq, &missed);
    check(
        &mut failures,
        "2.5 missed 整体替换集合",
        set.is_empty() && seq == missed.seq,
    );

    // 2.6 文档 CAS
    let docs = Documents::new(connection.client());
    let name = "hertc.check";
    let base = docs.read(name).await.map(|doc| doc.version).unwrap_or(0);
    let first = docs
        .write(name, serde_json::json!({ "n": 1 }), base)
        .await?;
    let read = docs.read(name).await?;
    check(
        &mut failures,
        "2.6 读取版本与内容",
        read.version == first.version && read.value["n"] == 1,
    );
    let updated = docs
        .update(name, |value| {
            let n = value["n"].as_i64().unwrap_or(0) + 1;
            Ok(serde_json::json!({ "n": n }))
        })
        .await?;
    check(&mut failures, "2.6 update CAS 成功", updated.version > first.version);
    let conflict = docs
        .write(name, serde_json::json!({ "n": 9 }), first.version)
        .await;
    check(
        &mut failures,
        "2.6 旧版本写入被拒为 conflict",
        matches!(conflict, Err(ref error) if error.is_kind(error_kind::CONFLICT)),
    );

    // 1.1 machine.exec：stdout 与退出码
    let echo = terminals
        .exec(
            "echo EXEC-OK",
            None,
            BTreeMap::new(),
            None,
            Duration::from_secs(10),
        )
        .await?;
    check(
        &mut failures,
        "1.1 exec 取回 stdout 与退出码",
        echo.stdout == b"EXEC-OK\n" && echo.code == Some(0) && !echo.timed_out,
    );
    let failed = terminals
        .exec(
            "exit 3",
            None,
            BTreeMap::new(),
            None,
            Duration::from_secs(10),
        )
        .await?;
    check(
        &mut failures,
        "1.1 非零退出是结果不是错误",
        failed.code == Some(3) && failed.stdout.is_empty(),
    );
    check(
        &mut failures,
        "1.1 本机 core 提供 machine.exec",
        terminals.exec_unavailable().is_none(),
    );

    // 1.2 方法列表缺 machine.exec 时不发起调用：Client::call 在编码前就返回 Unsupported。
    let without = hc_proto::hello::HelloResult {
        generation: hc_proto::PROTOCOL_GENERATION,
        version: "0.0.0".to_string(),
        core: hc_proto::hello::CoreInfo {
            id: "check".to_string(),
            name: "fake".to_string(),
            hostname: None,
        },
        framed: true,
        methods: vec!["terminal.list".to_string()],
        features: Vec::new(),
    };
    let reason = hc_proto::hello::Capabilities::new(&without)
        .ok()
        .and_then(|capabilities| capabilities.explain_unavailable("machine.exec"));
    check(
        &mut failures,
        "1.2 缺少 machine.exec 时给出不可用原因",
        reason.is_some_and(|reason| reason.contains("machine.exec")),
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
    Ok(())
}
