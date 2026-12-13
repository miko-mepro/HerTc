//! copy mode 搜索：字面子串、大小写敏感，匹配 logical line。
//!
//! 命中区间用 physical 行列表达：`start` 是命中首字符所在格，`end` 是末字符
//! 所在格；命中跨 soft-wrap 时分别落在首、末两个物理行上。

use hc_vt::{ScreenTextRow, Wide};

use crate::selection::Point;
use crate::selection::text::cell_text;

/// 搜索方向。命中列表本身按行号、列号升序，重复查找由调用方决定方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
}

/// 一处命中；`start` 与 `end` 都是命中首字符与末字符的位置，两端都含。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchMatch {
    pub start: Point,
    pub end: Point,
}

struct Span {
    byte_start: usize,
    byte_end: usize,
    start: Point,
    end: Point,
}

#[derive(Default)]
struct LogicalLine {
    text: String,
    spans: Vec<Span>,
}

impl LogicalLine {
    fn finish(&mut self, query: &str, out: &mut Vec<SearchMatch>) {
        let trimmed_len = self.text.trim_end().len();
        self.text.truncate(trimmed_len);
        while self
            .spans
            .last()
            .is_some_and(|span| span.byte_start >= trimmed_len)
        {
            self.spans.pop();
        }
        if !self.text.is_empty() {
            for (offset, _) in self.text.match_indices(query) {
                let end = offset + query.len();
                let Ok(start_index) = self
                    .spans
                    .binary_search_by_key(&offset, |span| span.byte_start)
                else {
                    continue;
                };
                let Ok(end_index) = self
                    .spans
                    .binary_search_by_key(&end, |span| span.byte_end)
                else {
                    continue;
                };
                out.push(SearchMatch {
                    start: self.spans[start_index].start,
                    end: self.spans[end_index].end,
                });
            }
        }
        self.text.clear();
        self.spans.clear();
    }
}

/// `query` 在 logical line 上的全部命中，按行号与列号升序。
pub fn matches(rows: &[ScreenTextRow], first_row: usize, query: &str) -> Vec<SearchMatch> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut line = LogicalLine::default();
    for (index, row) in rows.iter().enumerate() {
        let row_abs = first_row.saturating_add(index);
        for (col, cell) in row.cells.iter().enumerate() {
            let Ok(col) = u16::try_from(col) else {
                break;
            };
            if cell.wide == Wide::SpacerTail || cell.wide == Wide::SpacerHead {
                continue;
            }
            let width = if cell.wide == Wide::Wide { 2 } else { 1 };
            let byte_start = line.text.len();
            line.text.push_str(&cell_text(cell));
            let byte_end = line.text.len();
            line.spans.push(Span {
                byte_start,
                byte_end,
                start: Point::new(row_abs, col),
                end: Point::new(row_abs, col.saturating_add(width - 1)),
            });
        }
        if !row.soft_wrapped {
            line.finish(query, &mut out);
        }
    }
    if !line.spans.is_empty() || !line.text.is_empty() {
        line.finish(query, &mut out);
    }
    out
}
