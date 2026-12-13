//! `herdr-app` 文档的结构采纳：读取 app 的 space/tab/pane 与布局，映射成本地结构。
//!
//! 只读：本模块不写 `herdr-app` 文档。映射结果直接是本地的 `Space` 集合，
//! 由 `AppStructure::apply` 与本地结构合并；所有丢弃按三类计数并记录首个原因。
//! 读取规则与折叠方式参照 `herdrsource/hc-tui/crates/hc-tui/src/structure/reader.rs`
//! 的 `read`（该函数返回 `Vec<Space>`）；`AppStructure` 在此之上带丢弃计数。

use std::collections::BTreeSet;

use serde_json::Value;

use crate::workspace::model::{Dir, Leaf, Node, Space, Split, Workspace};

/// core 里可采纳的终端地址集合；只有在此集合内的终端进入结构。
pub struct Inventory {
    addresses: BTreeSet<String>,
}

impl Inventory {
    /// 从终端地址构造。
    pub fn from_addresses<I, S>(addresses: I) -> Inventory
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Inventory {
            addresses: addresses.into_iter().map(Into::into).collect(),
        }
    }

    /// 终端是否在 inventory 中。
    pub fn contains(&self, terminal: &str) -> bool {
        self.addresses.contains(terminal)
    }
}

/// 一次采纳的结果：按 app 文档顺序的 spaces，以及三类丢弃计数与首个原因。
#[derive(Debug, Clone, PartialEq)]
pub struct AppStructure {
    /// 按 app 文档顺序的 spaces。
    pub spaces: Vec<Space>,
    /// 终端不在 inventory 的丢弃次数。
    pub dropped_missing: u32,
    /// 未知节点类型的丢弃次数。
    pub dropped_unknown: u32,
    /// id 形状非法的丢弃次数。
    pub dropped_invalid_id: u32,
    /// 第一条丢弃原因（中文）；没有丢弃时为 None。
    pub first_reason: Option<String>,
}

/// 读取 `herdr-app` 文档，映射出可采纳的 spaces。
pub fn read(document: &Value, inventory: &Inventory) -> AppStructure {
    let mut reader = Reader {
        inventory,
        used: BTreeSet::new(),
        dropped_missing: 0,
        dropped_unknown: 0,
        dropped_invalid_id: 0,
        first_reason: None,
    };
    let mut spaces = Vec::new();
    if let Some(entries) = document["spaces"].as_array() {
        for entry in entries {
            let id = entry["id"].as_str().unwrap_or("");
            if !is_app_space_id(id) {
                reader.dropped_invalid_id += 1;
                reader.note(format!("space id 形状非法：{id}"));
                continue;
            }
            let name = entry["name"].as_str().unwrap_or("");
            let folder = entry["folder"].as_str().unwrap_or("");
            let mut tabs = Vec::new();
            if let Some(entries) = entry["tabs"].as_array() {
                for (index, tab) in entries.iter().enumerate() {
                    let tab_id = tab["id"].as_str().unwrap_or("");
                    if !is_app_tab_id(tab_id) {
                        reader.dropped_invalid_id += 1;
                        reader.note(format!("tab id 形状非法：{tab_id}"));
                        continue;
                    }
                    let Some(tree) = reader.map_tab_root(&tab["root"]) else {
                        continue;
                    };
                    let Some(focus) = tree.first_pane().map(str::to_string) else {
                        continue;
                    };
                    let tab_name = tab["name"].as_str().unwrap_or("");
                    let label = if tab_name.is_empty() {
                        (index + 1).to_string()
                    } else {
                        tab_name.to_string()
                    };
                    tabs.push(crate::workspace::model::Tab {
                        id: tab_id.to_string(),
                        order: tabs.len() as u32,
                        label,
                        custom_label: !tab_name.is_empty(),
                        zoomed: false,
                        tree,
                        focus,
                    });
                }
            }
            if tabs.is_empty() {
                continue;
            }
            spaces.push(Space {
                id: id.to_string(),
                order: spaces.len() as u32,
                label: space_label(name, folder),
                cwd: (!folder.is_empty()).then(|| folder.to_string()),
                worktree: None,
                tabs,
            });
        }
    }
    AppStructure {
        spaces,
        dropped_missing: reader.dropped_missing,
        dropped_unknown: reader.dropped_unknown,
        dropped_invalid_id: reader.dropped_invalid_id,
        first_reason: reader.first_reason,
    }
}

