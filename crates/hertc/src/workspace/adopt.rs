//! `herdr-app` 文档的结构采纳：读取 app 的 space/tab/pane 与布局，映射成本地结构。
//!
//! 只读：本模块不写 `herdr-app` 文档。映射结果直接是本地的 `Space` 集合，
//! 由 `AppStructure::apply` 与本地结构合并；所有丢弃按三类计数并记录首个原因。
//! 读取规则与折叠方式参照 `herdrsource/hc-tui/crates/hc-tui/src/structure/reader.rs`
//! 的 `read`（该函数返回 `Vec<Space>`）；`AppStructure` 在此之上带丢弃计数。

use std::collections::BTreeSet;

use serde_json::Value;

use crate::workspace::model::{Dir, Leaf, Node, Space, Split, Tab, Workspace};

/// core 里可采纳的终端地址集合；只有在此集合内的终端进入结构。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    addresses: BTreeSet<String>,
    pub version: Option<u64>,
    pub where_updates: Vec<(String, String, Option<String>)>,
    pub created: std::collections::BTreeMap<String, u64>,
    labels: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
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
            ..Default::default()
        }
    }

    /// 从终端记录构造，同时保留标签用于升级核对。
    pub fn from_terminals(terminals: &[hc_proto::terminal::Terminal]) -> Inventory {
        Inventory {
            version: None,
            where_updates: Vec::new(),
            created: terminals.iter().map(|t| (t.address.clone(), t.created_ms)).collect(),
            addresses: terminals.iter().map(|t| t.address.clone()).collect(),
            labels: terminals
                .iter()
                .map(|t| (t.address.clone(), t.labels.clone()))
                .collect(),
        }
    }

    /// 从终端地址与标签构造（测试与离线核对用）。
    pub fn from_labeled<I, S>(items: I) -> Inventory
    where
        I: IntoIterator<Item = (S, std::collections::BTreeMap<String, String>)>,
        S: Into<String>,
    {
        let mut inventory = Inventory::default();
        for (address, labels) in items {
            let address = address.into();
            inventory.addresses.insert(address.clone());
            inventory.labels.insert(address, labels);
        }
        inventory
    }

    /// 终端是否在 inventory 中。
    pub fn contains(&self, terminal: &str) -> bool {
        self.addresses.contains(terminal)
    }

    /// 终端的标签；来源只有地址时为空。
    pub fn labels(
        &self,
        terminal: &str,
    ) -> Option<&std::collections::BTreeMap<String, String>> {
        self.labels.get(terminal)
    }
}

