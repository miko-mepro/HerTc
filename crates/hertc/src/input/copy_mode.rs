//! copy mode 的状态：进入、退出与按键归属。
//!
//! 同一时间只有一个 pane 处于 copy mode，状态与 `Mode::Copy` 同进同出：
//! 进入时记录该 pane 的滚动位置与内容尺寸，移动游标与建选区都在绝对屏幕行
//! 坐标上做，退出时把滚动位置还原。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hc_vt::{ScreenTextRow, Wide};
use unicode_width::UnicodeWidthStr;

use crate::overlay::text_input::TextInput;
use crate::render::vt::Scrollback;
use crate::selection::motion;
use crate::selection::search::{self, Direction, SearchMatch};
use crate::selection::text::selection_text;
use crate::selection::{Motion, Point, Selection};

/// 一次按键之后调用方要做的事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyOutcome {
    /// 按键被消费，状态可能变化。
    Handled,
    /// 退出 copy mode，没有要写的文本。
    Exit,
    /// 退出 copy mode，并把这段文本写进剪贴板。
    Copy(String),
}

/// 搜索提示态：方向与正在编辑的查询。
pub struct SearchPrompt {
    /// `/` 是前向，`?` 是反向。
    pub direction: Direction,
    /// 复用的单行输入编辑器。
    pub input: TextInput,
}

impl SearchPrompt {
    fn new(direction: Direction) -> Self {
        Self {
            direction,
            input: TextInput::new(""),
        }
    }
}

impl std::fmt::Debug for SearchPrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchPrompt")
            .field("direction", &self.direction)
            .field("query", &self.input.value())
            .field("cursor", &self.input.cursor())
            .finish()
    }
}

impl Clone for SearchPrompt {
    fn clone(&self) -> Self {
        let mut input = TextInput::new(self.input.value());
        while input.cursor() > self.input.cursor() {
            input.left();
        }
        Self {
            direction: self.direction,
            input,
        }
    }
}

impl PartialEq for SearchPrompt {
    fn eq(&self, other: &Self) -> bool {
        self.direction == other.direction
            && self.input.value() == other.input.value()
            && self.input.cursor() == other.input.cursor()
    }
}

impl Eq for SearchPrompt {}

/// 聚焦 pane 的 copy 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyState {
    /// 处于 copy mode 的 pane。
    pub pane: String,
    /// 光标位置，屏幕绝对行加列。
    pub cursor: Point,
    /// 选区；尚未开始建选区时为空。
    pub selection: Option<Selection>,
    /// 进入时的滚动位置，退出时还原。
    pub entry_offset_from_bottom: usize,
    /// 当前滚动位置（离底部多少行）；移动把光标移出视口时由 copy mode 调整。
    pub offset_from_bottom: usize,
    /// 该 pane 当前可滚的最大行数。
    pub max_offset_from_bottom: usize,
    /// 该 pane 视口一次可见的行数。
    pub viewport_rows: u16,
    /// 该 pane 内容区的列数与行数。
    pub content: (u16, u16),
    /// 已提交的查询；空表示没有查询。
    pub query: String,
    /// 查询方向；没有查询时为 `None`。
    pub direction: Option<Direction>,
    /// 当前查询的全部命中，按行号、列号升序。
    pub matches: Vec<SearchMatch>,
    /// 当前命中下标。
    pub current: Option<usize>,
    /// 搜索提示态。
    pub prompt: Option<SearchPrompt>,
    /// 上次读取到的内容指纹，用来发现 pane 的新输出。
    content_hash: u64,
}

impl CopyState {
    /// 从当前帧的程序光标进入，光标不可见时从内容区末行首列进入。
    pub fn enter(
        pane: impl Into<String>,
        scroll: Scrollback,
        content: (u16, u16),
        cursor: Option<(u16, u16)>,
    ) -> Self {
        let (col, viewport_row) = cursor
            .filter(|&(x, y)| scroll.offset_from_bottom == 0 && x < content.0 && y < content.1)
            .unwrap_or((0, content.1.saturating_sub(1)));
        let row = crate::selection::geom::absolute_row(viewport_row, scroll);
        Self {
            pane: pane.into(),
            cursor: Point::new(row, col),
            selection: None,
            entry_offset_from_bottom: scroll.offset_from_bottom,
            offset_from_bottom: scroll.offset_from_bottom,
            max_offset_from_bottom: scroll.max_offset_from_bottom,
            viewport_rows: scroll.viewport_rows,
            content,
            query: String::new(),
            direction: None,
            matches: Vec::new(),
            current: None,
            prompt: None,
            content_hash: 0,
        }
    }

