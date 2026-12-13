//! 浮层内的单行文本输入。
//!
//! 编辑单位是字形簇：光标恒落在字形簇边界上，宽字符、组合序列与家庭 emoji
//! 都整簇移动与删除。以全选状态打开时，第一次插入或退格清空整段。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// 单行输入：文本与光标位置。光标位置是字节偏移，且恒落在字形簇边界上。
pub struct TextInput {
    text: String,
    cursor: usize,
    /// 下一次插入或退格是否替换整段。
    replace_on_type: bool,
    /// 最近一次被 kill 的内容，供 yank 粘回。
    killed: String,
}

impl TextInput {
    /// 以给定初值开始，光标在末尾。
    pub fn new(initial: &str) -> Self {
        let mut input = Self {
            text: String::new(),
            cursor: 0,
            replace_on_type: false,
            killed: String::new(),
        };
        input.insert(initial);
        input
    }

    /// 以给定初值开始并处于全选状态：第一次插入或退格替换整段。
    pub fn new_prefilled(initial: &str) -> Self {
        let mut input = Self::new(initial);
        input.replace_on_type = true;
        input
    }

    /// 当前文本。
    pub fn value(&self) -> &str {
        &self.text
    }

    /// 光标字节偏移。
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// 是否处于整段替换态。
    pub fn replace_on_type(&self) -> bool {
        self.replace_on_type
    }

