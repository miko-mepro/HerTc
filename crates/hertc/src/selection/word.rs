//! 双击选词的词边界。
//!
//! 词是同一行内连续的非分隔单元格；分隔规则与 copy mode 的小词一致：
//! 空白与上游 `COPY_MODE_WORD_SEPARATORS` 里的 ASCII 标点都分隔词。

use hc_vt::{ScreenTextCell, Wide};

use crate::selection::text::cell_text;

/// 上游 `COPY_MODE_WORD_SEPARATORS`：小词在标点处断开。
const WORD_SEPARATORS: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^`{|}~";

/// 一个字符是否属于词：非空白且不在小词分隔符表里。
pub(crate) fn is_word_char(ch: char) -> bool {
    !ch.is_whitespace() && !(ch.is_ascii() && WORD_SEPARATORS.contains(ch))
}

#[derive(Debug, Clone, Copy)]
struct CellSpan {
    start: u16,
    end: u16,
    word: bool,
}

/// 这一行里包含 `col` 的词区间，两端都含；空行或落在空白上时 `None`。
pub fn word_at(cells: &[ScreenTextCell], col: u16) -> Option<(u16, u16)> {
    let spans = spans(cells);
    let clicked = spans
        .iter()
        .position(|span| span.start <= col && col <= span.end)?;
    if !spans[clicked].word {
        return None;
    }

    let mut start = clicked;
    while start > 0 && spans[start - 1].word {
        start -= 1;
    }
    let mut end = clicked;
    while end + 1 < spans.len() && spans[end + 1].word {
        end += 1;
    }
    Some((spans[start].start, spans[end].end))
}

/// 把单元格映射到展示列；宽字符占两列，spacer tail 不单独成词。
fn spans(cells: &[ScreenTextCell]) -> Vec<CellSpan> {
    let mut spans = Vec::with_capacity(cells.len());
    let mut next_col = 0u16;
    for cell in cells {
        if cell.wide == Wide::SpacerTail {
            next_col = next_col.saturating_add(1);
            continue;
        }
        let width = if cell.wide == Wide::Wide { 2 } else { 1 };
        let start = next_col;
        let end = next_col.saturating_add(width - 1);
        next_col = next_col.saturating_add(width);
        let text = cell_text(cell);
        let word = text.chars().next().is_some_and(is_word_char);
        spans.push(CellSpan { start, end, word });
    }
    spans
}
