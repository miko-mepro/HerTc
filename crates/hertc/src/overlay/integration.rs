//! integrations 浮层：四行 target、状态文本、选中行与键位语义。
//!
//! 行序取 [`Target::ALL`]，状态文本取 [`Status::text`]；浮层只负责呈现与
//! 产出意图，安装、更新与卸载由编排层执行并把结果写回。

use crossterm::event::{KeyCode, KeyEvent};

use crate::integration::{Status, Target};

/// 浮层的目标宽度；内容区更小时按内容区收缩。
pub const WIDTH: u16 = 76;
/// 浮层的目标高度；内容区更小时按内容区收缩。
pub const HEIGHT: u16 = 22;

/// 底部提示行。
pub fn footer() -> &'static str {
    crate::i18n::text(" ↑↓ select  tab section", " ↑↓ 选择  tab 切换分节")
}

/// 浮层里的一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    /// 行对应的 target。
    pub target: Target,
    /// 安装状态。
    pub status: Status,
    /// 目标机器上是否存在该 agent 的可执行文件。
    pub available: bool,
}

impl Row {
    /// 返回与 `herdr 0.9.5` 一致的状态符号与状态文本。
    pub fn marker_and_status(&self) -> (&'static str, &'static str) {
        match self.status {
            Status::Current => ("✓", crate::i18n::text("installed", "已安装")),
            Status::Outdated => ("↻", crate::i18n::text("update available", "有更新")),
            Status::NotInstalled if self.available => ("+", crate::i18n::text("available", "可用")),
            Status::NotInstalled => ("–", crate::i18n::text("not found", "未找到")),
        }
    }

    /// 行的显示文本：状态符号、target 名与状态文本。
    fn line(&self, _selected: bool) -> String {
        let (marker, status) = self.marker_and_status();
        format!(" {marker} {:<15} {status}", self.target.label())
    }
}

/// 一个按键在浮层内的语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// 按键已由浮层消费。
    Consumed,
    /// 关闭浮层。
    Close,
    /// 安装或更新推荐的 targets。
    InstallRecommended,
    /// 对选中 target 发起卸载。
    Uninstall(Target),
}

/// 浮层状态：四行 target、选中行与卸载确认目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Integrations {
    rows: [Row; Target::ALL.len()],
    results: [Option<String>; Target::ALL.len()],
    selected: usize,
    confirm: Option<Target>,
}

impl Integrations {
    /// 用给定的行建状态；选中首行。
    pub fn new(rows: [Row; Target::ALL.len()]) -> Self {
        Self {
            rows,
            results: std::array::from_fn(|_| None),
            selected: 0,
            confirm: None,
        }
    }

    /// 刷新全部行的状态与可用性，保留当前选中行、操作结果与确认态。
    pub fn update_rows(&mut self, rows: [Row; Target::ALL.len()]) {
        self.rows = rows;
    }

    /// 四行 target 的当前状态。
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// 选中行下标。
    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// 选中绘制区域对应的 target。
    pub fn select(&mut self, index: usize) {
        if index < self.rows.len() {
            self.selected = index;
        }
    }

    /// 更新已过期的 target，或安装可用且尚未安装的 target。
    pub fn recommended(&self) -> Vec<Target> {
        self.rows
            .iter()
            .filter(|row| {
                row.status == Status::Outdated
                    || (row.status == Status::NotInstalled && row.available)
            })
            .map(|row| row.target)
            .collect()
    }

    /// 将操作结果写回对应 target。
    pub fn set_result(&mut self, target: Target, result: String) {
        if let Some(index) = self.rows.iter().position(|row| row.target == target) {
            self.results[index] = Some(result);
        }
    }

    /// 读取指定行的操作结果。
    pub fn result(&self, index: usize) -> Option<&str> {
        self.results.get(index).and_then(|item| item.as_deref())
    }

    /// 向下滚动到选中行可见的第一个位置。
    pub fn scroll_top(&self, visible_rows: usize) -> usize {
        self.selected.saturating_add(1).saturating_sub(visible_rows)
    }

    /// 给出指定行的状态、选中标记与操作结果。
    pub fn row_line(&self, index: usize) -> String {
        let mut text = self.rows[index].line(index == self.selected);
        if let Some(result) = &self.results[index] {
            text.push_str(" · ");
            text.push_str(result);
        }
        text
    }

    /// 选中行对应的 target。
    pub fn selected_target(&self) -> Target {
        self.rows[self.selected].target
    }

    /// 下移一行；末行不再移动。
    pub fn down(&mut self) {
        if self.selected + 1 < self.rows.len() {
            self.selected += 1;
        }
    }

    /// 上移一行；首行不再移动。
    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 写回某 target 的最新状态，选中行不变。
    pub fn set_status(&mut self, target: Target, status: Status) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.target == target) {
            row.status = status;
        }
    }

    /// 写回某 target 的最新可用性，选中行不变。
    pub fn set_available(&mut self, target: Target, available: bool) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.target == target) {
            row.available = available;
        }
    }

    /// 卸载确认目标；有值时浮层处于确认状态。
    pub fn confirming(&self) -> Option<Target> {
        self.confirm
    }

    /// 进入卸载确认；确认前不产出卸载意图。
    pub fn request_uninstall(&mut self) {
        self.confirm = Some(self.selected_target());
    }

    /// 取消卸载确认，行与选中不变。
    pub fn cancel_confirm(&mut self) {
        self.confirm = None;
    }

    /// 取走确认目标；确认路径下由它产出卸载意图。
    pub fn take_confirm(&mut self) -> Option<Target> {
        self.confirm.take()
    }

    /// 正文行：四行 target 在上，底部提示行在最末一行。
    ///
    /// `height` 是框的内高；行数不足时留空行，
    /// 提示行始终占最后一行的位置。
    pub fn body_lines(&self, height: usize) -> Vec<String> {
        if height == 0 {
            return Vec::new();
        }
        let row_slots = height.saturating_sub(1);
        let top = self.scroll_top(row_slots);
        let mut lines: Vec<String> = (top..(top + row_slots).min(self.rows.len()))
            .map(|index| self.row_line(index))
            .collect();
        while lines.len() + 1 < height {
            lines.push(String::new());
        }
        lines.push(footer().to_string());
        lines
    }

    /// 一个按键的语义：移动、安装、卸载确认与关闭。
    pub fn key(&mut self, key: KeyEvent) -> KeyAction {
        if self.confirm.is_some() {
            return match key.code {
                KeyCode::Enter => match self.take_confirm() {
                    Some(target) => KeyAction::Uninstall(target),
                    None => KeyAction::Consumed,
                },
                KeyCode::Esc => {
                    self.cancel_confirm();
                    KeyAction::Consumed
                }
                _ => KeyAction::Consumed,
            };
        }
        match key.code {
            KeyCode::Esc => KeyAction::Close,
            KeyCode::Enter | KeyCode::Char(' ') => KeyAction::InstallRecommended,
            KeyCode::Char('j') | KeyCode::Down => {
                self.down();
                KeyAction::Consumed
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.up();
                KeyAction::Consumed
            }
            KeyCode::Char('u') => {
                self.request_uninstall();
                KeyAction::Consumed
            }
            _ => KeyAction::Consumed,
        }
    }
}
