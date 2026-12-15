//! 验证 `herdr-app` 结构采纳：id 形状、布局折叠、block/floating/未知节点、
//! 成员仲裁与 `apply` 的所有权规则。

use hertc::workspace::adopt::{
    is_app_pane_id, is_app_space_id, is_app_tab_id, read, AppStructure, Inventory,
};
use hertc::workspace::model::{Adoption, Dir, Leaf, Node, Rect, Space, Tab, Workspace, SCHEMA};
use hertc::workspace::sync::{self, ApplyResult, SharedOpKind};
use serde_json::{json, Value};

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

/// `prefix` + 32 位十六进制的合法 app 对象 id。
fn hex_id(prefix: &str, n: u32) -> String {
    format!("{prefix}{n:032x}")
}

fn block(id: &str, terminal: &str) -> Value {
    json!({"type": "block", "id": id, "content": {"terminal": terminal}})
}

fn weighted(mut value: Value, weight: f64) -> Value {
    value["size"] = json!({"weight": weight});
    value
}

fn row(children: Vec<Value>) -> Value {
    json!({"type": "row", "children": children})
}

fn app_space(id: &str, name: &str, folder: &str, tabs: Vec<Value>) -> Value {
    json!({"id": id, "name": name, "folder": folder, "tabs": tabs})
}

fn app_tab(id: &str, name: &str, root: Value) -> Value {
    json!({"id": id, "name": name, "root": root})
}

fn terminals(tab: &Tab) -> Vec<String> {
    let mut raw = Vec::new();
    tab.tree.panes(&mut raw);
    raw.into_iter().map(|(_, terminal)| terminal.to_string()).collect()
}

fn panes(tab: &Tab) -> Vec<(String, String)> {
    let mut raw = Vec::new();
    tab.tree.panes(&mut raw);
    raw.into_iter()
        .map(|(pane, terminal)| (pane.to_string(), terminal.to_string()))
        .collect()
}

fn leaf(pane: &str, terminal: &str) -> Node {
    Node::Leaf(Leaf {
        pane: pane.to_string(),
        terminal: terminal.to_string(),
        label: None,
        right_click_passthrough: false,
        overlay: None,
    })
}

fn local_tab(
    id: &str,
    order: u32,
    label: &str,
    custom_label: bool,
    zoomed: bool,
    tree: Node,
    focus: &str,
) -> Tab {
    Tab {
        id: id.to_string(),
        order,
        label: label.to_string(),
        custom_label,
        zoomed,
        tree,
        focus: focus.to_string(),
    }
}

fn local_space(id: &str, order: u32, label: &str, cwd: Option<&str>, tabs: Vec<Tab>) -> Space {
    Space {
        id: id.to_string(),
        order,
        label: label.to_string(),
        custom_label: false,
        cwd: cwd.map(str::to_string),
        worktree: None,
        tabs,
    }
}

