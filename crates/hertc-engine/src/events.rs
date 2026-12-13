//! events 订阅：用 `hc_proto::inventory::Inventory` 归约事件流。
//!
//! 订阅回复的快照初始化 inventory；`created`/`restarted`/`removed`/
//! `status`/`turn`/`title`/`foreground`/`size`/`finished` 等事件按 seq
//! 落到终端记录，`missed` 整体替换。每条通知的归约结果保留在
//! [`Events::last_effect`]，供调用方观察 `resync`/`malformed`。

use hc_proto::endpoint::Endpoint;
use hc_proto::events::{ServerNotification, SubscribeParams};
use hc_proto::inventory::{Effect, Inventory};
use hc_proto::subscribe::{SubscribeError, Subscription};
use hc_proto::terminal::Terminal;

/// 一条 events 订阅；终端集合与序号由 [`Inventory`] 维护。
pub struct Events {
    subscription: Subscription,
    inventory: Inventory,
    last_effect: Effect,
}

impl Events {
    /// 连接 endpoint 并建立 events 订阅，用订阅回复中的快照初始化 inventory。
    pub async fn open(
        endpoint: &Endpoint,
        params: SubscribeParams,
    ) -> Result<Events, SubscribeError> {
        let mut inventory = Inventory::for_subscription(&params);
        let subscription = Subscription::connect(endpoint, None, &params).await?;
        let snapshot = subscription.snapshot();
        let last_effect = inventory.replace(snapshot.seq, snapshot.terminals.clone());
        Ok(Events {
            subscription,
            inventory,
            last_effect,
        })
    }

    /// 当前已应用的序号。
    pub fn seq(&self) -> u64 {
        self.inventory.seq()
    }

    /// 归约后的终端集合（按快照顺序，其后为创建顺序）。
    pub fn terminals(&self) -> Vec<Terminal> {
        self.inventory.ordered_terminals().cloned().collect()
    }

    /// 归约器本身；检测直接读它的记录。
    pub fn inventory(&self) -> &Inventory {
        &self.inventory
    }

    /// 最近一条通知的归约结果，含 `snapshot`/`resync`/`malformed` 标记。
    pub fn last_effect(&self) -> &Effect {
        &self.last_effect
    }

    /// 事件流出现过缺口或 malformed 事件，直到下一次整体替换前为 `true`。
    pub fn is_stale(&self) -> bool {
        self.inventory.is_stale()
    }

    /// 下一条通知。
    /// 收到 `missed` 时整体替换 inventory；收到序号不前进的 `event` 时跳过
    /// 并继续读下一条。每条返回的通知都已应用到 inventory，归约结果见
    /// [`Events::last_effect`]。
    pub async fn next(&mut self) -> Result<ServerNotification, SubscribeError> {
        loop {
            let notification = self.subscription.recv().await?;
            match apply_notification(&mut self.inventory, &notification) {
                Some(effect) => {
                    self.last_effect = effect;
                    return Ok(notification);
                }
                None => continue,
            }
        }
    }
}

/// 把一条通知应用到 inventory；序号不前进的 `event` 返回 `None`。
fn apply_notification(
    inventory: &mut Inventory,
    notification: &ServerNotification,
) -> Option<Effect> {
    match notification {
        ServerNotification::Missed(missed) => Some(inventory.missed(missed)),
        ServerNotification::Event(event) if event.seq <= inventory.seq() => None,
        ServerNotification::Event(event) => Some(inventory.apply(event)),
        ServerNotification::Heartbeat(heartbeat) => Some(inventory.heartbeat(heartbeat)),
    }
}

/// 用 `missed` 快照整体替换终端集合与序号。
pub fn replace_snapshot(
    terminals: &mut Vec<Terminal>,
    seq: &mut u64,
    missed: &hc_proto::events::MissedParams,
) {
    *terminals = missed.terminals.clone();
    *seq = missed.seq;
}

#[cfg(test)]
mod tests {
    use super::*;
    use hc_proto::events::{EventParams, HeartbeatParams, MissedParams};
    use serde_json::{Value, json};

    fn terminal(address: &str, state: &str) -> Terminal {
        serde_json::from_value(json!({
            "address": address,
            "labels": {},
            "argv": ["sh"],
            "cwd": "/work",
            "state": state,
            "created_ms": 1,
            "screen": "exact",
            "cols": 80,
            "rows": 24,
        }))
        .expect("terminal record")
    }

    fn event(seq: u64, kind: &str, terminal: Option<&str>, data: Value) -> ServerNotification {
        ServerNotification::Event(EventParams {
            seq,
            kind: kind.into(),
            terminal: terminal.map(str::to_string),
            machine: None,
            data,
        })
    }

