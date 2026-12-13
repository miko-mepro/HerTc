//! 输入路由：模式栈 + 键位表 → 动作或原样按键。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::input::keys::{Action, Combo, KeyMap, Trigger};
use crate::input::modes::{Mode, ModeStack};

/// 路由结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Routed {
    /// 触发 TUI 动作。
    Action(Action),
    /// 触发键位表里第 `index` 条自定义命令。
    Command(usize),
    /// 原样交给聚焦终端编码。
    Key(KeyEvent),
    /// 被浮层或前缀等待消费。
    Ignored,
}

/// 导航模式的按键结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavigateKey {
    /// 结束预览。
    Cancel,
    /// 预览相邻的 space。
    Preview { forward: bool },
    /// 确认预览目标。
    Confirm,
    /// 移动 pane 焦点并保留预览。
    FocusPane(Action),
    /// 结束预览并派发动作或命令。
    Binding(Routed),
    /// 当前预览目标无法执行动作。
    Unavailable,
    /// 没有匹配的绑定。
    Ignored,
}

/// 输入路由器。
pub struct Router {
    map: KeyMap,
    stack: ModeStack,
    waiting_prefix: bool,
}

impl Router {
    /// 用给定键位表与默认模式栈。
    pub fn new(map: KeyMap) -> Self {
        Self {
            map,
            stack: ModeStack::new(),
            waiting_prefix: false,
        }
    }

    /// 键位表。
    pub fn map(&self) -> &KeyMap {
        &self.map
    }

    /// 换一份键位表；模式栈保持不变，前缀等待态结束。
    pub fn set_map(&mut self, map: KeyMap) {
        self.map = map;
        self.waiting_prefix = false;
    }

    /// 模式栈。
    pub fn stack(&self) -> &ModeStack {
        &self.stack
    }

    /// 可变模式栈，用于进入/退出锁定与浮层。
    pub fn stack_mut(&mut self) -> &mut ModeStack {
        &mut self.stack
    }

    /// 是否正在等待前缀后的第二个键。
    pub fn waiting_prefix(&self) -> bool {
        self.waiting_prefix
    }

    /// popup 使用终端模式，取消前缀等待以及先前的调整或锁定模式。
    pub fn reset_for_popup(&mut self) {
        self.waiting_prefix = false;
        if self.stack.top() != Mode::Overlay {
            self.stack = ModeStack::new();
        }
    }

    /// 派发导航按键，`available` 表示预览目标允许在活动 endpoint 执行动作。
    pub fn navigate(&self, key: KeyEvent, available: bool) -> NavigateKey {
        if key.code == KeyCode::Esc || self.map.is_prefix(key) {
            return NavigateKey::Cancel;
        }
        for (action, forward) in [
            (Action::PreviousWorkspace, false),
            (Action::NextWorkspace, true),
        ] {
            if self.map.matches_navigate(action, key) {
                return NavigateKey::Preview { forward };
            }
        }
        let combo = Combo::from_key(key.code, key.modifiers);
        if combo.code == KeyCode::Enter && combo.mods.is_empty() {
            return NavigateKey::Confirm;
        }
        let ctrl_bracket = key.code == KeyCode::Char('[') && key.modifiers == KeyModifiers::CONTROL;
        if !available {
            return if ctrl_bracket {
                NavigateKey::Cancel
            } else {
                NavigateKey::Unavailable
            };
        }
        if combo.mods.is_empty() {
            let binding = match combo.code {
                KeyCode::Char(digit @ '1'..='9') => {
                    Some(Action::SwitchWorkspace(usize::from(digit as u8 - b'0')))
                }
                KeyCode::Tab => Some(Action::CyclePaneNext),
                KeyCode::BackTab => Some(Action::CyclePanePrevious),
                KeyCode::Left => return NavigateKey::FocusPane(Action::FocusPaneLeft),
                KeyCode::Right => return NavigateKey::FocusPane(Action::FocusPaneRight),
                _ => None,
            };
            if let Some(action) = binding {
                return NavigateKey::Binding(Routed::Action(action));
            }
        }
        let directions = [
            Action::FocusPaneLeft,
            Action::FocusPaneDown,
            Action::FocusPaneUp,
            Action::FocusPaneRight,
        ];
        if let Some(action) = directions
            .into_iter()
            .find(|action| self.map.matches_navigate(*action, key))
        {
            return NavigateKey::FocusPane(action);
        }

        let trigger = Trigger::Prefix(combo);
        let binding = self
            .map
            .action_matching(trigger, |action| !action.is_indexed() && !directions.contains(&action))
            .map(Routed::Action)
            .or_else(|| self.map.command_index(trigger).map(Routed::Command))
            .or_else(|| {
                self.map.action_matching(trigger, Action::is_indexed).map(Routed::Action)
            });
        match binding {
            Some(binding) => NavigateKey::Binding(binding),
            None if ctrl_bracket => NavigateKey::Cancel,
            None => NavigateKey::Ignored,
        }
    }