    /// 该 pane 视口第一行的绝对屏幕行。
    pub fn viewport_start_row(&self) -> usize {
        self.max_offset_from_bottom
            .saturating_sub(self.offset_from_bottom)
    }

    /// 退出时要恢复的滚动位置。
    pub fn exit_offset(&self) -> usize {
        self.entry_offset_from_bottom
    }

    /// 模式条一行文本。
    pub fn bar_text(&self) -> String {
        crate::render::chrome::copy_bar_text(self)
    }

    /// 搜索提示态下光标在 [`Self::bar_text`] 里的列；其余状态 `None`。
    pub fn bar_cursor(&self) -> Option<u16> {
        let prompt = self.prompt.as_ref()?;
        let marker = match prompt.direction {
            Direction::Forward => '/',
            Direction::Backward => '?',
        };
        let prefix = format!("COPY {marker}").chars().count();
        let offset = usize::try_from(UnicodeWidthStr::width(prompt.input.before_cursor()))
            .unwrap_or(usize::MAX);
        u16::try_from(prefix.saturating_add(offset)).ok()
    }

    /// 路由一个按键；未识别的按键消费掉（不下发、不触发动作）。
    pub fn press(
        &mut self,
        key: KeyEvent,
        rows: &dyn Fn(usize, usize) -> Vec<ScreenTextRow>,
    ) -> CopyOutcome {
        if self.prompt.is_some() {
            return self.press_prompt(key, rows);
        }

        match key.code {
            KeyCode::Esc => return self.escape(),
            KeyCode::Enter => return self.copy_and_exit(rows),
            KeyCode::Left => {
                self.move_cursor(0, -1);
                return CopyOutcome::Handled;
            }
            KeyCode::Down => {
                self.move_cursor(1, 0);
                return CopyOutcome::Handled;
            }
            KeyCode::Up => {
                self.move_cursor(-1, 0);
                return CopyOutcome::Handled;
            }
            KeyCode::Right => {
                self.move_cursor(0, 1);
                return CopyOutcome::Handled;
            }
            KeyCode::PageUp => {
                self.move_page(-1, false);
                return CopyOutcome::Handled;
            }
            KeyCode::PageDown => {
                self.move_page(1, false);
                return CopyOutcome::Handled;
            }
            KeyCode::Home => {
                self.set_col(0);
                return CopyOutcome::Handled;
            }
            KeyCode::End => {
                self.move_motion(Motion::LineEnd, rows);
                return CopyOutcome::Handled;
            }
            _ => {}
        }

        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('b') => {
                    self.move_page(-1, false);
                    return CopyOutcome::Handled;
                }
                KeyCode::Char('f') => {
                    self.move_page(1, false);
                    return CopyOutcome::Handled;
                }
                KeyCode::Char('u') => {
                    self.move_page(-1, true);
                    return CopyOutcome::Handled;
                }
                KeyCode::Char('d') => {
                    self.move_page(1, true);
                    return CopyOutcome::Handled;
                }
                _ => return CopyOutcome::Handled,
            }
        }

        let Some(command) = command_char(&key) else {
            return CopyOutcome::Handled;
        };
        match command {
            'q' => CopyOutcome::Exit,
            'y' => self.copy_and_exit(rows),
            'v' | ' ' => {
                self.selection = Some(Selection::character(self.pane.clone(), self.cursor));
                CopyOutcome::Handled
            }
            'V' => {
                self.selection = Some(Selection::linewise(self.pane.clone(), self.cursor));
                CopyOutcome::Handled
            }
            'h' => {
                self.move_cursor(0, -1);
                CopyOutcome::Handled
            }
            'j' => {
                self.move_cursor(1, 0);
                CopyOutcome::Handled
            }
            'k' => {
                self.move_cursor(-1, 0);
                CopyOutcome::Handled
            }
            'l' => {
                self.move_cursor(0, 1);
                CopyOutcome::Handled
            }
            'g' => {
                self.move_history(true);
                CopyOutcome::Handled
            }
            'G' => {
                self.move_history(false);
                CopyOutcome::Handled
            }
            '0' => {
                self.set_col(0);
                CopyOutcome::Handled
            }
            '^' => {
                self.move_motion(Motion::FirstNonBlank, rows);
                CopyOutcome::Handled
            }
            '$' => {
                self.move_motion(Motion::LineEnd, rows);
                CopyOutcome::Handled
            }
            '/' => {
                self.prompt = Some(SearchPrompt::new(Direction::Forward));
                CopyOutcome::Handled
            }
            '?' => {
                self.prompt = Some(SearchPrompt::new(Direction::Backward));
                CopyOutcome::Handled
            }
            'n' => {
                self.repeat_search(false, rows);
                CopyOutcome::Handled
            }
            'N' => {
                self.repeat_search(true, rows);
                CopyOutcome::Handled
            }
            'w' => {
                self.move_motion(Motion::NextWordStart, rows);
                CopyOutcome::Handled
            }
            'b' => {
                self.move_motion(Motion::PreviousWordStart, rows);
                CopyOutcome::Handled
            }
            'e' => {
                self.move_motion(Motion::NextWordEnd, rows);
                CopyOutcome::Handled
            }
            'W' => {
                self.move_motion(Motion::NextBigWordStart, rows);
                CopyOutcome::Handled
            }
            'B' => {
                self.move_motion(Motion::PreviousBigWordStart, rows);
                CopyOutcome::Handled
            }
            'E' => {
                self.move_motion(Motion::NextBigWordEnd, rows);
                CopyOutcome::Handled
            }
            '{' => {
                self.move_motion(Motion::PreviousParagraph, rows);
                CopyOutcome::Handled
            }
            '}' => {
                self.move_motion(Motion::NextParagraph, rows);
                CopyOutcome::Handled
            }
            _ => CopyOutcome::Handled,
        }
    }

    /// `esc`：有选区、查询或命中时先清空，否则退出。
    fn escape(&mut self) -> CopyOutcome {
        if self.selection.is_some()
            || !self.query.is_empty()
            || !self.matches.is_empty()
            || self.direction.is_some()
        {
            self.selection = None;
            self.query.clear();
            self.direction = None;
            self.matches.clear();
            self.current = None;
            CopyOutcome::Handled
        } else {
            CopyOutcome::Exit
        }
    }

    /// 搜索提示态：`esc` 取消，`enter` 提交，其余按键交给文本输入。
    fn press_prompt(
        &mut self,
        key: KeyEvent,
        rows: &dyn Fn(usize, usize) -> Vec<ScreenTextRow>,
    ) -> CopyOutcome {
        match key.code {
            KeyCode::Esc => {
                self.prompt = None;
                CopyOutcome::Handled
            }
            KeyCode::Enter => {
                let Some(prompt) = self.prompt.take() else {
                    return CopyOutcome::Handled;
                };
                self.submit_search(prompt.input.value().to_string(), prompt.direction, rows);
                CopyOutcome::Handled
            }
            _ => {
                if let Some(prompt) = self.prompt.as_mut() {
                    prompt.input.key(key);
                }
                CopyOutcome::Handled
            }
        }
    }

    /// 提交查询：定位到该方向的第一个命中。
    fn submit_search(
        &mut self,
        query: String,
        direction: Direction,
        rows: &dyn Fn(usize, usize) -> Vec<ScreenTextRow>,
    ) {
        let all = self.read_all(rows);
        self.query = query;
        self.direction = Some(direction);
        if self.query.is_empty() {
            self.matches.clear();
            self.current = None;
            return;
        }
        self.matches = search::matches(&all, 0, &self.query);
        self.current = match direction {
            Direction::Forward => self
                .matches
                .iter()
                .position(|text_match| text_match.start >= self.cursor)
                .or_else(|| (!self.matches.is_empty()).then_some(0)),
            Direction::Backward => self
                .matches
                .iter()
                .rposition(|text_match| text_match.start < self.cursor)
                .or_else(|| (!self.matches.is_empty()).then(|| self.matches.len() - 1)),
        };
        self.focus_current();
    }

    /// `n`/`N`：按查询方向重复；`reverse` 取反。
    fn repeat_search(&mut self, reverse: bool, rows: &dyn Fn(usize, usize) -> Vec<ScreenTextRow>) {
        if self.query.is_empty() {
            return;
        }
        let Some(direction) = self.direction else {
            return;
        };
        let _all = self.read_all(rows);
        if self.matches.is_empty() {
            self.current = None;
            return;
        }
        let direction = if reverse {
            match direction {
                Direction::Forward => Direction::Backward,
                Direction::Backward => Direction::Forward,
            }
        } else {
            direction
        };
        let total = self.matches.len();
        let current = self.current.unwrap_or(0).min(total - 1);
        let next = match direction {
            Direction::Forward => (current + 1) % total,
            Direction::Backward => (current + total - 1) % total,
        };
        self.current = Some(next);
        self.focus_current();
    }

    /// 把光标移到当前命中的起点。
    fn focus_current(&mut self) {
        let Some(index) = self.current else {
            return;
        };
        let Some(text_match) = self.matches.get(index).copied() else {
            return;
        };
        self.cursor = text_match.start;
        self.clamp_cursor();
        self.reveal_cursor();
        self.sync_selection();
    }

    /// `y`/`enter`：有选区取选区，有命中取命中，两者都无时只退出。
    fn copy_and_exit(&mut self, rows: &dyn Fn(usize, usize) -> Vec<ScreenTextRow>) -> CopyOutcome {
        let all = self.read_all(rows);
        if let Some(selection) = self.selection.as_ref() {
            return CopyOutcome::Copy(selected_text(&all, selection));
        }
        if let Some(text_match) = self
            .current
            .and_then(|index| self.matches.get(index))
            .copied()
        {
            let mut selection = Selection::character(self.pane.clone(), text_match.start);
            selection.extend(text_match.end);
            return CopyOutcome::Copy(selected_text(&all, &selection));
        }
        CopyOutcome::Exit
    }

    /// 读全部行；内容变化时刷新命中并更新可滚范围。
    fn read_all(
        &mut self,
        rows: &dyn Fn(usize, usize) -> Vec<ScreenTextRow>,
    ) -> Vec<ScreenTextRow> {
        let all = rows(0, usize::MAX);
        let hash = content_hash(&all);
        let viewport = usize::from(self.viewport_rows).max(1);
        let max = all.len().saturating_sub(viewport);
        if hash != self.content_hash {
            self.content_hash = hash;
            self.max_offset_from_bottom = max;
            self.refresh_search(&all);
        }
        self.clamp_cursor();
        all
    }

    /// 内容变化后重算命中；光标仍落在某个命中上时保留它。
    fn refresh_search(&mut self, all: &[ScreenTextRow]) {
        if self.query.is_empty() {
            self.matches.clear();
            self.current = None;
            return;
        }
        let previous = self
            .current
            .and_then(|index| self.matches.get(index))
            .copied();
        let matches = search::matches(all, 0, &self.query);
        let current = previous
            .and_then(|old| matches.iter().position(|text_match| *text_match == old))
            .or_else(|| {
                matches
                    .iter()
                    .position(|text_match| text_match.start == self.cursor)
            })
            .or_else(|| {
                matches.iter().position(|text_match| {
                    self.cursor >= text_match.start && self.cursor <= text_match.end
                })
            });
        self.matches = matches;
        self.current = current;
    }

    /// 逐格移动；列夹在内容宽度内，行夹在全部屏幕行内。
    fn move_cursor(&mut self, row_delta: i32, col_delta: i32) {
        if row_delta < 0 {
            self.cursor.row = self
                .cursor
                .row
                .saturating_sub(row_delta.unsigned_abs() as usize);
        } else if row_delta > 0 {
            self.cursor.row = self.cursor.row.saturating_add(row_delta as usize);
        }
        if col_delta < 0 {
            self.cursor.col = self
                .cursor
                .col
                .saturating_sub(col_delta.unsigned_abs() as u16);
        } else if col_delta > 0 {
            self.cursor.col = self.cursor.col.saturating_add(col_delta as u16);
        }
        self.clamp_cursor();
        self.reveal_cursor();
        self.sync_selection();
    }

    /// 页移动：光标与视图同时移动一整页或半页。
    fn move_page(&mut self, direction: i8, half_page: bool) {
        let viewport = usize::from(self.viewport_rows).max(1);
        let lines = if half_page {
            (viewport / 2).max(1)
        } else {
            viewport
        };
        if direction < 0 {
            self.cursor.row = self.cursor.row.saturating_sub(lines);
            self.offset_from_bottom = self
                .offset_from_bottom
                .saturating_add(lines)
                .min(self.max_offset_from_bottom);
        } else {
            let last = self
                .max_offset_from_bottom
                .saturating_add(viewport)
                .saturating_sub(1);
            self.cursor.row = self.cursor.row.saturating_add(lines).min(last);
            self.offset_from_bottom = self.offset_from_bottom.saturating_sub(lines);
        }
        self.clamp_cursor();
        self.reveal_cursor();
        self.sync_selection();
    }

    /// `g`/`G`：历史首行或末行。
    fn move_history(&mut self, top: bool) {
        if top {
            self.cursor.row = 0;
            self.offset_from_bottom = self.max_offset_from_bottom;
        } else {
            let viewport = usize::from(self.viewport_rows).max(1);
            self.cursor.row = self
                .max_offset_from_bottom
                .saturating_add(viewport)
                .saturating_sub(1);
            self.offset_from_bottom = 0;
        }
        self.clamp_cursor();
        self.sync_selection();
    }

    /// 按 motion 移动光标。
    fn move_motion(
        &mut self,
        target_motion: Motion,
        rows: &dyn Fn(usize, usize) -> Vec<ScreenTextRow>,
    ) {
        let all = self.read_all(rows);
        self.cursor = motion::target(&all, 0, self.cursor, target_motion, self.content.0);
        self.clamp_cursor();
        self.reveal_cursor();
        self.sync_selection();
    }

    /// 光标移到指定列并同步选区。
    fn set_col(&mut self, col: u16) {
        self.cursor.col = col;
        self.clamp_cursor();
        self.sync_selection();
    }

    /// 把光标夹在 `[0, max_offset + viewport - 1]` 与 `[0, content.0 - 1]`。
    fn clamp_cursor(&mut self) {
        let viewport = usize::from(self.viewport_rows).max(1);
        let last_row = self
            .max_offset_from_bottom
            .saturating_add(viewport)
            .saturating_sub(1);
        self.cursor.row = self.cursor.row.min(last_row);
        self.cursor.col = self.cursor.col.min(self.content.0.saturating_sub(1));
    }

    /// 光标移出视口时调整滚动位置，使光标可见。
    fn reveal_cursor(&mut self) {
        let viewport = usize::from(self.viewport_rows).max(1);
        let start = self.viewport_start_row();
        let end = start.saturating_add(viewport).saturating_sub(1);
        if self.cursor.row < start {
            self.offset_from_bottom = self.max_offset_from_bottom.saturating_sub(self.cursor.row);
        } else if self.cursor.row > end {
            let top = self.cursor.row.saturating_sub(viewport.saturating_sub(1));
            self.offset_from_bottom = self.max_offset_from_bottom.saturating_sub(top);
        }
        self.offset_from_bottom = self.offset_from_bottom.min(self.max_offset_from_bottom);
    }

    /// 选区端点跟随光标。
    fn sync_selection(&mut self) {
        if let Some(selection) = self.selection.as_mut() {
            selection.extend(self.cursor);
        }
    }
}