    fn apply(inventory: &mut Inventory, notification: &ServerNotification) -> Option<Effect> {
        apply_notification(inventory, notification)
    }

    #[test]
    fn applies_a_stream_of_events_to_their_records() {
        let mut inventory = Inventory::unfiltered();
        inventory.replace(1, vec![terminal("t1", "live")]);

        // created 落到记录。
        apply(
            &mut inventory,
            &event(2, "created", Some("t2"), json!(terminal("t2", "live"))),
        )
        .expect("created applies");
        assert_eq!(inventory.get("t2").map(|t| t.state.as_str()), Some("live"));

        // status / turn / title / foreground / size / finished 逐条落到 t1。
        apply(
            &mut inventory,
            &event(
                3,
                "status",
                Some("t1"),
                json!({"status": {"state": "working"}, "records": {}, "reported": true}),
            ),
        )
        .expect("status applies");
        assert_eq!(
            inventory
                .get("t1")
                .and_then(|t| t.status.as_ref())
                .map(|s| s.state.as_str()),
            Some("working")
        );
        assert_eq!(inventory.get("t1").map(|t| t.reported), Some(true));

        apply(
            &mut inventory,
            &event(4, "turn", Some("t1"), json!({"turn": 7})),
        )
        .expect("turn applies");
        assert_eq!(inventory.get("t1").map(|t| t.turn), Some(7));

        apply(
            &mut inventory,
            &event(5, "title", Some("t1"), json!({"title": "deploy"})),
        )
        .expect("title applies");
        assert_eq!(
            inventory.get("t1").map(|t| t.title.as_str()),
            Some("deploy")
        );

        apply(
            &mut inventory,
            &event(
                6,
                "foreground",
                Some("t1"),
                json!({"pid": 42, "name": "claude", "argv": ["claude"], "cwd": "/work"}),
            ),
        )
        .expect("foreground applies");
        assert_eq!(
            inventory
                .get("t1")
                .and_then(|t| t.foreground.as_ref())
                .map(|f| f.name.as_str()),
            Some("claude")
        );

        apply(
            &mut inventory,
            &event(7, "size", Some("t1"), json!({"cols": 100, "rows": 30})),
        )
        .expect("size applies");
        assert_eq!(
            inventory.get("t1").map(|t| (t.cols, t.rows)),
            Some((100, 30))
        );

        apply(
            &mut inventory,
            &event(
                8,
                "finished",
                Some("t1"),
                json!({"reason": "exited", "exit_code": 0, "signal": null, "finished_ms": 9}),
            ),
        )
        .expect("finished applies");
        let t1 = inventory.get("t1").expect("t1 still there");
        assert_eq!(t1.state, "finished");
        assert_eq!(t1.exit_code, Some(0));
        assert!(t1.foreground.is_none());

        // removed 让记录离开集合。
        apply(
            &mut inventory,
            &event(9, "removed", Some("t2"), Value::Null),
        )
        .expect("removed applies");
        assert!(inventory.get("t2").is_none());

        // 序号不前进的事件被跳过。
        assert!(
            apply(
                &mut inventory,
                &event(9, "title", Some("t1"), json!({"title": "stale"})),
            )
            .is_none()
        );
    }

    #[test]
    fn missed_replaces_the_whole_set() {
        let mut inventory = Inventory::unfiltered();
        inventory.replace(1, vec![terminal("t1", "live"), terminal("t2", "live")]);

        let missed = ServerNotification::Missed(MissedParams {
            seq: 20,
            terminals: vec![terminal("t3", "live")],
            machine: None,
        });
        let effect = apply(&mut inventory, &missed).expect("missed applies");

        assert!(effect.snapshot);
        assert_eq!(inventory.seq(), 20);
        assert_eq!(
            inventory.terminals().keys().cloned().collect::<Vec<_>>(),
            vec!["t3".to_string()]
        );
    }

    #[test]
    fn malformed_and_resync_are_visible() {
        let mut inventory = Inventory::unfiltered();
        inventory.replace(1, vec![terminal("t1", "live")]);

        let malformed = event(
            2,
            "status",
            Some("t1"),
            json!({"status": {"state": "working"}, "reported": true}),
        );
        let effect = apply(&mut inventory, &malformed).expect("malformed reported");
        assert!(effect.malformed);
        assert!(effect.resync);
        assert!(inventory.is_stale());
        assert_eq!(inventory.seq(), 1);

        let heartbeat = ServerNotification::Heartbeat(HeartbeatParams { seq: 9 });
        let effect = apply(&mut inventory, &heartbeat).expect("heartbeat reported");
        assert!(effect.resync);
        assert!(inventory.is_stale());
    }
}
