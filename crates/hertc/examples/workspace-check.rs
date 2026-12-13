//! 验证结构模型与操作：序列化往返、space/tab 操作、split/导航/关闭。

use hertc::workspace::adopt::{Inventory, read as adopt_read};
use hertc::workspace::close::CloseRequest;
use hertc::workspace::model::{
    Adoption, Dir, Leaf, Nav, Node, Rect, Space, Split, Tab, Workspace,
};
use hertc::workspace::naming;
use hertc::workspace::ops::Target;
use serde_json::json;
use std::collections::BTreeMap;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn pane_node(pane: &str) -> Node {
    Node::Leaf(Leaf {
        pane: pane.to_string(),
        terminal: pane.to_string(),
        label: None,
        right_click_passthrough: false,
        overlay: None,
    })
}

fn split_node(dir: Dir, ratio: f32, a: Node, b: Node) -> Node {
    Node::Split(Split {
        dir,
        ratio,
        a: Box::new(a),
        b: Box::new(b),
    })
}

fn tab_with(tree: Node, focus: &str) -> Tab {
    Tab {
        id: "tab".to_string(),
        order: 0,
        label: "tab".to_string(),
        custom_label: false,
        zoomed: false,
        tree,
        focus: focus.to_string(),
    }
}

/// 带指定标识与 `order` 的 tab。
fn tab_ordered(id: &str, order: u32, tree: Node, focus: &str) -> Tab {
    Tab {
        id: id.to_string(),
        order,
        label: id.to_string(),
        custom_label: false,
        zoomed: false,
        tree,
        focus: focus.to_string(),
    }
}

/// pane 标识到 `(space, tab, terminal)` 的映射，用于断言重排不改引用关系。
fn pane_refs(ws: &Workspace) -> BTreeMap<String, (String, String, String)> {
    ws.ordered_panes()
        .into_iter()
        .map(|entry| {
            (
                entry.pane.to_string(),
                (
                    entry.space.to_string(),
                    entry.tab.to_string(),
                    entry.terminal.to_string(),
                ),
            )
        })
        .collect()
}

fn panes_of(ws: &Workspace, space: &str, tab: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut raw = Vec::new();
    ws.tab(space, tab).unwrap().tree.panes(&mut raw);
    for (pane, terminal) in raw {
        out.push((pane.to_string(), terminal.to_string()));
    }
    out
}

/// `prefix` + 32 位十六进制的 app 对象 id。
fn hex_id(prefix: &str, n: u32) -> String {
    format!("{prefix}{n:032x}")
}

/// app 的 pane id：`p` + 32 位十六进制，首位取 `f` 与真实样本一致。
fn app_pane_id(n: u32) -> String {
    format!("pf{n:031x}")
}

