//! copy mode 的 motion：按单元格类别与 logical line 边界求目标位置。
//!
//! 原子分类照上游：空白、ASCII 小词分隔符、词。小词在分隔符处断开，大词只
//! 在空白处断开；段落边界是最接近的非空行（只含空白的行）。

use hc_vt::{ScreenTextRow, Wide};

use crate::selection::text::cell_text;
use crate::selection::word::is_word_char;
use crate::selection::{Motion, Point};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextClass {
    Whitespace,
    Separator,
    Word,
}

#[derive(Debug, Clone, Copy)]
struct Atom {
    point: Option<Point>,
    end_col: u16,
    class: TextClass,
}

/// 计算 motion 的目标位置。`rows[i]` 是绝对行 `first_row + i`，`width` 是 pane
/// 内容宽度（列数）。
pub fn target(
    rows: &[ScreenTextRow],
    first_row: usize,
    cursor: Point,
    motion: Motion,
    width: u16,
) -> Point {
    let cursor = clamp_point(cursor, first_row, rows.len(), width);
    match motion {
        Motion::LineEnd => line_edge(rows, first_row, cursor, width, true),
        Motion::FirstNonBlank => line_edge(rows, first_row, cursor, width, false),
        Motion::PreviousParagraph => paragraph(rows, first_row, cursor, -1).unwrap_or(cursor),
        Motion::NextParagraph => paragraph(rows, first_row, cursor, 1).unwrap_or(cursor),
        _ => {
            let atoms = atoms(rows, first_row);
            let Some(current) = atoms.iter().position(|atom| {
                atom.point.is_some_and(|point| {
                    point.row == cursor.row && cursor.col >= point.col && cursor.col <= atom.end_col
                })
            }) else {
                return cursor;
            };
            let found = match motion {
                Motion::NextWordStart => next_word_start(&atoms, current),
                Motion::PreviousWordStart => previous_word_start(&atoms, current),
                Motion::NextWordEnd => next_word_end(&atoms, current),
                Motion::NextBigWordStart => next_big_word_start(&atoms, current),
                Motion::PreviousBigWordStart => previous_big_word_start(&atoms, current),
                Motion::NextBigWordEnd => next_big_word_end(&atoms, current),
                _ => None,
            };
            found
                .map(|point| clamp_point(point, first_row, rows.len(), width))
                .unwrap_or(cursor)
        }
    }
}

fn clamp_point(point: Point, first_row: usize, rows: usize, width: u16) -> Point {
    let col = point.col.min(width.saturating_sub(1));
    if rows == 0 {
        return Point::new(first_row, col);
    }
    let last_row = first_row.saturating_add(rows - 1);
    let row = point.row.clamp(first_row, last_row);
    Point::new(row, col)
}

fn text_class(text: &str) -> TextClass {
    let Some(ch) = text.chars().next() else {
        return TextClass::Whitespace;
    };
    if ch.is_whitespace() {
        TextClass::Whitespace
    } else if is_word_char(ch) {
        TextClass::Word
    } else {
        TextClass::Separator
    }
}

fn atoms(rows: &[ScreenTextRow], first_row: usize) -> Vec<Atom> {
    let mut atoms: Vec<Atom> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let row_abs = first_row.saturating_add(index);
        for (col, cell) in row.cells.iter().enumerate() {
            let Ok(col) = u16::try_from(col) else {
                break;
            };
            match cell.wide {
                Wide::SpacerTail => continue,
                Wide::SpacerHead => {
                    atoms.push(Atom {
                        point: Some(Point::new(row_abs, col)),
                        end_col: col,
                        class: atoms
                            .last()
                            .map_or(TextClass::Whitespace, |atom| atom.class),
                    });
                    continue;
                }
                Wide::Narrow | Wide::Wide => {}
            }
            let width = if cell.wide == Wide::Wide { 2 } else { 1 };
            let text = cell_text(cell);
            atoms.push(Atom {
                point: Some(Point::new(row_abs, col)),
                end_col: col.saturating_add(width - 1),
                class: text_class(&text),
            });
        }
        if !row.soft_wrapped {
            atoms.push(Atom {
                point: None,
                end_col: 0,
                class: TextClass::Whitespace,
            });
        }
    }
    atoms
}

fn line_edge(
    rows: &[ScreenTextRow],
    first_row: usize,
    cursor: Point,
    width: u16,
    last: bool,
) -> Point {
    let Some(row) = cursor
        .row
        .checked_sub(first_row)
        .and_then(|index| rows.get(index))
    else {
        return cursor;
    };
    let mut found = None;
    for (col, cell) in row.cells.iter().enumerate() {
        if cell.wide == Wide::SpacerTail || cell.wide == Wide::SpacerHead {
            continue;
        }
        let text = cell_text(cell);
        if !text.chars().any(|ch| !ch.is_whitespace()) {
            continue;
        }
        let Ok(col) = u16::try_from(col) else {
            break;
        };
        found = Some(col);
        if !last {
            break;
        }
    }
    Point::new(
        cursor.row,
        found.unwrap_or(0).min(width.saturating_sub(1)),
    )
}

