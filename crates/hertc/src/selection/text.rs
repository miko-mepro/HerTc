//! 选区文本抽取：按 soft-wrap 把物理行拼成 logical line，再按选区取列区间。
//!
//! 字符选区取 `[start, end]`（端点格含）；整行选区取每行到最后一个单元格。
//! 每个 logical line 右端的空格去掉，logical line 之间用一个换行分隔；折行处
//! 不插换行。双宽字符按整字取出，不输出半个字形簇。

use hc_vt::{ScreenTextCell, ScreenTextRow, Wide, KITTY_UNICODE_PLACEHOLDER};

use crate::selection::{Selection, SelectionMode};

/// 一个单元格的文本：空单元格与 kitty 占位符按空格处理。
pub fn cell_text(cell: &ScreenTextCell) -> String {
    if cell.graphemes.is_empty()
        || cell.graphemes.first().copied() == Some(KITTY_UNICODE_PLACEHOLDER)
    {
        return " ".to_string();
    }
    cell.graphemes
        .iter()
        .map(|codepoint| char::from_u32(*codepoint).unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// 取一个物理行的列区间文本；spacer 单元格不产生输出，宽字符整字保留。
fn row_text(row: &ScreenTextRow, start: usize, end: usize) -> String {
    if row.cells.is_empty() || start > end {
        return String::new();
    }
    let end = end.min(row.cells.len().saturating_sub(1));
    if start > end {
        return String::new();
    }
    let mut text = String::new();
    for (col, cell) in row.cells.iter().enumerate() {
        if col < start || col > end {
            continue;
        }
        if cell.wide == Wide::SpacerTail || cell.wide == Wide::SpacerHead {
            continue;
        }
        text.push_str(&cell_text(cell));
    }
    text
}

/// 取选区文本。`rows[i]` 是绝对行 `first_row + i`，调用方保证选区的行都在
/// 这个区间里；越界按可用行夹取。
pub fn selection_text(rows: &[ScreenTextRow], first_row: usize, selection: &Selection) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let base = first_row;
    let last_available = base.saturating_add(rows.len() - 1);
    let start = selection.start();
    let end = selection.end();
    if end.row < base || start.row > last_available {
        return String::new();
    }
    let first_row = start.row.max(base);
    let last_row = end.row.min(last_available);

    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for row_abs in first_row..=last_row {
        let row = &rows[row_abs - base];
        let last_col = row.cells.len().saturating_sub(1);
        let (from, to) = match selection.mode {
            SelectionMode::Linewise => (0, last_col),
            SelectionMode::Character => {
                let from = if row_abs == start.row {
                    let col = usize::from(start.col).min(last_col);
                    if row.cells.get(col).map(|cell| cell.wide) == Some(Wide::SpacerTail) {
                        col.saturating_sub(1)
                    } else {
                        col
                    }
                } else {
                    0
                };
                let to = if row_abs == end.row {
                    usize::from(end.col).min(last_col)
                } else {
                    last_col
                };
                (from, to)
            }
        };
        if from <= to {
            current.push_str(&row_text(row, from, to));
        }
        if !row.soft_wrapped {
            lines.push(current.trim_end_matches(' ').to_string());
            current.clear();
        }
    }
    if !current.is_empty() {
        lines.push(current.trim_end_matches(' ').to_string());
    }
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}