impl AppStructure {
    /// 是否没有可采纳的 space。
    pub fn is_empty(&self) -> bool {
        self.spaces.is_empty()
    }

    /// 把采纳结果合并进本地结构：只重写 `spaces` 与其中 `order`。
    /// 结果与输入完全相等时返回 None。
    pub fn apply(&self, workspace: &Workspace) -> Option<Workspace> {
        let mut passthrough_panes = BTreeSet::new();
        for space in &workspace.spaces {
            for tab in &space.tabs {
                tab.tree.visit_leaves(&mut |leaf| {
                    if leaf.right_click_passthrough {
                        passthrough_panes.insert((leaf.pane.as_str(), leaf.terminal.as_str()));
                    }
                });
            }
        }
        let mut adopted_terminals = BTreeSet::new();
        for space in &self.spaces {
            for tab in &space.tabs {
                let mut panes = Vec::new();
                tab.tree.panes(&mut panes);
                for (_, terminal) in panes {
                    adopted_terminals.insert(terminal.to_string());
                }
            }
        }

        let mut spaces = Vec::new();

        // 采纳的 spaces 在前，按文档顺序；同 id 的本地 tab 提供 zoomed 与可沿用的 focus。
        for adopted in &self.spaces {
            let mut space = adopted.clone();
            if let Some(local) = workspace.space(&space.id).filter(|local| local.cwd == space.cwd) {
                space.worktree.clone_from(&local.worktree);
            }
            for tab in &mut space.tabs {
                apply_right_click_passthrough(&mut tab.tree, &passthrough_panes);
                if let Some(local) = workspace.tab(&space.id, &tab.id) {
                    tab.zoomed = local.zoomed;
                    tab.preserve_focus(local);
                }
            }
            spaces.push(space);
        }

        // 本地其余 spaces 在后：app 形状的 id 归 app，其余保留并裁掉已被采纳的终端。
        for local in &workspace.spaces {
            if is_app_space_id(&local.id) {
                continue;
            }
            let mut space = local.clone();
            let mut tabs = Vec::new();
            for tab in &local.tabs {
                let Some(tree) = prune_node(tab.tree.clone(), &adopted_terminals) else {
                    continue;
                };
                let mut tab = tab.clone();
                tab.tree = tree;
                let mut panes = Vec::new();
                tab.tree.panes(&mut panes);
                if !panes.iter().any(|(pane, _)| *pane == tab.focus) {
                    tab.focus = tab.tree.first_pane().unwrap_or_default().to_string();
                }
                tabs.push(tab);
            }
            if tabs.is_empty() {
                continue;
            }
            space.tabs = tabs;
            spaces.push(space);
        }

        for (index, space) in spaces.iter_mut().enumerate() {
            space.order = index as u32;
            for (tab_index, tab) in space.tabs.iter_mut().enumerate() {
                tab.set_order(tab_index as u32);
            }
        }

        let mut result = workspace.clone();
        result.spaces = spaces;
        (result != *workspace).then_some(result)
    }
}

fn apply_right_click_passthrough(tree: &mut Node, enabled: &BTreeSet<(&str, &str)>) {
    match tree {
        Node::Leaf(leaf) => {
            leaf.right_click_passthrough = enabled.contains(&(leaf.pane.as_str(), leaf.terminal.as_str()));
        }
        Node::Split(split) => {
            apply_right_click_passthrough(&mut split.a, enabled);
            apply_right_click_passthrough(&mut split.b, enabled);
        }
    }
}

/// 读取一次 tab 的根节点，并把它的 floating 终端追加到 pane 列表末尾。
struct Reader<'a> {
    inventory: &'a Inventory,
    used: BTreeSet<String>,
    dropped_missing: u32,
    dropped_unknown: u32,
    dropped_invalid_id: u32,
    first_reason: Option<String>,
}

