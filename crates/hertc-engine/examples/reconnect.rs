//! 重连验证：连上后打开终端流并订阅 events，断线后按退避重连，
//! 重新订阅并重新打开终端流。
//!
//! 用法：cargo run -p hertc-engine --example reconnect -- <会话名>

use std::collections::BTreeMap;
use std::time::Duration;

use hertc_engine::attach::{Attached, StreamEvent};
use hertc_engine::events::Events;
use hertc_engine::reconnect::{Attempt, Reconnect};
use hertc_engine::terminal::Terminals;
use hc_proto::events::SubscribeParams;
use hc_proto::terminal::{AttachParams, RunParams};

fn run_params() -> RunParams {
    RunParams {
        argv: Vec::new(),
        caller: None,
        cwd: None,
        die_with_parent: false,
        display: None,
        env: BTreeMap::new(),
        keep: false,
        labels: BTreeMap::new(),
        line: Some("exec cat".to_string()),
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

#[tokio::main]
async fn main() {
    let session = std::env::args().nth(1).unwrap_or_else(|| "tui-reconnect".into());
    let mut reconnect = Reconnect::new(Some(session), None);
    let mut ready = 0;

    loop {
        match reconnect.attempt().await {
            Attempt::Ready(connection) => {
                ready += 1;
                println!("READY {ready} session={}", connection.session());
                let endpoint = connection.endpoint().clone();
                let terminals = Terminals::new(connection.client());

                let live = terminals
                    .list(false)
                    .await
                    .map(|list| list.terminals)
                    .unwrap_or_default();
                let address = match live.first() {
                    Some(terminal) => terminal.address.clone(),
                    None => match terminals.run(run_params()).await {
                        Ok(run) => run.terminal.address,
                        Err(error) => {
                            println!("RUN FAILED {error}");
                            continue;
                        }
                    },
                };

                match Attached::open(&endpoint, attach_params(&address)).await {
                    Ok(mut attached) => {
                        let painted = tokio::time::timeout(
                            Duration::from_secs(3),
                            attached.next(),
                        )
                        .await;
                        match painted {
                            Ok(Ok(Some(StreamEvent::Repaint(bytes)))) => {
                                println!("REATTACHED {address} bytes={}", bytes.len())
                            }
                            other => println!("REATTACHED {address} first={other:?}"),
                        }
                        let _ = attached.detach().await;
                    }
                    Err(error) => println!("ATTACH FAILED {address} {error}"),
                }

                let params = SubscribeParams {
                    terminal: None,
                    children_of: None,
                    labels: BTreeMap::new(),
                    docs: Vec::new(),
                };
                match Events::open(&endpoint, params).await {
                    Ok(mut events) => {
                        println!("SUBSCRIBED terminals={}", events.terminals().len());
                        while events.next().await.is_ok() {}
                        println!("DISCONNECTED");
                    }
                    Err(error) => println!("SUBSCRIBE FAILED {error}"),
                }
            }
            Attempt::Waiting {
                attempt,
                delay,
                error,
            } => {
                println!("RETRY {attempt} in {delay:?}: {error}");
                tokio::time::sleep(delay).await;
            }
        }
    }
}