    /// 清空文本并退出替换态。
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.replace_on_type = false;
    }

    /// 去掉首尾空白并退出替换态；光标随左侧被去掉的空白前移。
    pub fn trim(&mut self) {
        let leading = self.text.len() - self.text.trim_start().len();
        self.text = self.text.trim().to_string();
        self.cursor = self.cursor.saturating_sub(leading).min(self.text.len());
        self.replace_on_type = false;
        self.repair_cursor();
    }

    /// 插入一段文本；控制字符归一为空格，整段替换态下先清空。
    pub fn insert(&mut self, text: &str) -> bool {
        let normalized = normalize(text);
        if normalized.is_empty() {
            return false;
        }
        let content_changed = !self.replace_on_type || self.text != normalized;
        if self.replace_on_type {
            self.clear();
        }
        self.text.insert_str(self.cursor, &normalized);
        self.cursor += normalized.len();
        self.repair_cursor();
        content_changed
    }

    /// 删除光标前的一个字形簇；替换态下清空整段。
    pub fn backspace(&mut self) {
        if self.replace_on_type {
            self.clear();
            return;
        }
        self.remove(self.previous(), self.cursor, false);
    }

    /// 删除光标处的一个字形簇。
    pub fn delete(&mut self) {
        self.remove(self.cursor, self.next(), false);
    }

    /// 光标左移一个字字形簇。
    pub fn left(&mut self) {
        self.cursor = self.previous();
        self.replace_on_type = false;
    }

    /// 光标右移一个字形簇。
    pub fn right(&mut self) {
        self.cursor = self.next();
        self.replace_on_type = false;
    }

    /// 光标移到行首。
    pub fn home(&mut self) {
        self.cursor = 0;
        self.replace_on_type = false;
    }

    /// 光标移到行尾。
    pub fn end(&mut self) {
        self.cursor = self.text.len();
        self.replace_on_type = false;
    }

    /// 光标移到前一个词边界。
    pub fn word_left(&mut self) {
        self.cursor = self.word_boundary(true);
        self.replace_on_type = false;
    }

    /// 光标移到后一个词边界。
    pub fn word_right(&mut self) {
        self.cursor = self.word_boundary(false);
        self.replace_on_type = false;
    }

    /// 删除光标到行首之间；内容进入 kill 缓冲。
    pub fn kill_to_start(&mut self) {
        self.remove(0, self.cursor, true);
    }

    /// 删除光标到行尾之间；内容进入 kill 缓冲。
    pub fn kill_to_end(&mut self) {
        let end = self.text.len();
        self.remove(self.cursor, end, true);
    }

    /// 删除光标前的词；内容进入 kill 缓冲。
    pub fn kill_word(&mut self) {
        self.remove(self.word_boundary(true), self.cursor, true);
    }

    /// 删除光标后的词；内容进入 kill 缓冲。
    pub fn delete_word(&mut self) {
        self.remove(self.cursor, self.word_boundary(false), true);
    }

    /// 把最近一次 kill 的内容粘回光标处。
    pub fn yank(&mut self) {
        let killed = self.killed.clone();
        if !killed.is_empty() {
            self.insert(&killed);
        }
    }

    /// 处理一个按键；返回 `Some(content_changed)`，`None` 表示不归输入框管。
    pub fn key(&mut self, key: KeyEvent) -> Option<bool> {
        if matches!(key.code, KeyCode::Enter | KeyCode::Esc) {
            return None;
        }
        let previous_len = self.text.len();
        let before = self.cursor;
        let ctrl = key.modifiers == KeyModifiers::CONTROL;
        let alt = key.modifiers == KeyModifiers::ALT;
        let plain = key.modifiers.is_empty();
        let movement = match key.code {
            KeyCode::Left if plain => Some(self.previous()),
            KeyCode::Char('b') if ctrl => Some(self.previous()),
            KeyCode::Right if plain => Some(self.next()),
            KeyCode::Char('f') if ctrl => Some(self.next()),
            KeyCode::Home if plain => Some(0),
            KeyCode::Char('a') if ctrl => Some(0),
            KeyCode::End if plain => Some(self.text.len()),
            KeyCode::Char('e') if ctrl => Some(self.text.len()),
            KeyCode::Char('b') if alt => Some(self.word_boundary(true)),
            KeyCode::Char('f') if alt => Some(self.word_boundary(false)),
            _ => None,
        };
        if let Some(position) = movement {
            self.cursor = position;
            self.replace_on_type = false;
        } else {
            match key.code {
                KeyCode::Backspace if plain => self.backspace(),
                KeyCode::Char('h') if ctrl => self.backspace(),
                KeyCode::Delete if plain => self.delete(),
                KeyCode::Char('d') if ctrl => self.delete(),
                KeyCode::Char('u') if ctrl => self.kill_to_start(),
                KeyCode::Char('k') if ctrl => self.kill_to_end(),
                KeyCode::Char('w') if ctrl => self.kill_word(),
                KeyCode::Backspace if ctrl || alt => self.kill_word(),
                KeyCode::Char('d') if alt => self.delete_word(),
                KeyCode::Char('y') if ctrl => self.yank(),
                KeyCode::Char(character)
                    if key
                        .modifiers
                        .difference(KeyModifiers::SHIFT)
                        .is_empty() =>
                {
                    self.insert(&character.to_string());
                }
                _ => return None,
            }
        }
        Some(self.text.len() != previous_len || self.cursor != before)
    }

    /// 文本的显示宽度（单元格）。
    pub fn width(&self) -> u16 {
        self.text.width().min(u16::MAX as usize) as u16
    }

    /// 按字形簇裁剪编辑行，留一格显示当前光标。取自 herdr text_editor::viewport（Apache-2.0）。
    pub fn viewport(&self, width: u16) -> (&str, u16) {
        let mut start = self.cursor;
        let mut cells = 0;
        for (index, grapheme) in self.before_cursor().grapheme_indices(true).rev() {
            let next = cells + grapheme.width();
            if next >= usize::from(width) { break; }
            start = index;
            cells = next;
        }
        let mut end = self.cursor;
        let mut used = cells;
        for (index, grapheme) in self.after_cursor().grapheme_indices(true) {
            used += grapheme.width();
            if used > usize::from(width) { break; }
            end = self.cursor + index + grapheme.len();
        }
        (&self.text[start..end], cells as u16)
    }

    /// 光标之前的那段文本；用于在光标处画竖线。
    pub fn before_cursor(&self) -> &str {
        &self.text[..self.cursor]
    }

    /// 光标之后的文本。
    pub fn after_cursor(&self) -> &str {
        &self.text[self.cursor..]
    }

    /// 插入与删除可能跨字形簇合并，编辑后把光标吸附到整簇之前。
    fn repair_cursor(&mut self) {
        self.cursor = self
            .text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .find(|index| *index >= self.cursor)
            .unwrap_or(self.text.len());
    }

    fn previous(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map(|(index, _)| index)
            .unwrap_or(0)
    }

    fn next(&self) -> usize {
        self.cursor
            + self.text[self.cursor..]
                .graphemes(true)
                .next()
                .map(str::len)
                .unwrap_or(0)
    }

    /// 前后一个词边界：空白、词字符与标点三段各自成词。
    fn word_boundary(&self, backward: bool) -> usize {
        let class = |grapheme: &str| {
            let character = grapheme.chars().next().unwrap_or(' ');
            if character.is_whitespace() {
                0
            } else if character.is_alphanumeric() || character == '_' {
                1
            } else {
                2
            }
        };
        let mut boundary = self.cursor;
        let mut run = 0;
        if backward {
            for (index, grapheme) in self.text[..self.cursor].grapheme_indices(true).rev() {
                let current = class(grapheme);
                if run != 0 && current != run {
                    break;
                }
                run = current;
                boundary = index;
            }
        } else {
            for (index, grapheme) in self.text[self.cursor..].grapheme_indices(true) {
                let current = class(grapheme);
                if run != 0 && current != run {
                    break;
                }
                run = current;
                boundary = self.cursor + index + grapheme.len();
            }
        }
        boundary
    }

    fn remove(&mut self, start: usize, end: usize, kill: bool) {
        self.replace_on_type = false;
        if start == end {
            return;
        }
        if kill {
            self.killed = self.text[start..end].to_string();
        }
        self.text.replace_range(start..end, "");
        self.cursor = start;
        self.repair_cursor();
    }
}

/// 控制字符归一：`\r\n` 与 `\n`、`\t` 变空格，其余控制字符丢弃。
fn normalize(text: &str) -> String {
    let mut normalized = String::new();
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\r' => {
                if characters.peek() == Some(&'\n') {
                    characters.next();
                }
                normalized.push(' ');
            }
            '\n' | '\t' => normalized.push(' '),
            character if !character.is_control() => normalized.push(character),
            _ => {}
        }
    }
    normalized
}