impl Reader<'_> {
    fn note(&mut self, reason: String) {
        if self.first_reason.is_none() {
            self.first_reason = Some(reason);
        }
    }

    fn unknown(&mut self, kind: Option<&str>) {
        self.dropped_unknown += 1;
        let kind = kind.unwrap_or("");
        self.note(if kind.is_empty() {
            "未知节点类型".to_string()
        } else {
            format!("未知节点类型 {kind}")
        });
    }

    fn map_tab_root(&mut self, value: &Value) -> Option<Node> {
        let mut floats = Vec::new();
        collect_floats(value, &mut floats, 0);
        let tree = self.map_root(value, 0);
        self.append_floats(tree, floats)
    }

    fn map_root(&mut self, value: &Value, depth: usize) -> Option<Node> {
        match value["type"].as_str() {
            Some("block") => self.map_block(value),
            Some("row") => self.map_branch(value, Dir::H, depth),
            Some("column") => self.map_branch(value, Dir::V, depth),
            kind => {
                self.unknown(kind);
                let mut items = Vec::new();
                if let Some(children) = value["children"].as_array() {
                    self.collect_children(children, depth + 1, &mut items);
                }
                combine(items, Dir::H)
            }
        }
    }

    fn map_branch(&mut self, value: &Value, dir: Dir, depth: usize) -> Option<Node> {
        if depth > 128 {
            return None;
        }
        let mut items = Vec::new();
        if let Some(children) = value["children"].as_array() {
            self.collect_children(children, depth + 1, &mut items);
        }
        combine(items, dir)
    }

    /// 把一层子节点映射成 `(节点, 权重)`；未知节点的 children 按原顺序提升到本层。
    fn collect_children(&mut self, children: &[Value], depth: usize, out: &mut Vec<(Node, f64)>) {
        if depth > 128 {
            return;
        }
        for child in children {
            match child["type"].as_str() {
                Some("block") => {
                    if let Some(node) = self.map_block(child) {
                        out.push((node, weight_of(child)));
                    }
                }
                Some("row") => {
                    if let Some(node) = self.map_branch(child, Dir::H, depth) {
                        out.push((node, weight_of(child)));
                    }
                }
                Some("column") => {
                    if let Some(node) = self.map_branch(child, Dir::V, depth) {
                        out.push((node, weight_of(child)));
                    }
                }
                kind => {
                    self.unknown(kind);
                    if let Some(grand) = child["children"].as_array() {
                        self.collect_children(grand, depth + 1, out);
                    }
                }
            }
        }
    }

    fn map_block(&mut self, value: &Value) -> Option<Node> {
        let id = value["id"].as_str().unwrap_or("");
        if !is_app_pane_id(id) {
            self.dropped_invalid_id += 1;
            self.note(format!("block id 形状非法：{id}"));
            return None;
        }
        let terminal = value["content"]["terminal"].as_str().unwrap_or("");
        if terminal.is_empty() {
            self.dropped_missing += 1;
            self.note(format!("block {id} 缺少终端"));
            return None;
        }
        if !self.inventory.contains(terminal) {
            self.dropped_missing += 1;
            self.note(format!("终端 {terminal} 不在 inventory"));
            return None;
        }
        if !self.used.insert(terminal.to_string()) {
            return None;
        }
        Some(Node::Leaf(Leaf {
            pane: id.to_string(),
            terminal: terminal.to_string(),
            label: None,
            right_click_passthrough: false,
            overlay: None,
        }))
    }

    /// 把 floating 终端按文档顺序追加到 tab 末尾：`Dir::H`、`ratio = 0.5` 右折叠。
    fn append_floats(&mut self, tree: Option<Node>, floats: Vec<String>) -> Option<Node> {
        let mut tree = tree;
        for terminal in floats {
            if !self.inventory.contains(&terminal) {
                self.dropped_missing += 1;
                self.note(format!("终端 {terminal} 不在 inventory"));
                continue;
            }
            if !self.used.insert(terminal.clone()) {
                continue;
            }
            let leaf = Node::Leaf(Leaf {
                pane: terminal.clone(),
                terminal,
                label: None,
                right_click_passthrough: false,
                overlay: None,
            });
            tree = Some(match tree {
                Some(a) => Node::Split(Split {
                    dir: Dir::H,
                    ratio: 0.5,
                    a: Box::new(a),
                    b: Box::new(leaf),
                }),
                None => leaf,
            });
        }
        tree
    }
}