    /// 路由一个按键。
    ///
    /// 前缀等待态下：Esc 取消、再按前缀键把前缀键交回终端编码、已绑定的键触发
    /// 动作、其余键不作动作也不下传。调整模式下：退出键弹栈、方向键映射到
    /// resize 动作、其余键不下传。
    pub fn press(&mut self, key: KeyEvent) -> Routed {
        match self.stack.top() {
            Mode::Overlay => Routed::Ignored,
            // copy mode 的按键由 `input::copy_mode` 先行分派，走到这里说明
            // 调用方没有先问 copy 路由；按键不触发动作也不下传。
            Mode::Copy => Routed::Ignored,
            Mode::Locked => {
                self.waiting_prefix = false;
                Routed::Key(key)
            }
            Mode::Resize => {
                if key.code == KeyCode::Esc
                    || key.code == KeyCode::Enter
                    || self.map.matches_action(Action::EnterResizeMode, key)
                {
                    self.stack.pop();
                    return Routed::Ignored;
                }
                let action = match key.code {
                    KeyCode::Char('h') | KeyCode::Left => Some(Action::ResizePaneLeft),
                    KeyCode::Char('j') | KeyCode::Down => Some(Action::ResizePaneDown),
                    KeyCode::Char('k') | KeyCode::Up => Some(Action::ResizePaneUp),
                    KeyCode::Char('l') | KeyCode::Right => Some(Action::ResizePaneRight),
                    _ => None,
                };
                match action {
                    Some(action) => Routed::Action(action),
                    None => Routed::Ignored,
                }
            }
            // 导航模式通过 `Router::navigate` 分派按键。
            Mode::Navigate => Routed::Ignored,
            Mode::Normal => {
                if self.waiting_prefix {
                    self.waiting_prefix = false;
                    if key.code == KeyCode::Esc {
                        return Routed::Ignored;
                    }
                    if self.map.is_prefix(key) {
                        return Routed::Key(key);
                    }
                    let combo = Combo::from_key(key.code, key.modifiers);
                    return match self.map.action(Trigger::Prefix(combo)) {
                        Some(action) => Routed::Action(action),
                        None => match self.map.command_index(Trigger::Prefix(combo)) {
                            Some(index) => Routed::Command(index),
                            None => Routed::Ignored,
                        },
                    };
                }
                if self.map.is_prefix(key) {
                    self.waiting_prefix = true;
                    return Routed::Ignored;
                }
                let combo = Combo::from_key(key.code, key.modifiers);
                match self.map.action(Trigger::Direct(combo)) {
                    Some(action) => Routed::Action(action),
                    None => match self.map.command_index(Trigger::Direct(combo)) {
                        Some(index) => Routed::Command(index),
                        None => Routed::Key(key),
                    },
                }
            }
        }
    }
}
