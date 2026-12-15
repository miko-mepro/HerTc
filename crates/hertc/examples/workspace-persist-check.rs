//! 验证结构持久化：重启恢复、并发冲突重放、多实例收敛、两阶段关闭。
//!
//! 用法：cargo run -p hertc --example workspace-persist-check -- <会话名>

use std::collections::BTreeMap;
use std::time::Duration;

use hertc::workspace::adopt::{self, AppStructure, Inventory, is_app_space_id};
use hertc::workspace::model::{Dir, Leaf, Node, Space, Tab, Workspace};
use hertc::workspace::sync::SharedOpKind;
use hertc::workspace::ops::{DropTarget, OpError, Target};
use hertc::workspace::state::{self, State};
use hertc_engine::document::Documents;
use hertc_engine::events::Events;
use hertc_engine::session;
use hertc_engine::terminal::Terminals;
use hc_proto::events::{ServerNotification, SubscribeParams};

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

/// 一个 app 拥有的 space/tab/pane，标签取 `label`。
fn app_structure(
    space: &str,
    tab: &str,
    pane: &str,
    terminal: &str,
    label: &str,
) -> AppStructure {
    AppStructure {
        spaces: vec![Space {
            id: space.to_string(),
            order: 0,
            label: label.to_string(),
            custom_label: true,
            cwd: Some("/srv/adopt".to_string()),
            worktree: None,
            tabs: vec![Tab {
                id: tab.to_string(),
                order: 0,
                label: "adopt-tab".to_string(),
                custom_label: false,
                zoomed: false,
                tree: Node::Leaf(Leaf {
                    pane: pane.to_string(),
                    terminal: terminal.to_string(),
                    label: None,
                    right_click_passthrough: false,
                    overlay: None,
                }),
                focus: pane.to_string(),
            }],
        }],
        named: vec![true],
        dropped_missing: 0,
        dropped_unknown: 0,
        dropped_invalid_id: 0,
        first_reason: None,
        live: Inventory::from_addresses([terminal]),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let session_name = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tui-persist".into());
    let connection = session::connect(Some(&session_name), None).await?;
    let endpoint = connection.endpoint().clone();
    let client = connection.client();
    let docs = Documents::new(client);
    let terminals = Terminals::new(client);
    let mut failures = 0;

    // 3.4 首次启动与重启恢复
    let state = State::load(&docs, "t1").await?;
    check(
        &mut failures,
        "3.4 文档不存在时用默认结构",
        state.version() == 0 && state.workspace().spaces.len() == 1,
    );
    let mut old = serde_json::to_value(state.workspace())?;
    old["spaces"][0]["tabs"][0]
        .as_object_mut()
        .unwrap()
        .remove("custom_label");
    let legacy = docs.write(state::LEGACY_DOC, old.clone(), 0).await?;
    let mut state = State::load(&docs, "t1").await?;
    let migrated = docs.read(state::DOC).await?;
    check(
        &mut failures,
        "2.1 读取缺省字段的旧 doc，按版本迁移一次",
        state.migrated()
            && migrated.value == old
            && !State::load(&docs, "t1").await?.migrated()
            && docs.read(state::LEGACY_DOC).await?.version == legacy.version,
    );
    let space = state.workspace().spaces[0].id.clone();
    let tab = state.workspace().space(&space).unwrap().tabs[0].id.clone();
    state
        .mutate(&docs, |workspace| {
            workspace.split(&space, &tab, Dir::H, "t-first-split")?;
            workspace.set_zoom(&space, &tab, true)?;
            workspace.new_tab(&space, "2", "t2")?;
            Ok(())
        })
        .await?;
    let reloaded = State::load(&docs, "t1").await?;
    let restored_zoom = reloaded
        .workspace()
        .tab(&space, &tab)
        .map(|tab| tab.zoomed)
        .unwrap_or(false);
    let restored_tabs = reloaded
        .workspace()
        .space(&space)
        .map(|space| space.tabs.iter().map(|tab| tab.order).collect::<Vec<_>>())
        .unwrap_or_default();
    check(
        &mut failures,
        "3.4 重启恢复 tab 顺序与 zoom",
        restored_zoom && restored_tabs == vec![0, 1] && reloaded.version() > 0,
    );

    // 2.3 重排写回结构文档：一次重排只写一次，重启后顺序保持
    let mut ordering = State::load(&docs, "t1").await?;
    let order_space = ordering.workspace().spaces[0].id.clone();
    ordering
        .mutate(&docs, |workspace| {
            workspace.new_space("second", "tB", Some("/worktrees/repo/b"));
            workspace.new_space("third", "tC", Some("/worktrees/repo/c"));
            Ok(())
        })
        .await?;
    let before_move = ordering.version();
    let moved = ordering
        .mutate_targets(&docs, &terminals, &[Target::Space(order_space.clone())], |workspace| {
            workspace.move_space_to(&order_space, &DropTarget::End)
        })
        .await?;
    let after_move = ordering.version();
    check(
        &mut failures,
        "2.3 一次重排只写一次文档",
        moved && after_move == before_move + 1,
    );
    let moved_ids: Vec<String> = ordering
        .workspace()
        .spaces
        .iter()
        .map(|space| space.id.clone())
        .collect();
    check(
        &mut failures,
        "2.3 重排按新顺序落盘且 order 跟着重排",
        moved_ids.len() == 3
            && moved_ids[2] == order_space
            && ordering
                .workspace()
                .spaces
                .iter()
                .map(|space| space.order)
                .eq([0, 1, 2]),
    );
    let reloaded_ids: Vec<String> = State::load(&docs, "t1")
        .await?
        .workspace()
        .spaces
        .iter()
        .map(|space| space.id.clone())
        .collect();
    check(
        &mut failures,
        "2.3 重启后顺序与重排结果一致",
        reloaded_ids == moved_ids,
    );
    let same_version = ordering.version();
    let unchanged = ordering
        .mutate_targets(&docs, &terminals, &[Target::Space(order_space.clone())], |workspace| {
            workspace.move_space_to(&order_space, &DropTarget::Before(order_space.clone()))
        })
        .await?;
    check(
        &mut failures,
        "2.3 移回原位不写文档",
        !unchanged && ordering.version() == same_version,
    );

    // 2.3 重排 tab 后重启顺序保持
    let order_tab_space = ordering.workspace().spaces[0].id.clone();
    ordering
        .mutate(&docs, |workspace| {
            workspace.new_tab(&order_tab_space, "B", "tB2")?;
            workspace.new_tab(&order_tab_space, "C", "tC2")?;
            Ok(())
        })
        .await?;
    let tab_before = ordering.version();
    let tabs_moved = ordering
        .mutate_if_changed(&docs, |workspace| {
            let tabs = &workspace
                .space(&order_tab_space)
                .ok_or_else(|| {
                    hertc::workspace::ops::OpError::SpaceNotFound(order_tab_space.clone())
                })?
                .tabs;
            let last = tabs
                .last()
                .ok_or_else(|| {
                    hertc::workspace::ops::OpError::TabNotFound(order_tab_space.clone())
                })?
                .id
                .clone();
            workspace.move_tab(&order_tab_space, &last, 0)
        })
        .await?;
    check(
        &mut failures,
        "2.3 一次 tab 重排只写一次文档",
        tabs_moved && ordering.version() == tab_before + 1,
    );
    let reloaded_tabs: Vec<u32> = State::load(&docs, "t1")
        .await?
        .workspace()
        .space(&order_tab_space)
        .map(|space| space.tabs.iter().map(|tab| tab.order).collect())
        .unwrap_or_default();
    check(
        &mut failures,
        "2.3 重启后 tab 的 order 按新顺序重排",
        reloaded_tabs == vec![0, 1, 2],
    );

    // 3.5 两个实例先后写入：后写者重读重放
    let mut first = State::load(&docs, "t1").await?;
    let mut second = State::load(&docs, "t1").await?;
    let shared_space = first.workspace().spaces[0].id.clone();
    first
        .mutate(&docs, |workspace| {
            workspace.new_space("A", "tA", Some("/worktrees/repo/a"));
            Ok(())
        })
        .await?;
    second
        .mutate(&docs, |workspace| {
            workspace.new_tab(&shared_space, "B", "tB")?;
            Ok(())
        })
        .await?;
    let merged = State::load(&docs, "t1").await?;
    let has_a = merged
        .workspace()
        .spaces
        .iter()
        .any(|space| space.label == "A");
    let has_b = merged
        .workspace()
        .space(&shared_space)
        .map(|space| space.tabs.iter().any(|tab| tab.label == "B"))
        .unwrap_or(false);
    check(
        &mut failures,
        "3.5 并发写入保留两次变更",
        has_a && has_b,
    );
    let cwd_kept = merged
        .workspace()
        .spaces
        .iter()
        .find(|space| space.label == "A")
        .and_then(|space| space.cwd.as_deref());
    check(
        &mut failures,
        "3.5 并发写入后 space 的 cwd 不丢",
        cwd_kept == Some("/worktrees/repo/a"),
    );

    // 1.3 并发重放与关闭其他 space 保留标签
    let mut stale = State::load(&docs, "t1").await?;
    let mut renaming = State::load(&docs, "t1").await?;
    let labelled_space = renaming.workspace().spaces[0].id.clone();
    let labelled_tab = renaming.workspace().space(&labelled_space).unwrap().tabs[0]
        .id
        .clone();
    renaming
        .mutate(&docs, |workspace| {
            workspace.rename_space(&labelled_space, "renamed-space")?;
            workspace.rename_tab(&labelled_space, &labelled_tab, "renamed-tab")?;
            let pane = workspace
                .tab(&labelled_space, &labelled_tab)
                .unwrap()
                .focus
                .clone();
            workspace.set_pane_label(&labelled_space, &labelled_tab, &pane, "renamed-pane")
        })
        .await?;
    // 后写者用的是旧版本，写入触发冲突重放。
    let other_space = stale
        .workspace()
        .spaces
        .iter()
        .find(|space| space.label == "A")
        .map(|space| space.id.clone())
        .expect("第二个 space");
    stale
        .mutate(&docs, |workspace| {
            workspace.new_tab(&other_space, "stale", "t-stale")?;
            Ok(())
        })
        .await?;
    let replayed = State::load(&docs, "t1").await?;
    let space_kept = replayed
        .workspace()
        .space(&labelled_space)
        .map(|space| space.label.clone())
        .unwrap_or_default();
    let tab_kept = replayed
        .workspace()
        .space(&labelled_space)
        .and_then(|space| {
            space
                .tabs
                .iter()
                .find(|tab| tab.id == labelled_tab)
                .map(|tab| (tab.label.clone(), tab.custom_label))
        });
    let labelled_pane = replayed
        .workspace()
        .tab(&labelled_space, &labelled_tab)
        .and_then(|tab| tab.tree.first_pane().map(str::to_string))
        .expect("pane");
    let pane_kept = replayed
        .workspace()
        .tab(&labelled_space, &labelled_tab)
        .and_then(|tab| tab.tree.pane_label(&labelled_pane).map(str::to_string));
    check(
        &mut failures,
        "1.3 冲突重放后 space 与 tab 标签仍在",
        space_kept == "renamed-space"
            && tab_kept.as_ref().map(|(label, custom)| (label.as_str(), *custom))
                == Some(("renamed-tab", true)),
    );
    check(
        &mut failures,
        "1.3 冲突重放后 pane 标签仍在",
        pane_kept.as_deref() == Some("renamed-pane"),
    );
    let mut closing = State::load(&docs, "t1").await?;
    closing
        .mutate(&docs, |workspace| workspace.close_space(&other_space))
        .await?;
    let closed = State::load(&docs, "t1").await?;
    let space_after = closed
        .workspace()
        .space(&labelled_space)
        .map(|space| space.label.clone())
        .unwrap_or_default();
    check(
        &mut failures,
        "1.3 关闭其他 space 后标签仍在",
        space_after == "renamed-space"
            && !closed
                .workspace()
                .spaces
                .iter()
                .any(|space| space.id == other_space),
    );

    // 3.6 文档事件收敛并保留本地焦点
    let mut local = State::load(&docs, "t1").await?;
    let local_space = local.workspace().spaces[0].id.clone();
    let local_tab = local.workspace().space(&local_space).unwrap().tabs[0].id.clone();
    let local_pane = local
        .mutate(&docs, |workspace| {
            workspace.split(&local_space, &local_tab, Dir::H, "t-local")
        })
        .await?;
    let mut events = Events::open(
        &endpoint,
        SubscribeParams {
            terminal: None,
            children_of: None,
            labels: BTreeMap::new(),
            docs: vec![state::DOC.to_string()],
        },
    )
    .await?;
    let mut remote = State::load(&docs, "t1").await?;
    remote
        .mutate(&docs, |workspace| {
            workspace.new_tab(&local_space, "from-remote", "t-remote")?;
            let first = workspace.tab(&local_space, &local_tab).unwrap()
                .tree.first_pane().unwrap().to_string();
            workspace.focus(&local_space, &local_tab, &first)?;
            Ok(())
        })
        .await?;
    let mut converged = false;
    for _ in 0..20 {
        match tokio::time::timeout(Duration::from_secs(2), events.next()).await {
            Ok(Ok(ServerNotification::Event(event))) if state::is_state_doc(&event) => {
                converged = true;
                break;
            }
            Ok(Ok(_)) => {}
            _ => break,
        }
    }
    local.reload(&docs).await?;
    let remote_tab_seen = local
        .workspace()
        .space(&local_space)
        .map(|space| space.tabs.iter().any(|tab| tab.label == "from-remote"))
        .unwrap_or(false);
    let focus_kept = local
        .workspace()
        .tab(&local_space, &local_tab)
        .map(|tab| tab.focus == local_pane)
        .unwrap_or(false);
    check(
        &mut failures,
        "3.6 收到文档事件后收敛且保留本地焦点",
        converged && remote_tab_seen && focus_kept && local.version() == remote.version(),
    );

    // 2.2 已结束的终端只需清理引用。
    let mut closing = State::load(&docs, "t1").await?;
    let close_space = closing.workspace().spaces[0].id.clone();
    let close_tab = closing.workspace().space(&close_space).unwrap().tabs[0].id.clone();
    let bad_pane = closing
        .mutate(&docs, |workspace| {
            workspace.split(&close_space, &close_tab, Dir::V, "t-missing")
        })
        .await?;
    let result =
        state::close_pane(&terminals, &docs, &mut closing, &close_space, &close_tab, &bad_pane)
            .await;
    let after = State::load(&docs, "t1").await?;
    let restored = after
        .workspace()
        .tab(&close_space, &close_tab)
        .map(|tab| {
            let mut panes = Vec::new();
            tab.tree.panes(&mut panes);
            panes.iter().any(|(pane, _)| *pane == bad_pane)
        })
        .unwrap_or(false);
    check(
        &mut failures,
        "2.2 终端已不存在时关闭仅清理引用",
        result.is_ok() && !restored,
    );

    // 2.3 app 结构采纳：重复采纳不写文档，旧实例采纳保留其他实例改动
    let address = terminals
        .run(hc_proto::terminal::RunParams {
            rm: true,
            line: Some("sleep 120".to_string()),
            ..hc_proto::terminal::RunParams::default()
        })
        .await?
        .terminal
        .address;
    let local_address = terminals
        .run(hc_proto::terminal::RunParams {
            rm: true,
            line: Some("sleep 120".to_string()),
            ..hc_proto::terminal::RunParams::default()
        })
        .await?
        .terminal
        .address;
    let app_space_id = format!("sp{:032x}", 0xad0a);
    let app_tab_id = format!("tb{:032x}", 0xad0b);
    let app_pane_id = format!("pf{:031x}", 0xad0c);
    let app_doc = serde_json::json!({"spaces": [{
        "id": app_space_id,
        "name": "adopt-space",
        "folder": "/srv/adopt",
        "tabs": [{
            "id": app_tab_id,
            "name": "adopt-tab",
            "root": {"type": "block", "id": app_pane_id, "content": {"terminal": address}},
        }],
    }]});
    let app_written = docs.write(state::APP_DOC, app_doc.clone(), 0).await?;
    let inventory = Inventory::from_addresses([address.as_str()]);
    let app = adopt::read(&docs.read(state::APP_DOC).await?.value, &inventory);
    let mut adopting = State::load(&docs, "t1").await?;
    adopting.adopt(&docs, &app).await?;
    let first = docs.read(state::DOC).await?;
    check(
        &mut failures,
        "2.3 采纳写入 app space 并同步版本",
        adopting.workspace().space(&app_space_id).is_some()
            && adopting.version() == first.version,
    );
    adopting.adopt(&docs, &app).await?;
    let second = docs.read(state::DOC).await?;
    check(
        &mut failures,
        "2.3 连续两次采纳第二次不写文档",
        second.version == first.version && adopting.version() == second.version,
    );

    let mut other = State::load(&docs, "t1").await?;
    let mut stale = State::load(&docs, "t1").await?;
    let local_space = other
        .workspace()
        .spaces
        .iter()
        .find(|space| {
            !is_app_space_id(&space.id)
                && space.tabs.iter().all(|tab| {
                    let mut panes = Vec::new();
                    tab.tree.panes(&mut panes);
                    panes.iter().all(|(_, terminal)| *terminal != address)
                })
        })
        .map(|space| space.id.clone())
        .expect("不引用 app 终端的本地 space");
    other
        .mutate(&docs, |workspace| {
            workspace.new_tab(&local_space, "stale-local", &local_address)?;
            Ok(())
        })
        .await?;
    let local_version = docs.read(state::DOC).await?.version;
    let updated = app_structure(
        &app_space_id,
        &app_tab_id,
        &app_pane_id,
        &address,
        "adopt-space-2",
    );
    stale.adopt(&docs, &updated).await?;
    let mut after = State::load(&docs, "t1").await?;
    let local_kept = after
        .workspace()
        .space(&local_space)
        .map(|space| space.tabs.iter().any(|tab| tab.label == "stale-local"))
        .unwrap_or(false);
    let app_updated = after
        .workspace()
        .space(&app_space_id)
        .map(|space| space.label.as_str())
        == Some("adopt-space-2");
    check(
        &mut failures,
        "2.3 旧实例采纳重放保留其他实例的本地改动",
        local_kept && app_updated && after.version() > local_version,
    );
    let app_read = docs.read(state::APP_DOC).await?;
    check(
        &mut failures,
        "2.1 采纳前后 herdr-app 文档与版本一致",
        app_read.value == app_doc && app_read.version == app_written.version,
    );

    let target = after.pane_target(&terminals, &app_space_id, &app_tab_id, &app_pane_id).await?;
    let mut previous_terminal = target.clone();
    let Target::Pane { created_ms: Some(timestamp), .. } = &mut previous_terminal else {
        return Err("验收终端缺少 created_ms".into());
    };
    *timestamp = timestamp.saturating_add(1);
    let before = after.version();
    let rename = |workspace: &mut hertc::workspace::model::Workspace| {
        workspace.rename_space(&app_space_id, "unexpected")
    };
    let replaced = after.mutate_targets(&docs, &terminals, &[previous_terminal], rename).await;
    check(
        &mut failures,
        "2.1 终端地址相同而创建时间变化时拒绝操作",
        matches!(replaced, Err(state::Error::Op(OpError::TargetChanged(_))))
            && docs.read(state::DOC).await?.version == before,
    );
    let mut writer = State::load(&docs, "t1").await?;
    writer.mutate(&docs, |workspace| {
        let mut moved = workspace.space_mut(&app_space_id).unwrap().tabs.remove(0);
        let tabs = &mut workspace.space_mut(&local_space).unwrap().tabs;
        moved.order = tabs.len() as u32;
        tabs.push(moved);
        workspace.close_space(&app_space_id)?;
        Ok(())
    }).await?;
    let moved = after.mutate_targets(&docs, &terminals, &[target], |_| Ok(())).await;
    check(
        &mut failures,
        "2.1 tab 换父级时拒绝旧目标",
        matches!(moved, Err(state::Error::Op(OpError::TargetChanged(_))))
            && docs.read(state::DOC).await?.version == writer.version(),
    );
    writer.mutate(&docs, |workspace| {
        let tab = workspace.tab_mut(&local_space, &app_tab_id).unwrap();
        let Node::Leaf(leaf) = &mut tab.tree else { unreachable!() };
        leaf.terminal.clone_from(&local_address);
        Ok(())
    }).await?;
    let forgotten = state::forget_pane(
        &docs, &mut after, &local_space, &app_tab_id, &app_pane_id, &address,
    ).await?;
    check(
        &mut failures,
        "2.1 旧终端结束时保留新引用并收敛内存版本",
        !forgotten && after.version() == writer.version()
            && after.workspace().tab(&local_space, &app_tab_id).unwrap()
                .tree.terminal(&app_pane_id) == Some(local_address.as_str()),
    );

    // 1.1/3.2 待同步操作：旧状态可读、同次 CAS、确认只移除精确项、容量失败不丢已提交项。
    let legacy_ws: Workspace = serde_json::from_value(serde_json::json!({
        "schema": 1,
        "spaces": [{
            "id": "sp-1", "order": 0, "label": "1",
            "tabs": [{
                "id": "tab-1", "order": 0, "label": "1", "zoomed": false,
                "tree": {"leaf": {"pane": "pane-1", "terminal": "t-old"}},
                "focus": "pane-1"
            }]
        }]
    }))?;
    check(
        &mut failures,
        "1.1 旧状态缺少待同步字段时按空读取",
        legacy_ws.pending_shared.is_empty()
            && legacy_ws.pending_close.is_empty()
            && legacy_ws.shared_seq.is_none()
            && !legacy_ws.shared_initialized
            && legacy_ws.shared_names.is_empty(),
    );
    let fresh_space = format!("sp{:032x}", 0xbeef01u32);
    let fresh_tab = format!("tb{:032x}", 0xbeef02u32);
    let mut fresh = Workspace::with_terminal_in(&address, &fresh_space, &fresh_tab);
    fresh.shared_names.insert(fresh_space.clone(), String::new());
    fresh.shared_names.insert(fresh_tab.clone(), String::new());
    let doc_now = docs.read(state::DOC).await?;
    docs.write(state::DOC, serde_json::to_value(&fresh)?, doc_now.version).await?;
    let mut queued = State::load(&docs, "t1").await?;
    queued
        .enqueue_ops(
            &docs,
            vec![
                SharedOpKind::Where {
                    terminal: "t-where-a".to_string(),
                    value: "core / 1".to_string(),
                    before: None,
                },
                SharedOpKind::Where {
                    terminal: "t-where-b".to_string(),
                    value: "core / 2".to_string(),
                    before: None,
                },
            ],
        )
        .await?;
    let reloaded = State::load(&docs, "t1").await?;
    check(
        &mut failures,
        "1.1 待同步操作随本地变更同次 CAS 持久化",
        reloaded.workspace().pending_shared.len() == 2
            && reloaded.workspace().pending_where_ops() == 2,
    );
    let first = reloaded.workspace().pending_shared[0].clone();
    let resolved = vec![first.clone()];
    let current = docs.read(state::DOC).await?;
    let mut latest: Workspace = serde_json::from_value(current.value.clone())?;
    latest.remove_resolved_ops(&resolved);
    docs.write(state::DOC, serde_json::to_value(&latest)?, current.version).await?;
    let after_confirm = State::load(&docs, "t1").await?;
    check(
        &mut failures,
        "3.2 确认只移除精确序号与内容的旧操作，不吞后续操作",
        after_confirm.workspace().pending_shared.len() == 1
            && matches!(
                &after_confirm.workspace().pending_shared[0].kind,
                SharedOpKind::Where { terminal, .. } if terminal == "t-where-b"
            ),
    );
    let before_capacity = docs.read(state::DOC).await?;
    let huge = serde_json::json!({
        "schema": 1,
        "spaces": [],
        "pad": "x".repeat(1024 * 1024 + 16),
    });
    let capacity_failed = docs.write(state::DOC, huge, before_capacity.version).await.is_err();
    let after_capacity = State::load(&docs, "t1").await?;
    check(
        &mut failures,
        "1.1 容量失败不丢已提交的待同步项",
        capacity_failed && after_capacity.workspace().pending_shared.len() == 1,
    );

    // 3.2 并发 CAS 冲突重放不重复排队同一改名。
    let current = docs.read(state::DOC).await?;
    let mut reset = fresh.clone();
    reset.pending_shared.clear();
    reset.shared_seq = None;
    docs.write(state::DOC, serde_json::to_value(&reset)?, current.version).await?;
    let mut first_state = State::load(&docs, "t1").await?;
    let mut second_state = State::load(&docs, "t1").await?;
    first_state
        .mutate(&docs, |workspace| {
            workspace.rename_space(&fresh_space, "same-name")?;
            Ok(())
        })
        .await?;
    second_state
        .mutate(&docs, |workspace| {
            workspace.rename_space(&fresh_space, "same-name")?;
            Ok(())
        })
        .await?;
    let merged = State::load(&docs, "t1").await?;
    let rename_ops = merged
        .workspace()
        .pending_shared
        .iter()
        .filter(|op| matches!(op.kind, SharedOpKind::RenameSpace { .. }))
        .count();
    check(
        &mut failures,
        "1.1 并发冲突重放后同一改名不重复排队",
        rename_ops == 1
            && merged
                .workspace()
                .pending_shared
                .iter()
                .any(|op| matches!(&op.kind, SharedOpKind::RenameSpace { name, .. } if name == "same-name")),
    );

    // 4.1 自然结束路径把确认失效的共享引用加入清理操作。
    let current = docs.read(state::DOC).await?;
    let mut ended_ws = fresh.clone();
    ended_ws.pending_shared.clear();
    ended_ws.shared_seq = None;
    docs.write(state::DOC, serde_json::to_value(&ended_ws)?, current.version).await?;
    let mut ended_state = State::load(&docs, "t1").await?;
    let ended_pane = ended_state.workspace().spaces[0].tabs[0].focus.clone();
    let removed = state::forget_pane(
        &docs,
        &mut ended_state,
        &fresh_space,
        &fresh_tab,
        &ended_pane,
        &address,
    )
    .await?;
    let close_queued = ended_state.workspace().pending_shared.iter().any(|op| {
        matches!(&op.kind, SharedOpKind::Close { members }
            if members.iter().any(|member| member.terminal == address))
    });
    check(
        &mut failures,
        "4.1 自然结束只清理确认失效的 terminal 引用",
        removed && close_queued,
    );

    for terminal in [&address, &local_address] {
        if let Err(error) = terminals.kill(terminal).await
            && !error.is_not_found()
        {
            return Err(error.into());
        }
    }

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
    Ok(())
}