fn main() {
    let mut failures = 0;

    // 1.1 冻结对外面：read / Inventory / apply。
    let inv = Inventory::from_addresses(["t1"]);
    let empty = read(&json!({"spaces": []}), &inv);
    check(
        &mut failures,
        "1.1 空文档采纳为空",
        empty.is_empty() && empty.spaces.is_empty() && empty.first_reason.is_none(),
    );
    check(
        &mut failures,
        "1.1 空采纳不改本地结构",
        empty.apply(&Workspace::with_terminal("t1")).is_none(),
    );
    check(
        &mut failures,
        "1.1 Inventory 命中与未命中",
        inv.contains("t1") && !inv.contains("t2"),
    );

    // 1.2 id 形状校验。
    let valid_space = hex_id("sp", 1);
    let valid_tab = hex_id("tb", 1);
    let valid_block = hex_id("p", 1);
    let short_space = format!("sp{}", "0".repeat(31));
    let doc = json!({"spaces": [
        app_space(
            &valid_space,
            "",
            "/work/app",
            vec![app_tab(&valid_tab, "", block(&valid_block, "t1"))],
        ),
        app_space("sp-1", "bad", "", vec![]),
        app_space(&short_space, "bad", "", vec![]),
    ]});
    let adoption = read(&doc, &inv);
    check(
        &mut failures,
        "1.2 合法样本被采纳",
        adoption.spaces.len() == 1 && adoption.spaces[0].id == valid_space,
    );
    check(
        &mut failures,
        "1.2 sp-1 与长度不符的 id 被拦下并计数",
        adoption.dropped_invalid_id == 2 && adoption.spaces.len() == 1,
    );
    check(
        &mut failures,
        "1.2 首个原因为 id 形状非法",
        adoption
            .first_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("id 形状非法")),
    );
    check(
        &mut failures,
        "1.2 三个形状函数区分命名空间",
        is_app_space_id(&valid_space)
            && is_app_tab_id(&valid_tab)
            && is_app_pane_id(&valid_block)
            && !is_app_space_id(&valid_tab)
            && !is_app_tab_id(&valid_block)
            && !is_app_pane_id("sp-1"),
    );

    // 1.3 布局折叠：1:1:2 三列与单子节点。
    let area = Rect {
        x: 0,
        y: 0,
        w: 1000,
        h: 100,
    };
    let space_id = hex_id("sp", 10);
    let tab_id = hex_id("tb", 10);
    let a = hex_id("p", 10);
    let b = hex_id("p", 11);
    let c = hex_id("p", 12);
    let root = row(vec![
        weighted(block(&a, "t1"), 1.0),
        weighted(block(&b, "t2"), 1.0),
        weighted(block(&c, "t3"), 2.0),
    ]);
    let doc = json!({"spaces": [app_space(
        &space_id,
        "",
        "",
        vec![app_tab(&tab_id, "", root)],
    )]});
    let inv = Inventory::from_addresses(["t1", "t2", "t3"]);
    let adoption = read(&doc, &inv);
    let tab = &adoption.spaces[0].tabs[0];
    check(
        &mut failures,
        "1.3 三列产生两处 split",
        tab.tree.splits(area).len() == 2,
    );
    let shape = match &tab.tree {
        Node::Split(outer) => {
            outer.dir == Dir::H
                && (outer.ratio - 0.5).abs() < 1e-6
                && matches!(
                    &*outer.a,
                    Node::Split(inner) if inner.dir == Dir::H && (inner.ratio - 0.5).abs() < 1e-6
                )
                && matches!(&*outer.b, Node::Leaf(_))
        }
        _ => false,
    };
    check(&mut failures, "1.3 结构为 ((1,1),2)", shape);
    let mut laid = Vec::new();
    tab.tree.layout(area, &mut laid);
    let widths: Vec<f32> = laid
        .iter()
        .map(|(_, rect)| rect.w as f32 / area.w as f32)
        .collect();
    let expected = [0.25f32, 0.25, 0.5];
    check(
        &mut failures,
        "1.3 三列宽度比例误差小于 1%",
        widths.len() == 3
            && widths
                .iter()
                .zip(expected)
                .all(|(width, want)| (width - want).abs() < 0.01),
    );
    let single_root = row(vec![block(&hex_id("p", 20), "t4")]);
    let single = read(
        &json!({"spaces": [app_space(
            &space_id,
            "",
            "",
            vec![app_tab(&tab_id, "", single_root)],
        )]}),
        &Inventory::from_addresses(["t4"]),
    );
    check(
        &mut failures,
        "1.3 单子节点不产生多余 split",
        matches!(single.spaces[0].tabs[0].tree, Node::Leaf(_))
            && single.spaces[0].tabs[0].tree.splits(area).is_empty(),
    );

    // 1.4 block、floating 与未知节点。
    let space_id = hex_id("sp", 30);
    let tab_id = hex_id("tb", 30);
    let pa = hex_id("p", 30);
    let pb = hex_id("p", 31);
    let pc = hex_id("p", 32);
    let unknown = json!({
        "type": "mod",
        "children": [weighted(block(&pb, "t2"), 1.0)],
    });
    let mut root = row(vec![
        weighted(block(&pa, "t1"), 1.0),
        unknown,
        weighted(block(&pc, "t3"), 1.0),
    ]);
    root["floating"] = json!([
        {"content": {"terminal": "t4"}},
        {"content": {"terminal": "t1"}},
    ]);
    let doc = json!({"spaces": [app_space(
        &space_id,
        "",
        "",
        vec![app_tab(&tab_id, "", root)],
    )]});
    let inv = Inventory::from_addresses(["t1", "t2", "t3", "t4"]);
    let adoption = read(&doc, &inv);
    let tab = &adoption.spaces[0].tabs[0];
    let terms = terminals(tab);
    check(
        &mut failures,
        "1.4 两侧 block 与未知节点的 children 都进入结果",
        terms.iter().any(|t| t == "t1")
            && terms.iter().any(|t| t == "t2")
            && terms.iter().any(|t| t == "t3"),
    );
    check(
        &mut failures,
        "1.4 floating 非重复终端追加一次",
        terms.iter().filter(|t| *t == "t4").count() == 1,
    );
    check(
        &mut failures,
        "1.4 floating 与 block 重复时只留一份",
        terms.iter().filter(|t| *t == "t1").count() == 1 && terms.len() == 4,
    );
    check(
        &mut failures,
        "1.4 三类计数",
        adoption.dropped_unknown == 1
            && adoption.dropped_missing == 0
            && adoption.dropped_invalid_id == 0,
    );
    check(
        &mut failures,
        "1.4 未知节点首个原因",
        adoption.first_reason.as_deref() == Some("未知节点类型 mod"),
    );

    // 1.5 成员仲裁：缺失终端与 finished 终端被略去。
    let space_id = hex_id("sp", 40);
    let tab_id = hex_id("tb", 40);
    let root = row(vec![
        block(&hex_id("p", 40), "t1"),
        block(&hex_id("p", 41), "t9"),
        block(&hex_id("p", 42), "t5"),
    ]);
    let inv = Inventory::from_addresses(["t1"]);
    let adoption = read(
        &json!({"spaces": [app_space(
            &space_id,
            "",
            "",
            vec![app_tab(&tab_id, "", root)],
        )]}),
        &inv,
    );
    check(
        &mut failures,
        "1.5 缺失与 finished 终端被略去，其余 pane 保留",
        terminals(&adoption.spaces[0].tabs[0]) == vec!["t1".to_string()]
            && adoption.dropped_missing == 2,
    );
    let only_missing = json!({"spaces": [app_space(
        &space_id,
        "",
        "",
        vec![app_tab(
            &tab_id,
            "",
            block(&hex_id("p", 43), "t9"),
        )],
    )]});
    let adoption = read(&only_missing, &inv);
    check(
        &mut failures,
        "1.5 只剩失效终端的 tab 被丢弃，结果为空",
        adoption.spaces.is_empty() && adoption.dropped_missing == 1,
    );

    // 1.6 apply 的所有权规则。
    let app_space_id = hex_id("sp", 50);
    let app_tab_id = hex_id("tb", 50);
    let app_pane = hex_id("p", 50);
    let closed_space_id = hex_id("sp", 51);
    let doc = json!({"spaces": [app_space(
        &app_space_id,
        "app-space",
        "/work/app",
        vec![app_tab(&app_tab_id, "app-tab", block(&app_pane, "t10"))],
    )]});
    let adoption = read(&doc, &Inventory::from_addresses(["t10"]));
    let local = Workspace {
        schema: SCHEMA,
        last_id: None,
        pending_worktree_remove: Vec::new(),
        shared_seq: None,
        pending_shared: Vec::new(),
        pending_close: Vec::new(),
        shared_initialized: false,
        shared_names: std::collections::BTreeMap::new(),
        shared_created: Default::default(),
        shared_version: None,
        spaces: vec![
            local_space(
                &app_space_id,
                0,
                "local-app",
                None,
                vec![local_tab(
                    &app_tab_id,
                    0,
                    "local-tab",
                    true,
                    true,
                    leaf("pane-app", "t10"),
                    "pane-app",
                )],
            ),
            local_space(
                "sp-1",
                1,
                "local1",
                None,
                vec![local_tab(
                    "tab-1",
                    0,
                    "1",
                    false,
                    false,
                    leaf("pane-1", "t10"),
                    "pane-1",
                )],
            ),
            local_space(
                "sp-2",
                2,
                "local2",
                None,
                vec![local_tab(
                    "tab-2",
                    0,
                    "1",
                    false,
                    false,
                    leaf("pane-2", "t11"),
                    "pane-2",
                )],
            ),
            local_space(
                &closed_space_id,
                3,
                "closed",
                None,
                vec![local_tab(
                    "tab-closed",
                    0,
                    "1",
                    false,
                    false,
                    leaf("pane-closed", "t12"),
                    "pane-closed",
                )],
            ),
        ],
        adoptions: std::collections::BTreeMap::new(),
    };
    let applied = adoption.apply(&local).expect("结构应发生变化");
    check(
        &mut failures,
        "1.6 app 覆盖本地同 id 条目的标签与 pane",
        applied.spaces.len() == 2
            && applied.spaces[0].id == app_space_id
            && applied.spaces[0].label == "app-space"
            && applied.spaces[0].tabs[0].id == app_tab_id
            && applied.spaces[0].tabs[0].label == "app-tab"
            && applied.spaces[0].tabs[0].custom_label,
    );
    check(
        &mut failures,
        "1.6 采纳 tab 沿用本地 zoomed 与首个 pane 焦点",
        applied.spaces[0].tabs[0].zoomed && applied.spaces[0].tabs[0].focus == app_pane,
    );
    check(
        &mut failures,
        "1.6 采纳 pane 引用 app 终端",
        panes(&applied.spaces[0].tabs[0]) == vec![(app_pane.clone(), "t10".to_string())],
    );
    check(
        &mut failures,
        "1.6 仅本地对象原样保留在末尾",
        applied.spaces[0].order == 0
            && applied.spaces[1].id == "sp-2"
            && applied.spaces[1].label == "local2"
            && applied.spaces[1].order == 1
            && panes(&applied.spaces[1].tabs[0])
                == vec![("pane-2".to_string(), "t11".to_string())],
    );
    check(
        &mut failures,
        "1.6 同一终端两边都有归属时移除本地那份",
        applied.spaces.iter().all(|space| space.id != "sp-1"),
    );
    check(
        &mut failures,
        "1.6 app 已关闭的同 id space 不残留",
        applied.spaces.iter().all(|space| space.id != closed_space_id),
    );
    check(
        &mut failures,
        "1.6 采纳全量不变时返回 None",
        adoption.apply(&applied).is_none(),
    );

    // 1.7 真实文档样本（doc.get herdr-app，version 579）。
    let real = json!({"spaces":[{"folder":"/home/user","id":"spc59cc8a14d60e0fe09bac29fce909bc1","name":"","tabs":[{"id":"tba8ccebf5a06d5aa5f4d0aba828a48a68","name":"","root":{"children":[{"content":{"terminal":"t13s"},"id":"pf0c9a3df1b9cf3fa0a1aee20026f4ec2","size":{"weight":1.0000001192092896},"type":"block"}],"id":"tba8ccebf5a06d5aa5f4d0aba828a48a68","type":"row"}}]}]});
    let adoption = read(&real, &Inventory::from_addresses(["t13s"]));
    let home_sample = "/home/user";
    let home_matches = std::env::var("HOME")
        .is_ok_and(|home| home.trim_end_matches('/') == home_sample);
    check(
        &mut failures,
        "1.7 space label 取 folder 派生的名字（home 为 ~）",
        adoption.spaces.len() == 1
            && adoption.spaces[0].label
                == if home_matches { "~" } else { "user" }
            && !adoption.spaces[0].custom_label
            && adoption.spaces[0].cwd.as_deref() == Some("/home/user"),
    );
    check(
        &mut failures,
        "1.7 tab label 取序号",
        adoption.spaces[0].tabs[0].label == "1"
            && !adoption.spaces[0].tabs[0].custom_label,
    );
    check(
        &mut failures,
        "1.7 pane 引用 t13s",
        panes(&adoption.spaces[0].tabs[0])
            == vec![(
                "pf0c9a3df1b9cf3fa0a1aee20026f4ec2".to_string(),
                "t13s".to_string()
            )],
    );
    check(
        &mut failures,
        "1.7 真实样本无丢弃",
        adoption.dropped_missing == 0
            && adoption.dropped_unknown == 0
            && adoption.dropped_invalid_id == 0
            && adoption.first_reason.is_none(),
    );
    let applied = adoption
        .apply(&Workspace::with_terminal("t13s"))
        .expect("采纳覆盖本地默认结构");
    check(
        &mut failures,
        "1.7 采纳覆盖本地同终端 space",
        applied.spaces.len() == 1
            && applied.spaces[0].id == "spc59cc8a14d60e0fe09bac29fce909bc1",
    );


    // 1.2 升级核对、旧 adoptions 与残留标签。
    {
        let sp = hex_id("sp", 100);
        let tb = hex_id("tb", 100);
        let term = "t100";
        let mut ws = Workspace::with_terminal_in(term, &sp, &tb);
        ws.shared_initialized = false;
        ws.adoptions.insert(
            sp.clone(),
            Adoption {
                name: "local-old".to_string(),
                custom_label: true,
            },
        );
        let labels = std::collections::BTreeMap::from([
            ("herdr.space".to_string(), sp.clone()),
            ("herdr.tab".to_string(), tb.clone()),
        ]);
        let structure = AppStructure {
            spaces: vec![],
            named: vec![],
            dropped_missing: 0,
            dropped_unknown: 0,
            dropped_invalid_id: 0,
            first_reason: None,
            live: Inventory::from_labeled([(term, labels)]),
        };
        sync::migrate_pending(&mut ws, &structure);
        let create = ws.pending_shared.iter().any(|op| {
            matches!(&op.kind, SharedOpKind::CreateSpace { space, terminal, name, .. }
                if space == &sp && terminal == term && name.is_empty())
        });
        let rename = ws
            .pending_shared
            .iter()
            .any(|op| matches!(op.kind, SharedOpKind::RenameSpace { .. } | SharedOpKind::RenameTab { .. }));
        check(
            &mut failures,
            "1.2 首次核对补齐可证的待采纳 space，旧 adoption 不外发",
            ws.shared_initialized && create && !rename && ws.adoptions.contains_key(&sp),
        );
        let applied = structure.apply(&ws);
        check(
            &mut failures,
            "1.2 首次补齐的待采纳对象在采纳后保留",
            applied.as_ref().is_none_or(|next| next.space(&sp).is_some()),
        );

        let sp2 = hex_id("sp", 101);
        let tb2 = hex_id("tb", 101);
        let mut closed = Workspace::with_terminal_in("t101", &sp2, &tb2);
        closed.shared_initialized = true;
        let structure = AppStructure {
            spaces: vec![],
            named: vec![],
            dropped_missing: 0,
            dropped_unknown: 0,
            dropped_invalid_id: 0,
            first_reason: None,
            live: Inventory::from_addresses(["t101"]),
        };
        let applied = structure.apply(&closed).expect("app 形状本地对象应被移除");
        check(
            &mut failures,
            "1.2 残留标签不复活已移除的 app 对象",
            applied.spaces.is_empty() && applied.pending_shared.is_empty(),
        );
    }

    // 2.2/2.3 本地 diff 生成共享操作并在原始文档上应用。
    {
        let sp = hex_id("sp", 110);
        let tb = hex_id("tb", 110);
        let mut before = Workspace::with_terminal_in("t110", &sp, &tb);
        before.spaces[0].cwd = Some("/srv/project".to_string());
        let mut after = before.clone();
        after.split(&sp, &tb, Dir::V, "t111").unwrap();
        after.rename_space(&sp, "core").unwrap();
        after.rename_tab(&sp, &tb, "dev").unwrap();
        sync::record_local_changes(&mut after, &before);
        let mut doc = Value::Null;
        let create = SharedOpKind::CreateSpace {
            space: sp.clone(),
            tab: tb.clone(),
            block: hex_id("p", 110),
            terminal: "t110".to_string(),
            folder: Some("/srv/project".to_string()),
            name: String::new(),
            tab_name: String::new(),
            position: 0,
        };
        check(
            &mut failures,
            "2.1 空文档可以初始化创建 space",
            sync::apply_op(&mut doc, &create) == ApplyResult::Applied
                && sync::validate_doc(&doc).is_ok(),
        );
        let mut all_applied = true;
        for op in &after.pending_shared {
            if !matches!(
                sync::apply_op(&mut doc, &op.kind),
                ApplyResult::Applied | ApplyResult::Satisfied
            ) {
                all_applied = false;
            }
        }
        let tab = &doc["spaces"][0]["tabs"][0];
        check(
            &mut failures,
            "2.2/2.3 本地 split 与显式改名在共享文档生效",
            all_applied
                && doc["spaces"][0]["name"] == "core"
                && tab["name"] == "dev"
                && tab["root"]["children"][0]["type"] == "column"
                && tab["root"]["children"][0]["children"].as_array().unwrap().len() == 2
                && sync::validate_doc(&doc).is_ok(),
        );

        let mut private = Workspace::with_terminal("t112");
        let private_before = private.clone();
        let old_space = private.spaces[0].id.clone();
        let old_tab = private.spaces[0].tabs[0].id.clone();
        private.split(&old_space, &old_tab, Dir::H, "t113").unwrap();
        sync::record_local_changes(&mut private, &private_before);
        check(
            &mut failures,
            "2.2 旧本地 id 的创建不发布共享操作",
            private.pending_shared.is_empty(),
        );

        let mut overlay = before.clone();
        overlay
            .split_overlay_at(&sp, &tb, "pane-1", "t114")
            .unwrap();
        sync::record_local_changes(&mut overlay, &before);
        check(
            &mut failures,
            "2.2 临时命令 overlay pane 不发布",
            overlay.pending_shared.is_empty(),
        );
    }

    // 2.1 原始 JSON 校验、局部修改与不可无损映射。
    {
        let sp = hex_id("sp", 200);
        let tb = hex_id("tb", 200);
        let tb2 = hex_id("tb", 201);
        let b1 = hex_id("p", 200);
        let b2 = hex_id("p", 201);
        let b3 = hex_id("p", 202);
        let mut doc = Value::Null;
        let create = SharedOpKind::CreateSpace {
            space: sp.clone(),
            tab: tb.clone(),
            block: b1.clone(),
            terminal: "t200".to_string(),
            folder: Some("/srv/a".to_string()),
            name: String::new(),
            tab_name: String::new(),
            position: 0,
        };
        check(
            &mut failures,
            "2.1 null 文档校验与创建",
            sync::validate_doc(&doc).is_ok()
                && sync::apply_op(&mut doc, &create) == ApplyResult::Applied,
        );
        doc["spaces"][0]["unknown_field"] = json!({"keep": true});
        doc["spaces"][0]["tabs"][0]["root"]["floating"] = json!([
            {"content": {"terminal": "t299"}, "x": 1}
        ]);
        let rename = SharedOpKind::RenameSpace {
            space: sp.clone(),
            before: String::new(),
            name: "core".to_string(),
        };
        check(
            &mut failures,
            "2.1 改名局部修改并保留未知字段与 floating",
            sync::apply_op(&mut doc, &rename) == ApplyResult::Applied
                && doc["spaces"][0]["unknown_field"]["keep"] == true
                && doc["spaces"][0]["tabs"][0]["root"]["floating"][0]["x"] == 1
                && doc["spaces"][0]["name"] == "core",
        );
        check(
            &mut failures,
            "2.1 改名重复应用为已满足，前值不符报冲突",
            sync::apply_op(&mut doc, &rename) == ApplyResult::Satisfied
                && matches!(
                    sync::apply_op(
                        &mut doc,
                        &SharedOpKind::RenameSpace {
                            space: sp.clone(),
                            before: "other".to_string(),
                            name: "x".to_string(),
                        },
                    ),
                    ApplyResult::Conflict(_)
                ),
        );
        let split = SharedOpKind::Split {
            space: sp.clone(),
            tab: tb.clone(),
            target_terminal: "t200".to_string(),
            block: b2.clone(),
            terminal: "t201".to_string(),
            dir: Dir::H,
            ratio: 0.5,
        };
        check(
            &mut failures,
            "2.1 split 在原始 row 上插入相邻 block",
            sync::apply_op(&mut doc, &split) == ApplyResult::Applied
                && doc["spaces"][0]["tabs"][0]["root"]["children"]
                    .as_array()
                    .unwrap()
                    .len()
                    == 2,
        );
        let resize = SharedOpKind::Resize {
            space: sp.clone(),
            tab: tb.clone(),
            a: vec!["t200".to_string()],
            b: vec!["t201".to_string()],
            before: 0.5,
            ratio: 0.3,
        };
        check(
            &mut failures,
            "2.1 比例修改按权重生效且可重复确认",
            sync::apply_op(&mut doc, &resize) == ApplyResult::Applied
                && sync::apply_op(&mut doc, &resize) == ApplyResult::Satisfied
                && matches!(
                    sync::apply_op(
                        &mut doc,
                        &SharedOpKind::Resize {
                            space: sp.clone(),
                            tab: tb.clone(),
                            a: vec!["t200".to_string()],
                            b: vec!["t201".to_string()],
                            before: 0.9,
                            ratio: 0.4,
                        },
                    ),
                    ApplyResult::Conflict(_)
                ),
        );
        let swap = SharedOpKind::Swap {
            space: sp.clone(),
            tab: tb.clone(),
            terminal_a: "t200".to_string(),
            terminal_b: "t201".to_string(),
            a_before_b: false,
        };
        check(
            &mut failures,
            "2.1 swap 交换 block 并保留位置权重",
            sync::apply_op(&mut doc, &swap) == ApplyResult::Applied
                && doc["spaces"][0]["tabs"][0]["root"]["children"][0]["content"]["terminal"]
                    == "t201",
        );
        // 涉及 floating 的比例调整无法无损映射，文档保持不变。
        let before_unmappable = doc.clone();
        let floating_resize = SharedOpKind::Resize {
            space: sp.clone(),
            tab: tb.clone(),
            a: vec!["t201".to_string()],
            b: vec!["t299".to_string()],
            before: 0.5,
            ratio: 0.4,
        };
        check(
            &mut failures,
            "2.1 涉及 floating 的比例调整报告无法无损映射",
            matches!(
                sync::apply_op(&mut doc, &floating_resize),
                ApplyResult::Unmappable(_)
            ) && doc == before_unmappable,
        );
        let create_tab = SharedOpKind::CreateTab {
            space: sp.clone(),
            tab: tb2.clone(),
            block: b3.clone(),
            terminal: "t202".to_string(),
            name: "two".to_string(),
            position: 1,
        };
        check(
            &mut failures,
            "2.1 创建第二个 tab 与非法/重复校验",
            sync::apply_op(&mut doc, &create_tab) == ApplyResult::Applied
                && sync::validate_doc(&doc).is_ok(),
        );
        let mut invalid = doc.clone();
        invalid["spaces"][0]["tabs"][0]["root"]["children"][0]["id"] = json!("bad");
        check(
            &mut failures,
            "2.1 非法 block id 与重复终端引用被校验拦下",
            sync::validate_doc(&invalid).is_err()
                && sync::validate_doc(&json!({"spaces": [{"id": "sp-1", "tabs": []}]})).is_err(),
        );
        let duplicate = json!({"spaces": [{"id": sp.clone(), "tabs": [{
            "id": tb.clone(),
            "root": {"type": "row", "children": [
                {"type": "block", "id": b1.clone(), "content": {"terminal": "t1"}},
                {"type": "block", "id": b2.clone(), "content": {"terminal": "t1"}}
            ]}
        }]}]});
        check(
            &mut failures,
            "2.1 重复终端引用被校验拦下",
            sync::validate_doc(&duplicate).is_err(),
        );
        // 关闭清理：删最后一个 tab 时收起 space；原本为空的 space 保留。
        let close_all = SharedOpKind::Close {
            members: vec![
                sync::SharedMember::terminal("t201"),
                sync::SharedMember::terminal("t200"),
                sync::SharedMember::terminal("t202"),
                sync::SharedMember::terminal("t299"),
            ],
        };
        check(
            &mut failures,
            "2.1 关闭清理后无空壳且保留未知字段的节点规则",
            sync::apply_op(&mut doc, &close_all) == ApplyResult::Applied
                && doc["spaces"].as_array().unwrap().is_empty(),
        );
        let empty_space = json!({"spaces": [{
            "id": sp.clone(), "name": "", "folder": "", "tabs": [], "mod": {"x": 1}
        }]});
        let mut preserved = empty_space.clone();
        check(
            &mut failures,
            "2.1 原本为空的 space 与 mod 保留",
            sync::apply_op(
                &mut preserved,
                &SharedOpKind::Close {
                    members: vec![sync::SharedMember::terminal("missing")],
                },
            ) == ApplyResult::Satisfied
                && preserved == empty_space,
        );
    }

    // 2.3 移动与交换的本地 diff。
    {
        let sp = hex_id("sp", 300);
        let tb1 = hex_id("tb", 300);
        let tb2 = hex_id("tb", 301);
        let mut before = Workspace::with_terminal_in("t300", &sp, &tb1);
        before.new_tab_named_with_id(&sp, None, "t301", Some(&tb2)).unwrap();
        let mut after = before.clone();
        after.move_tab(&sp, &tb2, 0).unwrap();
        sync::record_local_changes(&mut after, &before);
        check(
            &mut failures,
            "2.3 tab 重排只生成一次移动且带前后相邻 id",
            after.pending_shared.len() == 1
                && matches!(&after.pending_shared[0].kind, SharedOpKind::MoveTab { tab, before_prev, before_next, after_prev, after_next, .. }
                    if (tab == &tb2 && before_prev.as_deref() == Some(tb1.as_str()) && before_next.is_none()
                        && after_prev.is_none() && after_next.as_deref() == Some(tb1.as_str()))
                    || (tab == &tb1 && before_prev.is_none() && before_next.as_deref() == Some(tb2.as_str())
                        && after_prev.as_deref() == Some(tb2.as_str()) && after_next.is_none())),
        );
    }
    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