/// 一次采纳的结果：按 app 文档顺序的 spaces，以及三类丢弃计数与首个原因。
#[derive(Debug, Clone, PartialEq)]
pub struct AppStructure {
    /// 按 app 文档顺序的 spaces。
    pub spaces: Vec<Space>,
    /// 与 `spaces` 同序：app 是否给了 space 名。
    /// 假表示名字仍由本地按项目派生，采纳不改已有名字。
    pub named: Vec<bool>,
    /// 终端不在 inventory 的丢弃次数。
    pub dropped_missing: u32,
    /// 未知节点类型的丢弃次数。
    pub dropped_unknown: u32,
    /// id 形状非法的丢弃次数。
    pub dropped_invalid_id: u32,
    /// 第一条丢弃原因（中文）；没有丢弃时为 None。
    pub first_reason: Option<String>,
    /// 本次读取使用的 inventory；合并本地待采纳项时用来确认终端仍存活。
    pub live: Inventory,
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
    let mut named_spaces = Vec::new();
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
            let named = !name.is_empty();
            named_spaces.push(named);
            spaces.push(Space {
                id: id.to_string(),
                order: spaces.len() as u32,
                label: space_label(name, folder),
                custom_label: named,
                cwd: (!folder.is_empty()).then(|| folder.to_string()),
                worktree: None,
                tabs,
            });
        }
    }
    AppStructure {
        spaces,
        named: named_spaces,
        dropped_missing: reader.dropped_missing,
        dropped_unknown: reader.dropped_unknown,
        dropped_invalid_id: reader.dropped_invalid_id,
        first_reason: reader.first_reason,
        live: inventory.clone(),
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
        let closing = crate::workspace::sync::closing_terminals(workspace);
        let pending = crate::workspace::sync::pending_terminals(workspace);
        let pending_spaces = crate::workspace::sync::pending_space_ids(workspace);
        let pending_tabs = crate::workspace::sync::pending_tab_ids(workspace);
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
        // app 没给名字的 space 继续用本地名字，它随首个 pane 所在项目更新。
        for (adopted, named) in self.spaces.iter().zip(&self.named) {
            let mut space = adopted.clone();
            let mut tabs = Vec::new();
            for mut tab in space.tabs.drain(..) {
                let Some(tree) = prune_closing(tab.tree.clone(), &closing) else {
                    continue;
                };
                tab.tree = tree;
                fix_focus(&mut tab);
                tabs.push(tab);
            }
            if tabs.is_empty() && !adopted.tabs.is_empty() {
                continue;
            }
            space.tabs = tabs;
            if let Some(local) = workspace.space(&space.id) {
                // 同一 space 的显式 checkout 优先于 app folder。
                if local.worktree.is_some() {
                    space.cwd.clone_from(&local.cwd);
                    space.worktree.clone_from(&local.worktree);
                }
                if !named {
                    space.label.clone_from(&local.label);
                    space.custom_label = false;
                }
                // 同 id 的本地 tab 或 pane 还没被 app 列出时先留在原位；只有仍在待同步
                // 操作里、且没有被移除/正在关闭的项才保留。
                merge_pending(
                    &mut space,
                    local,
                    &adopted_terminals,
                    &self.live,
                    &pending,
                    &closing,
                );
            }
            for tab in &mut space.tabs {
                apply_right_click_passthrough(&mut tab.tree, &passthrough_panes);
                if let Some(local) = workspace.tab(&space.id, &tab.id) {
                    tab.zoomed = local.zoomed;
                    tab.preserve_focus(local);
                    let mut panes = Vec::new();
                    tab.tree.panes(&mut panes);
                    let labels: Vec<_> = panes.into_iter().filter_map(|(id, terminal)| {
                        let leaf = local.tree.leaf(id)?;
                        (leaf.terminal == terminal).then(|| (id.to_owned(), leaf.label.clone()))
                    }).collect();
                    for (id, label) in labels {
                        if let Some(leaf) = super::ops::leaf_mut(&mut tab.tree, &id) {
                            leaf.label = label;
                        }
                    }
                }
            }
            spaces.push(space);
        }

        // 本地其余 spaces 在后。非 app 形状的 space 是纯本地对象，沿用原有取舍；
        // app 形状的对象只有在仍有待同步创建/分屏操作时才保留，避免残留标签复活已关闭对象。
        let adopted_spaces: BTreeSet<&str> =
            self.spaces.iter().map(|space| space.id.as_str()).collect();
        for local in &workspace.spaces {
            if adopted_spaces.contains(local.id.as_str()) {
                continue;
            }
            let mut space = local.clone();
            let app_shaped = is_app_space_id(&local.id);
            if app_shaped
                && !pending_spaces.contains(&local.id)
                && !pending_tabs.iter().any(|(space, _)| *space == local.id)
                && !pending.iter().any(|terminal| {
                    local.tabs.iter().any(|tab| {
                        tab_leaves_terminals(tab).iter().any(|t| t == terminal)
                    })
                })
            {
                continue;
            }
            let mut tabs = Vec::new();
            for tab in &local.tabs {
                let tree = if app_shaped {
                    prune_pending_shared(
                        tab.tree.clone(),
                        &adopted_terminals,
                        &self.live,
                        &pending,
                        &closing,
                    )
                } else {
                    prune_pending(
                        tab.tree.clone(),
                        &adopted_terminals,
                        &self.live,
                        false,
                        &closing,
                    )
                };
                let Some(tree) = tree else {
                    continue;
                };
                if app_shaped
                    && !pending_tabs.contains(&(local.id.clone(), tab.id.clone()))
                    && !pending.iter().any(|terminal| {
                        tab_leaves_terminals(tab).iter().any(|t| t == terminal)
                    })
                {
                    continue;
                }
                let mut tab = tab.clone();
                tab.tree = tree;
                fix_focus(&mut tab);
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
        let terminal = value["content"]["terminal"].as_str().unwrap_or("");
        if terminal.is_empty() {
            self.dropped_missing += 1;
            self.note("block 缺少终端".to_string());
            return None;
        }
        let id = value["id"].as_str().unwrap_or("");
        // `p`+32 hex 是 app 自己创建的块；`adopt:p:<terminal>` 是 app 接纳带
        // herdr.space/herdr.tab 标签的终端后生成的块，后缀必须就是同一终端的地址。
        let valid_id = is_app_pane_id(id)
            || (is_adopted_pane_id(id) && id.strip_prefix(ADOPTED_PANE_PREFIX) == Some(terminal));
        if !valid_id {
            self.dropped_invalid_id += 1;
            self.note(format!("block id 形状非法：{id}"));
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

/// 把同 id 本地 space 里尚未被 app 列出的 tab 与 pane 合进采纳结果。
/// 已有 app 位置的终端不重复；app 形状的 pane 已经归 app，不从本地复活。
fn merge_pending(
    space: &mut Space,
    local: &Space,
    adopted: &BTreeSet<String>,
    live: &Inventory,
    pending_terms: &BTreeSet<String>,
    closing: &BTreeSet<String>,
) {
    for tab in &mut space.tabs {
        let Some(local_tab) = local.tabs.iter().find(|item| item.id == tab.id) else {
            continue;
        };
        // 共享成员未变时，保留待提交 split 的实际插入点、方向和比例。
        let published = tab_leaves_terminals(tab);
        let local_terms = tab_leaves_terminals(local_tab);
        if local_terms.iter().any(|t| pending_terms.contains(t) && !adopted.contains(t))
            && local_terms.iter().filter(|t| adopted.contains(*t)).eq(published.iter())
            && local_terms.iter().all(|t| !closing.contains(t) && (adopted.contains(t) || pending_terms.contains(t)))
        {
            tab.tree = local_tab.tree.clone();
            continue;
        }
        let Some(pending) = prune_pending_shared(
            local_tab.tree.clone(),
            adopted,
            live,
            pending_terms,
            closing,
        ) else {
            continue;
        };
        let old = tab.tree.clone();
        tab.tree = Node::Split(Split {
            dir: Dir::H,
            ratio: 0.5,
            a: Box::new(old),
            b: Box::new(pending),
        });
    }
    // app 还没列出、但已经有待同步创建操作的本地 tab（新建 tab 后到 app 采纳之间）。
    for local_tab in &local.tabs {
        if space.tabs.iter().any(|tab| tab.id == local_tab.id) {
            continue;
        }
        let Some(tree) = prune_pending_shared(
            local_tab.tree.clone(),
            adopted,
            live,
            pending_terms,
            closing,
        ) else {
            continue;
        };
        let mut tab = local_tab.clone();
        tab.tree = tree;
        fix_focus(&mut tab);
        space.tabs.push(tab);
    }
}

/// 保留还没被 app 接住的本地 pane：去掉 app 已列出的终端、app 形状的 pane、
/// 正在关闭的终端，以及（共享对象里）终端已不在 inventory 的 pane。
fn prune_pending(
    node: Node,
    adopted: &BTreeSet<String>,
    live: &Inventory,
    require_live: bool,
    closing: &BTreeSet<String>,
) -> Option<Node> {
    match node {
        Node::Leaf(leaf) => {
            let keep = !adopted.contains(&leaf.terminal)
                && !closing.contains(&leaf.terminal)
                && !is_app_block_id(&leaf.pane)
                && (!require_live || live.contains(&leaf.terminal));
            keep.then_some(Node::Leaf(leaf))
        }
        Node::Split(split) => {
            match (
                prune_pending(*split.a, adopted, live, require_live, closing),
                prune_pending(*split.b, adopted, live, require_live, closing),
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

/// 只保留仍在待同步操作里的本地 pane。
fn prune_pending_shared(
    node: Node,
    adopted: &BTreeSet<String>,
    live: &Inventory,
    pending_terms: &BTreeSet<String>,
    closing: &BTreeSet<String>,
) -> Option<Node> {
    match node {
        Node::Leaf(leaf) => {
            let private = leaf.overlay.is_some() || leaf.terminal.contains('/');
            let keep = (private || pending_terms.contains(&leaf.terminal))
                && !adopted.contains(&leaf.terminal)
                && !closing.contains(&leaf.terminal);
            keep.then_some(Node::Leaf(leaf))
        }
        Node::Split(split) => {
            match (
                prune_pending_shared(*split.a, adopted, live, pending_terms, closing),
                prune_pending_shared(*split.b, adopted, live, pending_terms, closing),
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

fn prune_closing(node: Node, closing: &BTreeSet<String>) -> Option<Node> {
    match node {
        Node::Leaf(leaf) => {
            (!closing.contains(&leaf.terminal)).then_some(Node::Leaf(leaf))
        }
        Node::Split(split) => match (
            prune_closing(*split.a, closing),
            prune_closing(*split.b, closing),
        ) {
            (Some(a), Some(b)) => Some(Node::Split(Split {
                dir: split.dir,
                ratio: split.ratio,
                a: Box::new(a),
                b: Box::new(b),
            })),
            (a, b) => a.or(b),
        },
    }
}

fn tab_leaves_terminals(tab: &Tab) -> Vec<String> {
    let mut out = Vec::new();
    let mut panes = Vec::new();
    tab.tree.panes(&mut panes);
    for (_, terminal) in panes {
        out.push(terminal.to_string());
    }
    out
}

/// 焦点 pane 被裁掉时落到树里的第一个 pane。
fn fix_focus(tab: &mut Tab) {
    let mut panes = Vec::new();
    tab.tree.panes(&mut panes);
    if !panes.iter().any(|(pane, _)| *pane == tab.focus) {
        tab.focus = tab.tree.first_pane().unwrap_or_default().to_string();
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

/// 接纳带标签终端后 app 生成的块 id 前缀：`adopt:p:<terminal>`。
const ADOPTED_PANE_PREFIX: &str = "adopt:p:";

/// app 接纳终端后生成的块 id；后缀必须非空，是否等于 `content.terminal` 由读取时核对。
pub fn is_adopted_pane_id(id: &str) -> bool {
    id.strip_prefix(ADOPTED_PANE_PREFIX)
        .is_some_and(|terminal| !terminal.is_empty())
}

/// app 可能生成的任一 pane 块 id（`p`+32 hex 或 `adopt:p:<terminal>`）。
pub fn is_app_block_id(id: &str) -> bool {
    is_app_pane_id(id) || is_adopted_pane_id(id)
}

/// 新 space 的 app 兼容 id：`sp` + 32 位小写十六进制。
pub fn new_app_space_id() -> String {
    new_app_id("sp")
}

/// 新 tab 的 app 兼容 id：`tb` + 32 位小写十六进制。
pub fn new_app_tab_id() -> String {
    new_app_id("tb")
}

/// 新 pane/block 的 app 兼容 id：`p` + 32 位小写十六进制。
pub fn new_app_pane_id() -> String {
    new_app_id("p")
}

/// 新容器节点的 id：`n` + 32 位小写十六进制。
pub fn new_app_node_id() -> String {
    new_app_id("n")
}

fn new_app_id(prefix: &str) -> String {
    format!("{prefix}{}", random_hex32())
}

/// 32 位小写十六进制随机串；`/dev/urandom` 不可用时退回进程内唯一值。
fn random_hex32() -> String {
    use std::io::Read;

    let mut bytes = [0u8; 16];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok()
    {
        return format!("{:032x}", u128::from_be_bytes(bytes));
    }
    #[cfg(windows)]
    {
        if getrandom::fill(&mut bytes).is_ok() {
            return format!("{:032x}", u128::from_be_bytes(bytes));
        }
    }
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{:016x}{:08x}{:08x}",
        nanos as u64,
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed) as u32
    )
}

/// space 显示名：app 给了名字取之，否则按 folder 派生。
/// 派生规则与 herdr app 的 `fallback_label_from_cwd` 一致（home 为 `~`）。
fn space_label(name: &str, folder: &str) -> String {
    if !name.is_empty() {
        return name.to_string();
    }
    crate::workspace::naming::fallback_label((!folder.is_empty()).then_some(folder))
}