/// 收集节点及其后代携带的 `floating[].content.terminal`，保持文档顺序。
fn collect_floats(value: &Value, out: &mut Vec<String>, depth: usize) {
    if depth > 128 {
        return;
    }
    if let Some(floats) = value["floating"].as_array() {
        for item in floats {
            if let Some(terminal) = item["content"]["terminal"].as_str() {
                out.push(terminal.to_string());
            }
        }
    }
    if let Some(children) = value["children"].as_array() {
        for child in children {
            collect_floats(child, out, depth + 1);
        }
    }
}

/// 子节点权重：`size.weight` 为正且有限时取之，否则按 `1.0`。
fn weight_of(value: &Value) -> f64 {
    value["size"]["weight"]
        .as_f64()
        .filter(|weight| weight.is_finite() && *weight > 0.0)
        .unwrap_or(1.0)
}

/// 把带权重的节点折成二叉；单子节点直接返回，不产生多余 split。
fn combine(mut items: Vec<(Node, f64)>, dir: Dir) -> Option<Node> {
    if items.len() == 1 {
        return items.pop().map(|(node, _)| node);
    }
    if items.is_empty() {
        return None;
    }
    let total: f64 = items.iter().map(|(_, weight)| *weight).sum();
    if total.is_finite() && total > 0.0 {
        for (_, weight) in &mut items {
            *weight /= total;
        }
    }
    let middle = (items.len() + 1) / 2;
    let right = items.split_off(middle);
    let left_weight: f64 = items.iter().map(|(_, weight)| *weight).sum();
    let right_weight: f64 = right.iter().map(|(_, weight)| *weight).sum();
    let ratio = (left_weight / (left_weight + right_weight)).clamp(0.001, 0.999) as f32;
    Some(Node::Split(Split {
        dir,
        ratio,
        a: Box::new(combine(items, dir)?),
        b: Box::new(combine(right, dir)?),
    }))
}

/// 去掉终端在 `adopted` 中的叶子；split 只剩一侧时折叠成该侧。
fn prune_node(node: Node, adopted: &BTreeSet<String>) -> Option<Node> {
    match node {
        Node::Leaf(leaf) => (!adopted.contains(&leaf.terminal)).then_some(Node::Leaf(leaf)),
        Node::Split(split) => {
            match (
                prune_node(*split.a, adopted),
                prune_node(*split.b, adopted),
            ) {
                (Some(a), Some(b)) => Some(Node::Split(Split {
                    dir: split.dir,
                    ratio: split.ratio,
                    a: Box::new(a),
                    b: Box::new(b),
                })),
                (a, b) => a.or(b),
            }
        }
    }
}

/// app 对象 id：`prefix` + 32 位 ASCII 十六进制。
fn is_app_id(prefix: &str, id: &str) -> bool {
    id.strip_prefix(prefix)
        .is_some_and(|rest| rest.len() == 32 && rest.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// app 的 space id：`sp` + 32 位十六进制。
pub fn is_app_space_id(id: &str) -> bool {
    is_app_id("sp", id)
}

/// app 的 tab id：`tb` + 32 位十六进制。
pub fn is_app_tab_id(id: &str) -> bool {
    is_app_id("tb", id)
}

/// app 的 pane/block id：`p` + 32 位十六进制。
pub fn is_app_pane_id(id: &str) -> bool {
    is_app_id("p", id)
}

/// space 显示名：`name` 非空取之，否则取 `folder` 的 basename，都为空取 `space`。
fn space_label(name: &str, folder: &str) -> String {
    if !name.is_empty() {
        return name.to_string();
    }
    let base = folder
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    if base.is_empty() {
        "space".to_string()
    } else {
        base.to_string()
    }
}