fn paragraph(
    rows: &[ScreenTextRow],
    first_row: usize,
    cursor: Point,
    direction: i8,
) -> Option<Point> {
    if rows.is_empty() || direction == 0 {
        return None;
    }
    let mut index = cursor.row.checked_sub(first_row)?;
    if index >= rows.len() {
        return None;
    }
    loop {
        if direction < 0 {
            index = index.checked_sub(1)?;
        } else {
            index = index.checked_add(1)?;
            if index >= rows.len() {
                return None;
            }
        }
        if row_is_blank(&rows[index]) {
            return Some(Point::new(
                first_row.saturating_add(index),
                cursor.col,
            ));
        }
    }
}

fn row_is_blank(row: &ScreenTextRow) -> bool {
    row.cells
        .iter()
        .all(|cell| cell_text(cell).chars().all(char::is_whitespace))
}

fn next_word_start(atoms: &[Atom], current: usize) -> Option<Point> {
    let current_class = atoms.get(current)?.class;
    let mut next = current.saturating_add(1);
    if current_class != TextClass::Whitespace {
        while atoms
            .get(next)
            .is_some_and(|atom| atom.class == current_class)
        {
            next += 1;
        }
    }
    while atoms
        .get(next)
        .is_some_and(|atom| atom.class == TextClass::Whitespace)
    {
        next += 1;
    }
    next_point(atoms, next)
}

fn previous_word_start(atoms: &[Atom], current: usize) -> Option<Point> {
    let mut previous = current.checked_sub(1)?;
    while atoms
        .get(previous)
        .is_some_and(|atom| atom.class == TextClass::Whitespace)
    {
        previous = previous.checked_sub(1)?;
    }
    let class = atoms.get(previous)?.class;
    while previous > 0
        && atoms
            .get(previous - 1)
            .is_some_and(|atom| atom.class == class)
    {
        previous -= 1;
    }
    previous_point(atoms, previous)
}

fn next_word_end(atoms: &[Atom], current: usize) -> Option<Point> {
    let mut next = current.saturating_add(1);
    while atoms
        .get(next)
        .is_some_and(|atom| atom.class == TextClass::Whitespace)
    {
        next += 1;
    }
    let class = atoms.get(next)?.class;
    while atoms
        .get(next + 1)
        .is_some_and(|atom| atom.class == class)
    {
        next += 1;
    }
    previous_point(atoms, next)
}

fn next_big_word_start(atoms: &[Atom], current: usize) -> Option<Point> {
    let mut next = current.saturating_add(1);
    if atoms
        .get(current)
        .is_some_and(|atom| atom.class != TextClass::Whitespace)
    {
        while atoms
            .get(next)
            .is_some_and(|atom| atom.class != TextClass::Whitespace)
        {
            next += 1;
        }
    }
    while atoms
        .get(next)
        .is_some_and(|atom| atom.class == TextClass::Whitespace)
    {
        next += 1;
    }
    next_point(atoms, next)
}

fn previous_big_word_start(atoms: &[Atom], current: usize) -> Option<Point> {
    let mut previous = current.checked_sub(1)?;
    while atoms
        .get(previous)
        .is_some_and(|atom| atom.class == TextClass::Whitespace)
    {
        previous = previous.checked_sub(1)?;
    }
    while previous > 0
        && atoms
            .get(previous - 1)
            .is_some_and(|atom| atom.class != TextClass::Whitespace)
    {
        previous -= 1;
    }
    previous_point(atoms, previous)
}

fn next_big_word_end(atoms: &[Atom], current: usize) -> Option<Point> {
    let mut next = current.saturating_add(1);
    while atoms
        .get(next)
        .is_some_and(|atom| atom.class == TextClass::Whitespace)
    {
        next += 1;
    }
    atoms.get(next)?;
    while atoms
        .get(next + 1)
        .is_some_and(|atom| atom.class != TextClass::Whitespace)
    {
        next += 1;
    }
    previous_point(atoms, next)
}

fn next_point(atoms: &[Atom], mut index: usize) -> Option<Point> {
    while let Some(atom) = atoms.get(index) {
        if let Some(point) = atom.point {
            return Some(point);
        }
        index += 1;
    }
    None
}

fn previous_point(atoms: &[Atom], mut index: usize) -> Option<Point> {
    loop {
        let point = atoms.get(index)?.point;
        if point.is_some() {
            return point;
        }
        index = index.checked_sub(1)?;
    }
}