/// 取选区文本；行切片从选区首行开始，交给 `selection_text` 时首行同址。
fn selected_text(all: &[ScreenTextRow], selection: &Selection) -> String {
    let start = selection.line_span().0;
    let Some(rows) = all.get(start..) else {
        return String::new();
    };
    selection_text(rows, start, selection)
}

/// 内容指纹：行数、折行标记、每个单元格的宽字符标记与字形簇。
fn content_hash(rows: &[ScreenTextRow]) -> u64 {
    let mut hasher = DefaultHasher::new();
    rows.len().hash(&mut hasher);
    for row in rows {
        row.soft_wrapped.hash(&mut hasher);
        row.cells.len().hash(&mut hasher);
        for cell in &row.cells {
            let wide = match cell.wide {
                Wide::Narrow => 0u8,
                Wide::Wide => 1,
                Wide::SpacerTail => 2,
                Wide::SpacerHead => 3,
            };
            wide.hash(&mut hasher);
            cell.graphemes.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// 取 copy mode 的命令字符；带 `ctrl`/`alt` 的组合键不是命令。
fn command_char(key: &KeyEvent) -> Option<char> {
    if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
        return None;
    }
    let KeyCode::Char(character) = key.code else {
        return None;
    };
    if key.modifiers.contains(KeyModifiers::SHIFT) {
        Some(shifted_ascii_char(character).unwrap_or(character))
    } else {
        Some(character)
    }
}

/// 小写字母与部分符号在 `SHIFT` 下的字符；终端已给出大写时原样返回。
fn shifted_ascii_char(character: char) -> Option<char> {
    match character {
        'a'..='z' => Some(character.to_ascii_uppercase()),
        '1' => Some('!'),
        '2' => Some('@'),
        '3' => Some('#'),
        '4' => Some('$'),
        '5' => Some('%'),
        '6' => Some('^'),
        '7' => Some('&'),
        '8' => Some('*'),
        '9' => Some('('),
        '0' => Some(')'),
        '-' => Some('_'),
        '=' => Some('+'),
        '[' => Some('{'),
        ']' => Some('}'),
        '\\' => Some('|'),
        ';' => Some(':'),
        '\'' => Some('"'),
        ',' => Some('<'),
        '.' => Some('>'),
        '/' => Some('?'),
        '`' => Some('~'),
        _ => None,
    }
}
