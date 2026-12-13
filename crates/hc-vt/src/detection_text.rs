//! 屏幕文本构造：把本地视口单元格还原为规则引擎看到的文本。

use crate::data::Wide;
use crate::screen_text::{KITTY_UNICODE_PLACEHOLDER, ScreenTextRow};

/// 取 `rows` 的末 `lines` 行，逐行跳过 spacer-tail、把 kitty 占位符与空
/// 单元格写成空格、`trim_end`，行间以 `\n` 连接并补一个尾换行。
pub fn screen_text(rows: &[ScreenTextRow], lines: usize) -> String {
    if lines == 0 || rows.is_empty() {
        return String::new();
    }
    let start = rows.len().saturating_sub(lines);
    let mut text = String::new();
    for (index, row) in rows[start..].iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        let mut line = String::new();
        for cell in &row.cells {
            if cell.wide == Wide::SpacerTail {
                continue;
            }
            if cell.graphemes.is_empty()
                || cell.graphemes.first().copied() == Some(KITTY_UNICODE_PLACEHOLDER)
            {
                line.push(' ');
            } else {
                for codepoint in &cell.graphemes {
                    line.push(char::from_u32(*codepoint).unwrap_or(char::REPLACEMENT_CHARACTER));
                }
            }
        }
        text.push_str(line.trim_end());
    }
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen_text::ScreenTextCell;

    fn cell(wide: Wide, graphemes: &[u32]) -> ScreenTextCell {
        ScreenTextCell {
            wide,
            graphemes: graphemes.to_vec(),
        }
    }

    fn row(cells: Vec<ScreenTextCell>) -> ScreenTextRow {
        ScreenTextRow {
            cells,
            soft_wrapped: false,
            wrap_continuation: false,
        }
    }

    #[test]
    fn builds_exact_text_from_viewport_cells() {
        let rows = vec![
            row(vec![
                cell(Wide::Wide, &['你' as u32]),
                cell(Wide::SpacerTail, &[]),
                cell(Wide::Narrow, &['a' as u32]),
                cell(Wide::Narrow, &[]),
                cell(Wide::Narrow, &[]),
            ]),
            row(vec![
                cell(Wide::Narrow, &[KITTY_UNICODE_PLACEHOLDER]),
                cell(Wide::Narrow, &['b' as u32]),
                cell(Wide::Narrow, &[' ' as u32]),
            ]),
            row(vec![cell(Wide::Narrow, &[])]),
        ];
        assert_eq!(screen_text(&rows, rows.len()), "你a\n b\n\n");
    }

    #[test]
    fn keeps_only_the_last_requested_rows() {
        let rows = vec![
            row(vec![cell(Wide::Narrow, &['x' as u32])]),
            row(vec![cell(Wide::Narrow, &['y' as u32])]),
            row(vec![cell(Wide::Narrow, &['z' as u32])]),
        ];
        assert_eq!(screen_text(&rows, 2), "y\nz\n");
    }
}
