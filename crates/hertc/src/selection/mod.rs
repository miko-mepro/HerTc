//! 选区：屏幕绝对行坐标、字符与整行两种模式。
//!
//! 坐标是屏幕缓冲的绝对行加列，历史行与视口行共用同一坐标系：视图滚动不会
//! 改变一个选区覆盖的单元格。`row` 用 `usize`（与 `PaneVt::rows_range` 的
//! 口径一致），`col` 是 pane 内容列，与折行后的物理列一致。

pub mod geom;
pub mod motion;
pub mod search;
pub mod text;
pub mod word;

/// 屏幕绝对行加列。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Point {
    /// 屏幕缓冲的绝对行。
    pub row: usize,
    /// 该行的列。
    pub col: u16,
}

impl Point {
    /// 构造一个位置。
    pub fn new(row: usize, col: u16) -> Self {
        Self { row, col }
    }
}

/// 选区模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMode {
    /// 从锚点格到光标格（含两端）。
    Character,
    /// 从锚点行到光标行的每一整行。
    Linewise,
}

/// 上游 `PaneCopyMotion` 的 11 项，逐项同名。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    /// 行尾。
    LineEnd,
    /// 行内首个非空白。
    FirstNonBlank,
    /// 下一个词首。
    NextWordStart,
    /// 上一个词首。
    PreviousWordStart,
    /// 下一个词尾。
    NextWordEnd,
    /// 下一个大词首。
    NextBigWordStart,
    /// 上一个大词首。
    PreviousBigWordStart,
    /// 下一个大词尾。
    NextBigWordEnd,
    /// 上一个段落边界。
    PreviousParagraph,
    /// 下一个段落边界。
    NextParagraph,
}

/// 一个 pane 上的选区。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// 选区所属的 pane。
    pub pane: String,
    /// 锚点：建立选区时光标所在的位置。
    pub anchor: Point,
    /// 光标位置：随移动更新。
    pub head: Point,
    /// 选区模式。
    pub mode: SelectionMode,
}

impl Selection {
    /// 以锚点建立字符选区，端点先与锚点重合。
    pub fn character(pane: impl Into<String>, anchor: Point) -> Self {
        Self {
            pane: pane.into(),
            anchor,
            head: anchor,
            mode: SelectionMode::Character,
        }
    }

    /// 以锚点建立整行选区。
    pub fn linewise(pane: impl Into<String>, anchor: Point) -> Self {
        Self {
            pane: pane.into(),
            anchor,
            head: anchor,
            mode: SelectionMode::Linewise,
        }
    }

    /// 把光标移到新位置，选区随之扩展或收缩。
    pub fn extend(&mut self, head: Point) {
        self.head = head;
    }

    /// 归一后的起点（行、列都不大于终点）。
    pub fn start(&self) -> Point {
        self.anchor.min(self.head)
    }

    /// 归一后的终点。
    pub fn end(&self) -> Point {
        self.anchor.max(self.head)
    }

    /// 覆盖的行区间，两端都含。
    pub fn line_span(&self) -> (usize, usize) {
        (self.start().row, self.end().row)
    }

    /// 这个位置是否在选区内。
    ///
    /// 字符选区按格判断；整行选区只按行判断，列不参与。
    pub fn contains(&self, point: Point) -> bool {
        let (start, end) = (self.start(), self.end());
        match self.mode {
            SelectionMode::Character => start <= point && point <= end,
            SelectionMode::Linewise => start.row <= point.row && point.row <= end.row,
        }
    }
}