fn main() {
    let mut failures = 0;

    // 3.1 模型与序列化
    let ws = Workspace::with_terminal("t1");
    let json = serde_json::to_value(&ws).unwrap();
    check(&mut failures, "3.1 schema 为 1", json["schema"] == 1);
    check(
        &mut failures,
        "3.1 叶子编码为 leaf",
        json["spaces"][0]["tabs"][0]["tree"]["leaf"]["terminal"] == "t1",
    );
    let back: Workspace = serde_json::from_value(json).unwrap();
    check(&mut failures, "3.1 序列化往返相等", back == ws);

    // 3.2 space/tab 操作
    let mut ws = Workspace::with_terminal("t1");
    check(
        &mut failures,
        "3.2 默认 space 没有工作目录",
        ws.spaces[0].cwd.is_none(),
    );
    let (space2, tab2, _) = ws.new_space("2", "t2", Some("/worktrees/repo/feat"));
    check(
        &mut failures,
        "3.2 新建 space 记录 cwd",
        ws.space(&space2).unwrap().cwd.as_deref() == Some("/worktrees/repo/feat"),
    );
    let mut without_cwd = serde_json::to_value(&ws).unwrap();
    without_cwd["spaces"][0]
        .as_object_mut()
        .unwrap()
        .remove("cwd");
    let old: Workspace = serde_json::from_value(without_cwd).unwrap();
    check(
        &mut failures,
        "3.2 旧文档没有 cwd 时读出 None 且其余字段不变",
        old.spaces[0].cwd.is_none()
            && old.spaces[0].label == ws.spaces[0].label
            && old.spaces[0].tabs.len() == ws.spaces[0].tabs.len(),
    );
    check(
        &mut failures,
        "3.2 无 cwd 的 space 不写出该键",
        serde_json::to_value(&Workspace::with_terminal("t1")).unwrap()["spaces"][0]
            .get("cwd")
            .is_none(),
    );
    check(
        &mut failures,
        "3.2 新建 space 并排好序",
        ws.spaces.len() == 2 && ws.spaces.iter().map(|s| s.order).eq([0, 1]),
    );
    ws.rename_space(&space2, "dev").unwrap();
    check(
        &mut failures,
        "3.2 重命名 space",
        ws.space(&space2).unwrap().label == "dev",
    );
    let (tab3, _) = ws.new_tab(&space2, "2", "t3").unwrap();
    check(
        &mut failures,
        "3.2 新建 tab",
        ws.space(&space2).unwrap().tabs.len() == 2,
    );
    ws.move_tab(&space2, &tab3, 0).unwrap();
    check(
        &mut failures,
        "3.2 tab 排序与 order 更新",
        ws.space(&space2).unwrap().tabs[0].id == tab3
            && ws.space(&space2).unwrap().tabs[0].order == 0,
    );
    let removed = ws.close_tab(&space2, &tab2).unwrap();
    check(
        &mut failures,
        "3.2 关闭 tab 返回其终端",
        removed == vec!["t2".to_string()],
    );
    ws.move_space(&space2, 0).unwrap();
    check(
        &mut failures,
        "3.2 space 排序",
        ws.spaces[0].id == space2,
    );
    let removed = ws.close_space(&space2).unwrap();
    check(
        &mut failures,
        "3.2 关闭 space 返回全部终端",
        removed == vec!["t3".to_string()],
    );
    let remaining = ws.spaces[0].id.clone();
    let remaining_tab = ws.spaces[0].tabs[0].id.clone();
    let spaces_before = ws.spaces.len();
    check(
        &mut failures,
        "3.2 关闭不存在的 space 报错且不改结构",
        ws.close_space("space-none").is_err() && ws.spaces.len() == spaces_before,
    );
    check(
        &mut failures,
        "3.2 关闭不存在的 tab 报错且不改结构",
        ws.close_tab(&remaining, "tab-none").is_err()
            && ws.space(&remaining).map(|space| space.tabs.len()) == Some(1)
            && ws.close_tab("space-none", &remaining_tab).is_err(),
    );

    // 3.3 split、布局、导航、swap、关闭、zoom
    let mut ws = Workspace::with_terminal("t1");
    let space = ws.spaces[0].id.clone();
    let tab = ws.space(&space).unwrap().tabs[0].id.clone();
    let pane_b = ws.split(&space, &tab, Dir::H, "t2").unwrap();
    check(
        &mut failures,
        "3.3 split 生成横向切分",
        matches!(&ws.tab(&space, &tab).unwrap().tree, Node::Split(s) if s.dir == Dir::H),
    );
    check(
        &mut failures,
        "3.3 焦点落到新 pane",
        ws.tab(&space, &tab).unwrap().focus == pane_b,
    );
    let pane_c = ws.split(&space, &tab, Dir::V, "t3").unwrap();
    let mut leaves = Vec::new();
    ws.tab(&space, &tab).unwrap().tree.panes(&mut leaves);
    check(&mut failures, "3.3 嵌套 split 后三个 pane", leaves.len() == 3);

    let area = Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 24,
    };
    let mut layout = Vec::new();
    ws.tab(&space, &tab).unwrap().tree.layout(area, &mut layout);
    let covered: u32 = layout.iter().map(|(_, r)| r.w as u32 * r.h as u32).sum();
    let overlap = layout.iter().enumerate().any(|(i, (_, a))| {
        layout.iter().skip(i + 1).any(|(_, b)| {
            a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
        })
    });
    check(
        &mut failures,
        "3.3 布局铺满且不重叠",
        covered == 80 * 24 && !overlap,
    );

    ws.focus(&space, &tab, &pane_b).unwrap();
    let left = ws.navigate(&space, &tab, Nav::Left, area).unwrap();
    check(
        &mut failures,
        "3.3 向左导航到相邻 pane",
        left.as_deref() == Some("pane-1"),
    );
    ws.focus(&space, &tab, &pane_b).unwrap();
    let down = ws.navigate(&space, &tab, Nav::Down, area).unwrap();
    check(
        &mut failures,
        "3.3 向下导航到下半 pane",
        down.as_deref() == Some(pane_c.as_str()),
    );

    ws.swap(&space, &tab, "pane-1", &pane_b).unwrap();
    let mut swapped_layout = Vec::new();
    ws.tab(&space, &tab)
        .unwrap()
        .tree
        .layout(area, &mut swapped_layout);
    let moved = swapped_layout
        .iter()
        .find(|(pane, _)| *pane == "pane-1")
        .map(|(_, rect)| *rect);
    let kept = panes_of(&ws, &space, &tab)
        .iter()
        .any(|(pane, terminal)| pane == "pane-1" && terminal == "t1");
    check(
        &mut failures,
        "3.3 swap 交换位置并保留 pane 的终端",
        kept && moved.is_some_and(|rect| rect.x > 0),
    );

    ws.set_zoom(&space, &tab, true).unwrap();
    let before = ws.tab(&space, &tab).unwrap().focus.clone();
    let zoomed = ws.navigate(&space, &tab, Nav::Right, area).unwrap();
    check(
        &mut failures,
        "3.3 zoom 时导航不改变焦点",
        zoomed.as_deref() == Some(before.as_str()),
    );
    ws.set_zoom(&space, &tab, false).unwrap();

    let removed = ws.close_pane(&space, &tab, &pane_c).unwrap();
    check(
        &mut failures,
        "3.3 关闭 pane 提升兄弟",
        removed == vec!["t3".to_string()] && panes_of(&ws, &space, &tab).len() == 2,
    );

    let mut last = Workspace::with_terminal("t9");
    let last_space = last.spaces[0].id.clone();
    let last_tab = last.space(&last_space).unwrap().tabs[0].id.clone();
    let tab_target = Target::Tab { space: last_space.clone(), tab: last_tab.clone() };
    let pane_target = Target::pane(&last, &last_space, &last_tab, "pane-1").unwrap();
    check(
        &mut failures,
        "2.2 关闭唯一 tab 或 pane 会确认整个 space",
        [tab_target.clone(), pane_target.clone()].into_iter().all(|target| {
            let request = CloseRequest::from_workspace(&last, target).unwrap();
            request.needs_confirmation() && request.pane_count() == 1
        }),
    );
    let (sibling_tab, sibling_pane) = last.new_tab(&last_space, "2", "t10").unwrap();
    check(
        &mut failures,
        "2.2 保留其他 tab 时直接关闭，范围只含选中对象",
        [tab_target, pane_target].into_iter().all(|target| {
            let request = CloseRequest::from_workspace(&last, target).unwrap();
            !request.needs_confirmation() && request.pane_count() == 1
        }),
    );
    last.close_tab(&last_space, &sibling_tab).unwrap();
    let removed = last.close_pane(&last_space, &last_tab, "pane-1").unwrap();
    check(
        &mut failures,
        "3.3 关闭最后一个 pane 连带关闭 tab 与 space",
        removed == vec!["t9".to_string()] && last.spaces.is_empty(),
    );
    let restored: Workspace = serde_json::from_value(serde_json::to_value(&last).unwrap()).unwrap();
    last = restored;
    let (fresh_space, fresh_tab, fresh_pane) = last.new_space("new", "t11", None);
    check(
        &mut failures,
        "2.2 重载后新结构使用新标识，保留原引用的恢复空间",
        fresh_space != last_space && fresh_tab != sibling_tab && fresh_pane != sibling_pane,
    );

    let mut single = Workspace::with_terminal("t10");
    let single_space = single.spaces[0].id.clone();
    let single_tab = single.space(&single_space).unwrap().tabs[0].id.clone();
    let single_zoomed = single.set_zoom(&single_space, &single_tab, true).unwrap();
    check(
        &mut failures,
        "3.3 单 pane 的 tab 不进入 zoom",
        !single_zoomed && !single.tab(&single_space, &single_tab).unwrap().zoomed,
    );

    let mut zoom_split = Workspace::with_terminal("t11");
    let zs_space = zoom_split.spaces[0].id.clone();
    let zs_tab = zoom_split.space(&zs_space).unwrap().tabs[0].id.clone();
    let zs_pane = zoom_split.split(&zs_space, &zs_tab, Dir::H, "t12").unwrap();
    zoom_split.set_zoom(&zs_space, &zs_tab, true).unwrap();
    zoom_split.close_pane(&zs_space, &zs_tab, &zs_pane).unwrap();
    check(
        &mut failures,
        "3.3 关闭 pane 退出 zoom",
        !zoom_split.tab(&zs_space, &zs_tab).unwrap().zoomed,
    );
    zoom_split.set_zoom(&zs_space, &zs_tab, true).unwrap();
    zoom_split
        .split(&zs_space, &zs_tab, Dir::V, "t13")
        .unwrap();
    check(
        &mut failures,
        "3.3 新建 pane 退出 zoom",
        !zoom_split.tab(&zs_space, &zs_tab).unwrap().zoomed,
    );

    // 1.1 结构命名与标签字段
    let mut naming = Workspace::with_terminal("t1");
    let label_space = naming.spaces[0].id.clone();
    let label_tab = naming.space(&label_space).unwrap().tabs[0].id.clone();
    let mut old = serde_json::to_value(&naming).unwrap();
    old["spaces"][0]["tabs"][0]
        .as_object_mut()
        .unwrap()
        .remove("custom_label");
    let leaf = old["spaces"][0]["tabs"][0]["tree"]["leaf"]
        .as_object_mut()
        .unwrap();
    check(
        &mut failures,
        "1.1 没有标签与命名标志的旧文档能读出",
        !leaf.contains_key("label"),
    );
    let read: Workspace = serde_json::from_value(old).unwrap();
    check(
        &mut failures,
        "1.1 旧文档按无标签与自动命名读取",
        read.tab(&label_space, &label_tab)
            .is_some_and(|tab| !tab.custom_label
                && tab.tree.pane_label("pane-1").is_none()),
    );
    check(
        &mut failures,
        "1.1 无标签的 pane 不写出 label 键",
        serde_json::to_value(&naming).unwrap()["spaces"][0]["tabs"][0]["tree"]["leaf"]
            .get("label")
            .is_none(),
    );

    // 1.2 重命名与 pane 标签
    naming.rename_space(&label_space, "  ").unwrap();
    check(
        &mut failures,
        "1.2 space 空名不改变结构",
        naming.space(&label_space).unwrap().label == "1",
    );
    check(
        &mut failures,
        "1.2 space 自动名随派生结果更新",
        naming.apply_space_labels(&BTreeMap::from([(
            label_space.clone(),
            "hertc".to_string(),
        )])) && naming.space(&label_space).unwrap().label == "hertc"
            && !naming.space(&label_space).unwrap().custom_label,
    );
    naming.rename_space(&label_space, "core").unwrap();
    check(
        &mut failures,
        "1.2 命名过的 space 保留名字并停止跟随",
        naming.space(&label_space).unwrap().label == "core"
            && naming.space(&label_space).unwrap().custom_label
            && !naming.apply_space_labels(&BTreeMap::from([(
                label_space.clone(),
                "hertc".to_string(),
            )]))
            && naming.space(&label_space).unwrap().label == "core",
    );
    naming.rename_tab(&label_space, &label_tab, "1").unwrap();
    check(
        &mut failures,
        "1.2 名字没变的 tab 仍是自动命名",
        !naming.tab(&label_space, &label_tab).unwrap().custom_label,
    );
    naming.rename_tab(&label_space, &label_tab, "build").unwrap();
    check(
        &mut failures,
        "1.2 改过的 tab 转为用户命名",
        naming.tab(&label_space, &label_tab).unwrap().label == "build"
            && naming.tab(&label_space, &label_tab).unwrap().custom_label,
    );
    naming.rename_tab(&label_space, &label_tab, "").unwrap();
    check(
        &mut failures,
        "1.2 tab 空名不改变结构",
        naming.tab(&label_space, &label_tab).unwrap().label == "build",
    );
    let (other_space, _, _) = naming.new_space("other", "t2", None);
    let (automatic, _) = naming.new_tab_named(&other_space, Some("  "), "t3").unwrap();
    let (custom, _) = naming.new_tab_named(&other_space, Some("  3  "), "t4").unwrap();
    let (next, _) = naming.new_tab_named(&other_space, None, "t5").unwrap();
    check(
        &mut failures,
        "2.4 新建 tab 采用目标 space 的最新序号并保留显式命名",
        naming.space(&label_space).unwrap().tabs.len() == 1
            && naming.space(&other_space).unwrap().tabs.len() == 4
            && naming.tab(&other_space, &automatic).is_some_and(|tab| tab.label == "2" && !tab.custom_label)
            && naming.tab(&other_space, &custom).is_some_and(|tab| tab.label == "3" && tab.custom_label)
            && naming.tab(&other_space, &next).is_some_and(|tab| tab.label == "4" && !tab.custom_label),
    );
    naming
        .set_pane_label(&label_space, &label_tab, "pane-1", "server")
        .unwrap();
    check(
        &mut failures,
        "1.2 pane 标签写入",
        naming
            .tab(&label_space, &label_tab)
            .unwrap()
            .tree
            .pane_label("pane-1")
            == Some("server"),
    );
    naming
        .set_pane_label(&label_space, &label_tab, "pane-1", "")
        .unwrap();
    check(
        &mut failures,
        "1.2 pane 空名清除标签",
        naming
            .tab(&label_space, &label_tab)
            .unwrap()
            .tree
            .pane_label("pane-1")
            .is_none(),
    );

    // 6.2 导航动作的顺序与边界
    let mut nav = Workspace::with_terminal("t1");
    let nav_space = nav.spaces[0].id.clone();
    let nav_tab = nav.space(&nav_space).unwrap().tabs[0].id.clone();
    let second = nav.new_tab(&nav_space, "2", "t2").unwrap().0;
    nav.move_tab_by(&nav_space, &nav_tab, false).unwrap();
    check(
        &mut failures,
        "6.2 第一个 tab 往前移动回绕到最后",
        nav.space(&nav_space).unwrap().tabs.last().map(|tab| tab.id.clone())
            == Some(nav_tab.clone()),
    );
    nav.move_tab_by(&nav_space, &second, false).unwrap();
    check(
        &mut failures,
        "6.2 tab 移动后 order 连续",
        nav.space(&nav_space)
            .unwrap()
            .tabs
            .iter()
            .map(|tab| tab.order)
            .eq([0, 1]),
    );
    let area2 = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 10,
    };
    let cycle_space = nav.spaces[0].id.clone();
    let cycle_tab = nav.spaces[0].tabs[0].id.clone();
    let first_pane = nav
        .tab(&cycle_space, &cycle_tab)
        .unwrap()
        .focus
        .clone();
    nav.split(&cycle_space, &cycle_tab, Dir::V, "t9").unwrap();
    let after_split = nav.tab(&cycle_space, &cycle_tab).unwrap().focus.clone();
    let wrapped = nav.cycle_focus(&cycle_space, &cycle_tab, true).unwrap();
    check(
        &mut failures,
        "6.2 循环切换 pane 回绕到第一个",
        wrapped.as_deref() == Some(first_pane.as_str())
            && after_split != first_pane,
    );
    let swapped_before = panes_of(&nav, &cycle_space, &cycle_tab);
    nav.swap_neighbor(&cycle_space, &cycle_tab, Nav::Left, area2)
        .unwrap();
    let swapped_after = panes_of(&nav, &cycle_space, &cycle_tab);
    check(
        &mut failures,
        "6.2 最左侧 pane 向左交换不改结构",
        swapped_before == swapped_after,
    );

    // 1.4 默认名派生（无仓库事实时的分支）
    use hertc::app::fallback_space_label;
    check(
        &mut failures,
        "1.4 无 cwd 的 space 名为 workspace",
        fallback_space_label(None) == "workspace",
    );
    check(
        &mut failures,
        "1.4 home 目录的 space 名为 ~",
        fallback_space_label(std::env::var("HOME").ok().as_deref()) == "~",
    );
    check(
        &mut failures,
        "1.4 普通目录取末段",
        fallback_space_label(Some("/srv/src/hertc/")) == "hertc",
    );
    check(
        &mut failures,
        "1.4 空路径的 space 名为 workspace",
        fallback_space_label(Some("/")) == "workspace",
    );
    check(
        &mut failures,
        "1.4 仓库内的 space 名取仓库根目录名",
        naming::project_label(Some("/srv/src/hertc"), Some("/srv/src/hertc/crates")) == "hertc",
    );
    check(
        &mut failures,
        "1.4 取不到仓库根目录名时退回目录名",
        naming::project_label(None, Some("/srv/src/scratch")) == "scratch",
    );

    // 1.1 分割线枚举与比例查询
    let area3 = Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 24,
    };
    let nested = split_node(
        Dir::H,
        0.6,
        split_node(
            Dir::V,
            0.5,
            split_node(Dir::H, 0.4, pane_node("p1"), pane_node("p2")),
            pane_node("p3"),
        ),
        pane_node("p4"),
    );
    let actual: Vec<(Vec<bool>, Dir, u16, Rect, f32)> = nested
        .splits(area3)
        .iter()
        .map(|border| {
            (
                border.path.clone(),
                border.dir,
                border.pos,
                border.area,
                border.ratio,
            )
        })
        .collect();
    let expected = vec![
        (
            vec![],
            Dir::H,
            48,
            Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
            0.6,
        ),
        (
            vec![false],
            Dir::V,
            12,
            Rect {
                x: 0,
                y: 0,
                w: 48,
                h: 24,
            },
            0.5,
        ),
        (
            vec![false, false],
            Dir::H,
            19,
            Rect {
                x: 0,
                y: 0,
                w: 48,
                h: 12,
            },
            0.4,
        ),
    ];
    check(
        &mut failures,
        "1.1 分割线按先序列出 path/pos/area/ratio",
        actual == expected,
    );
    check(
        &mut failures,
        "1.1 ratio_at 取路径所指切分的比例",
        nested.ratio_at(&[]) == Some(0.6)
            && nested.ratio_at(&[false]) == Some(0.5)
            && nested.ratio_at(&[false, false]) == Some(0.4),
    );
    check(
        &mut failures,
        "1.1 ratio_at 落在叶子上为空",
        nested.ratio_at(&[true]).is_none() && nested.ratio_at(&[false, true]).is_none(),
    );

    // 1.2 调整目标的方向选择、回退与边界
    let grown = |ratio: f32| (ratio + 0.05).clamp(0.1, 0.9);
    let shrunk = |ratio: f32| (ratio - 0.05).clamp(0.1, 0.9);
    let nested_tab = tab_with(nested.clone(), "p1");
    check(
        &mut failures,
        "1.2 向右选中最内层横分割线",
        nested_tab.resize_target(Nav::Right, area3) == Some((vec![false, false], grown(0.4))),
    );
    check(
        &mut failures,
        "1.2 向左贴边回退到反方向的同一条",
        nested_tab.resize_target(Nav::Left, area3) == Some((vec![false, false], shrunk(0.4))),
    );
    check(
        &mut failures,
        "1.2 向下选中最外层竖分割线",
        nested_tab.resize_target(Nav::Down, area3) == Some((vec![false], grown(0.5))),
    );
    check(
        &mut failures,
        "1.2 向上贴边回退到反方向的同一条",
        nested_tab.resize_target(Nav::Up, area3) == Some((vec![false], shrunk(0.5))),
    );
    let narrow = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 24,
    };
    let noncoplanar = split_node(
        Dir::V,
        0.5,
        pane_node("p1"),
        split_node(Dir::H, 0.95, pane_node("p3"), pane_node("p4")),
    );
    let noncoplanar_tab = tab_with(noncoplanar, "p1");
    check(
        &mut failures,
        "1.2 不共面的分割线不入选",
        noncoplanar_tab.resize_target(Nav::Right, narrow).is_none(),
    );
    check(
        &mut failures,
        "1.2 不共面布局下同轴分割线仍可选",
        noncoplanar_tab.resize_target(Nav::Down, narrow) == Some((vec![], grown(0.5))),
    );
    let high_tab = tab_with(
        split_node(Dir::H, 0.9, pane_node("p1"), pane_node("p2")),
        "p1",
    );
    check(
        &mut failures,
        "1.2 到 0.9 继续放大返回 None",
        high_tab.resize_target(Nav::Right, area3).is_none(),
    );
    check(
        &mut failures,
        "1.2 到 0.9 缩小仍有目标",
        high_tab.resize_target(Nav::Left, area3) == Some((vec![], shrunk(0.9))),
    );
    let low_tab = tab_with(
        split_node(Dir::H, 0.1, pane_node("p1"), pane_node("p2")),
        "p1",
    );
    check(
        &mut failures,
        "1.2 到 0.1 继续缩小返回 None",
        low_tab.resize_target(Nav::Left, area3).is_none(),
    );
    check(
        &mut failures,
        "1.2 到 0.1 放大仍有目标",
        low_tab.resize_target(Nav::Right, area3) == Some((vec![], grown(0.1))),
    );
    let single = Workspace::with_terminal("t1");
    let single_space = single.spaces[0].id.clone();
    let single_tab = single.space(&single_space).unwrap().tabs[0].id.clone();
    check(
        &mut failures,
        "1.2 单 pane 的 tab 没有调整目标",
        single
            .tab(&single_space, &single_tab)
            .unwrap()
            .resize_target(Nav::Right, area3)
            .is_none(),
    );

    // 2.1 adoptions 字段
    let mut adopting = Workspace::with_terminal("t1");
    check(
        &mut failures,
        "2.1 空 adoptions 不写出该键",
        serde_json::to_value(&adopting).unwrap().get("adoptions").is_none(),
    );
    let without_adoptions = serde_json::to_value(&adopting).unwrap();
    let old: Workspace = serde_json::from_value(without_adoptions).unwrap();
    check(
        &mut failures,
        "2.1 旧文档缺少 adoptions 时读出空表",
        old.adoptions.is_empty(),
    );
    adopting.adoptions.insert(
        hex_id("sp", 90),
        Adoption {
            name: "local".to_string(),
            custom_label: true,
        },
    );
    let round: Workspace =
        serde_json::from_value(serde_json::to_value(&adopting).unwrap()).unwrap();
    check(
        &mut failures,
        "2.1 adoptions 序列化往返相等",
        round == adopting && round.adoptions.len() == 1,
    );

    // 2.2 名字解析优先级：adoption > app 文档 name > 默认派生名
    let overridden_space = hex_id("sp", 1);
    let overridden_tab = hex_id("tb", 1);
    let app_named_space = hex_id("sp", 2);
    let app_named_tab = hex_id("tb", 2);
    let default_space = hex_id("sp", 3);
    let default_tab = hex_id("tb", 3);
    let app_doc = json!({"spaces": [
        {
            "id": overridden_space,
            "name": "app-name",
            "folder": "/srv/folder-a",
            "tabs": [{
                "id": overridden_tab,
                "name": "app-tab",
                "root": {"type": "block", "id": app_pane_id(1), "content": {"terminal": "t1"}}
            }]
        },
        {
            "id": app_named_space,
            "name": "app-only",
            "folder": "/srv/folder-b",
            "tabs": [{
                "id": app_named_tab,
                "name": "app-tab-only",
                "root": {"type": "block", "id": app_pane_id(2), "content": {"terminal": "t2"}}
            }]
        },
        {
            "id": default_space,
            "name": "",
            "folder": "/srv/folder-c",
            "tabs": [{
                "id": default_tab,
                "name": "",
                "root": {"type": "block", "id": app_pane_id(3), "content": {"terminal": "t3"}}
            }]
        }
    ]});
    let structure = adopt_read(
        &app_doc,
        &Inventory::from_addresses(["t1", "t2", "t3"]),
    );
    let base = Workspace::with_terminal("t9");
    let mut named = structure.apply(&base).expect("app 结构进入本地");
    check(
        &mut failures,
        "2.2 app 文档 name 覆盖默认派生名",
        named.space(&app_named_space).map(|space| space.label.as_str()) == Some("app-only"),
    );
    check(
        &mut failures,
        "2.2 空 name 用 folder basename 与 tab 序号",
        named.space(&default_space).map(|space| space.label.as_str()) == Some("folder-c")
            && named
                .tab(&default_space, &default_tab)
                .is_some_and(|tab| tab.label == "1" && !tab.custom_label),
    );
    named.adoptions.insert(
        overridden_space.clone(),
        Adoption {
            name: "local-name".to_string(),
            custom_label: false,
        },
    );
    named.adoptions.insert(
        overridden_tab.clone(),
        Adoption {
            name: "local-tab".to_string(),
            custom_label: false,
        },
    );
    named.apply_adoptions();
    check(
        &mut failures,
        "2.2 adoption 名字覆盖 app 文档 name",
        named.space(&overridden_space).map(|space| space.label.as_str()) == Some("local-name")
            && named
                .tab(&overridden_space, &overridden_tab)
                .map(|tab| tab.label.as_str())
                == Some("local-tab"),
    );
    check(
        &mut failures,
        "2.2 tab 的 custom_label 取 adoption 的值",
        named
            .tab(&overridden_space, &overridden_tab)
            .is_some_and(|tab| !tab.custom_label)
            && named
                .tab(&app_named_space, &app_named_tab)
                .is_some_and(|tab| tab.custom_label),
    );

    // 2.3 纯函数部分：apply 幂等、adoption 覆盖可重放
    let once = structure.apply(&base).expect("首次采纳产生新结构");
    let mut plain = once.clone();
    plain.apply_adoptions();
    check(
        &mut failures,
        "2.3 无 adoptions 时 apply_adoptions 不产生新结构",
        plain == once,
    );
    check(
        &mut failures,
        "2.3 同一结构再次 apply 返回 None",
        structure.apply(&once).is_none(),
    );
    let mut adopted = once.clone();
    adopted.adoptions = named.adoptions.clone();
    adopted.apply_adoptions();
    let mut replayed = structure
        .apply(&adopted)
        .expect("app 名字与 adoption 并存时 apply 回到 app 名字");
    replayed.apply_adoptions();
    check(
        &mut failures,
        "2.3 adoption 覆盖后重放结果不变",
        replayed == adopted,
    );

    // 2.4 adoptions 清理
    let mut dangling = adopted.clone();
    dangling.spaces.retain(|space| space.id != overridden_space);
    dangling.prune_adoptions();
    check(
        &mut failures,
        "2.4 app space 从结构消失后其 space/tab adoption 清理",
        !dangling.adoptions.contains_key(&overridden_space)
            && !dangling.adoptions.contains_key(&overridden_tab),
    );
    let mut closing = adopted.clone();
    closing.close_space(&overridden_space).expect("关闭 app space");
    closing.prune_adoptions();
    check(
        &mut failures,
        "2.4 关闭 app space 后 space/tab adoption 清理",
        !closing.adoptions.contains_key(&overridden_space)
            && !closing.adoptions.contains_key(&overridden_tab),
    );
    let mut closing_tab = adopted.clone();
    closing_tab
        .close_tab(&overridden_space, &overridden_tab)
        .expect("关闭 app tab");
    closing_tab.prune_adoptions();
    check(
        &mut failures,
        "2.4 关闭 app tab 后 tab adoption 清理",
        !closing_tab.adoptions.contains_key(&overridden_tab),
    );

    // 深度序：多 space、多 tab、嵌套 split
    let mut order_ws = Workspace::with_terminal("unused");
    order_ws.spaces = vec![
        Space {
            id: "sp-b".to_string(),
            order: 1,
            label: "b".to_string(),
            custom_label: false,
            cwd: None,
            worktree: None,
            tabs: vec![tab_ordered(
                "tab-b1",
                0,
                split_node(Dir::H, 0.5, pane_node("p6"), pane_node("p7")),
                "p6",
            )],
        },
        Space {
            id: "sp-a".to_string(),
            order: 0,
            label: "a".to_string(),
            custom_label: false,
            cwd: None,
            worktree: None,
            tabs: vec![
                tab_ordered(
                    "tab-a2",
                    2,
                    split_node(Dir::V, 0.5, pane_node("p4"), pane_node("p5")),
                    "p4",
                ),
                tab_ordered(
                    "tab-a1",
                    1,
                    split_node(
                        Dir::H,
                        0.5,
                        pane_node("p1"),
                        split_node(Dir::V, 0.5, pane_node("p2"), pane_node("p3")),
                    ),
                    "p1",
                ),
            ],
        },
    ];
    {
        let depth = order_ws.ordered_panes();
        let actual: Vec<(&str, &str, &str, &str)> = depth
            .iter()
            .map(|entry| (entry.space, entry.tab, entry.pane, entry.terminal))
            .collect();
        let expected = vec![
            ("sp-a", "tab-a1", "p1", "p1"),
            ("sp-a", "tab-a1", "p2", "p2"),
            ("sp-a", "tab-a1", "p3", "p3"),
            ("sp-a", "tab-a2", "p4", "p4"),
            ("sp-a", "tab-a2", "p5", "p5"),
            ("sp-b", "tab-b1", "p6", "p6"),
            ("sp-b", "tab-b1", "p7", "p7"),
        ];
        check(
            &mut failures,
            "深度序按 space 的 order、tab 的 order 与 split 树先序",
            actual == expected,
        );
    }

    // 重排：id 与 pane 引用的终端不变、order 按新顺序重排、原位返回 false
    order_ws.sort();
    let refs_before_space = pane_refs(&order_ws);
    let moved_space = order_ws.move_space("sp-a", 1).unwrap();
    check(
        &mut failures,
        "重排 space 返回 true 且按新顺序重排 id/order",
        moved_space
            && order_ws.spaces.iter().map(|space| space.id.as_str()).eq(["sp-b", "sp-a"])
            && order_ws.spaces.iter().map(|space| space.order).eq([0, 1]),
    );
    check(
        &mut failures,
        "重排 space 不改 id 与 pane 引用的终端",
        pane_refs(&order_ws) == refs_before_space,
    );
    order_ws.spaces[0].order = 7;
    order_ws.spaces[1].order = 9;
    let same_space = order_ws.move_space("sp-a", 1).unwrap();
    check(
        &mut failures,
        "space 移到原位返回 false 且不重排 order",
        !same_space && order_ws.spaces.iter().map(|space| space.order).eq([7, 9]),
    );
    order_ws.spaces[0].order = 0;
    order_ws.spaces[1].order = 1;

    let refs_before_tab = pane_refs(&order_ws);
    let moved_tab = order_ws.move_tab("sp-a", "tab-a2", 0).unwrap();
    let tabs_after = &order_ws.space("sp-a").unwrap().tabs;
    check(
        &mut failures,
        "重排 tab 返回 true 且按新顺序重排 id/order",
        moved_tab
            && tabs_after.iter().map(|tab| tab.id.as_str()).eq(["tab-a2", "tab-a1"])
            && tabs_after.iter().map(|tab| tab.order).eq([0, 1]),
    );
    check(
        &mut failures,
        "重排 tab 不改 id 与 pane 引用的终端",
        pane_refs(&order_ws) == refs_before_tab,
    );
    let tabs = &mut order_ws.space_mut("sp-a").unwrap().tabs;
    tabs[0].order = 6;
    tabs[1].order = 8;
    let same_tab = order_ws.move_tab("sp-a", "tab-a2", 0).unwrap();
    check(
        &mut failures,
        "tab 移到原位返回 false 且不重排 order",
        !same_tab
            && order_ws
                .space("sp-a")
                .unwrap()
                .tabs
                .iter()
                .map(|tab| tab.order)
                .eq([6, 8]),
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
