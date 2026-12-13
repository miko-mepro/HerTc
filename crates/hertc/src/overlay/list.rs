//! 浮层内的可过滤列表。

/// 条目列表：原始条目、查询串、选中项与滚动位置。
pub struct List {
    items: Vec<String>,
    query: String,
    selected: usize,
}

impl List {
    /// 用全部条目构造，选中第一项。
    pub fn new(items: Vec<String>) -> Self {
        Self {
            items,
            query: String::new(),
            selected: 0,
        }
    }

    /// 过滤后条目在原始列表中的下标，保持原顺序。
    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| query.is_empty() || item.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect()
    }

    /// 修改查询文本时选中第一项，移动光标时保留原选中项。
    pub fn set_query(&mut self, query: &str) {
        if self.query == query {
            return;
        }
        self.query = query.to_string();
        self.selected = 0;
    }

    /// 当前查询串。
    pub fn query(&self) -> &str {
        &self.query
    }

    /// 过滤后的条目。
    pub fn items(&self) -> Vec<&str> {
        self.filtered_indices()
            .into_iter()
            .map(|index| self.items[index].as_str())
            .collect()
    }

    /// 选中项在过滤后列表中的下标；无匹配时为 `None`。
    pub fn selected(&self) -> Option<usize> {
        let len = self.filtered_indices().len();
        (len > 0 && self.selected < len).then_some(self.selected)
    }

    /// 选中项在原始列表中的下标；无匹配时为 `None`。
    pub fn selected_original(&self) -> Option<usize> {
        let indices = self.filtered_indices();
        indices.get(self.selected).copied()
    }

    pub fn select_original(&mut self, original: usize) -> bool {
        if let Some(position) = self.filtered_indices().iter().position(|&index| index == original) {
            self.selected = position;
            return true;
        }
        false
    }

    /// 选中上一项。
    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 选中下一项。
    pub fn down(&mut self) {
        let len = self.filtered_indices().len();
        if len > 0 && self.selected + 1 < len {
            self.selected += 1;
        }
    }

    /// 高度为 `height` 时可见的条目，随选中项滚动。
    pub fn visible(&self, height: u16) -> Vec<&str> {
        self.visible_with_selection(height)
            .into_iter()
            .map(|(_, item)| item)
            .collect()
    }

    /// 可见条目及每项是否被选中，随选中项滚动。
    pub fn visible_with_selection(&self, height: u16) -> Vec<(bool, &str)> {
        let indices = self.filtered_indices();
        self.visible_indices(&indices, height).map(|(selected, original)| {
            (selected, self.items[original].as_str())
        }).collect()
    }

    /// 绘制和鼠标共用同一批原始下标。
    pub fn visible_indices<'a>(&self, filtered: &'a [usize], height: u16) -> impl Iterator<Item = (bool, usize)> + 'a {
        let height = usize::from(height);
        let selected = self.selected;
        let start = selected.saturating_sub(height.saturating_sub(1)).min(filtered.len().saturating_sub(height));
        filtered.iter().copied().enumerate().skip(start).take(height)
            .map(move |(position, original)| (position == selected, original))
    }
}
