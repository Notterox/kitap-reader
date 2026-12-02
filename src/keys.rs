//! Zathura / vim style key handling: counts (`5j`), multi-key sequences (`gg`, `ma`, `'a`).

/// Caret movements in visual (keyboard selection) mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretMove {
    Left,
    Right,
    Up,
    Down,
    WordFwd,
    WordBack,
    LineStart,
    LineEnd,
    ParaFwd,
    ParaBack,
    /// Jump to the other end of the selection (vim `o`).
    Swap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ScrollDown,
    ScrollUp,
    ScrollLeft,
    ScrollRight,
    HalfPageDown,
    HalfPageUp,
    PageDown,
    PageUp,
    /// `gg`, or `[count]gg` / `[count]G` = go to page (PDF) / percent (text).
    Top,
    Bottom,
    Goto(usize),
    NextChapter,
    PrevChapter,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    FitWidth,
    FitPage,
    TogglePage,
    /// Pages / continuous scroll.
    ToggleLayout,
    /// Two pages side by side.
    ToggleTwoPages,
    /// Copy the selection (vim yank).
    Yank,
    /// Start keyboard selection (`v`); `true` = whole paragraph / line (`V`).
    Visual(bool),
    Caret(CaretMove),
    ToggleContents,
    SearchForward,
    SearchBackward,
    SearchNext,
    SearchPrev,
    CommandLine,
    Open,
    Library,
    Settings,
    Help,
    Fullscreen,
    ToggleStatusbar,
    SetMark(char),
    JumpMark(char),
    JumpBack,
    Reload,
    Quit,
    Escape,
    Activate,
    Remove,
}

#[derive(Default)]
pub struct KeyState {
    count: Option<usize>,
    pending: Option<char>,
    /// Visual mode: motion keys move the selection caret instead of scrolling.
    pub visual: bool,
}

impl KeyState {
    pub fn reset(&mut self) {
        self.count = None;
        self.pending = None;
    }

    /// Pending keys as shown in the status bar (e.g. "12g").
    pub fn pending_display(&self) -> String {
        let mut s = self.count.map(|c| c.to_string()).unwrap_or_default();
        if let Some(p) = self.pending {
            s.push(p);
        }
        s
    }

    /// Feeds a typed character. Returns the action and its repeat count.
    pub fn feed_char(&mut self, c: char) -> Option<(Action, usize)> {
        if let Some(p) = self.pending.take() {
            let count = self.count.take();
            let n = count.unwrap_or(1);
            return match (p, c) {
                ('g', 'g') => Some((count.map(Action::Goto).unwrap_or(Action::Top), 1)),
                ('m', c) if c.is_ascii_alphabetic() => Some((Action::SetMark(c), 1)),
                ('\'', '\'') | ('`', '`') => Some((Action::JumpBack, 1)),
                ('\'' | '`', c) if c.is_ascii_alphabetic() => Some((Action::JumpMark(c), 1)),
                (']', ']') => Some((Action::NextChapter, n)),
                ('[', '[') => Some((Action::PrevChapter, n)),
                _ => None,
            };
        }
        if c.is_ascii_digit() && (c != '0' || self.count.is_some()) {
            let d = c.to_digit(10).unwrap() as usize;
            self.count = Some(self.count.unwrap_or(0).saturating_mul(10).saturating_add(d).min(1_000_000));
            return None;
        }
        if self.visual {
            let caret = match c {
                'h' => Some(CaretMove::Left),
                'l' => Some(CaretMove::Right),
                'j' => Some(CaretMove::Down),
                'k' => Some(CaretMove::Up),
                'w' | 'e' | 'W' | 'E' => Some(CaretMove::WordFwd),
                'b' | 'B' => Some(CaretMove::WordBack),
                '0' | '^' => Some(CaretMove::LineStart),
                '$' => Some(CaretMove::LineEnd),
                '}' => Some(CaretMove::ParaFwd),
                '{' => Some(CaretMove::ParaBack),
                'o' | 'O' => Some(CaretMove::Swap),
                _ => None,
            };
            if let Some(m) = caret {
                let n = self.count.take().unwrap_or(1);
                return Some((Action::Caret(m), n));
            }
            if matches!(c, 'v' | 'V') {
                self.count = None;
                return Some((Action::Escape, 1));
            }
        }
        let count = self.count.take();
        let n = count.unwrap_or(1);
        let action = match c {
            'v' => Action::Visual(false),
            'V' => Action::Visual(true),
            'j' => Action::ScrollDown,
            'k' => Action::ScrollUp,
            'h' => Action::ScrollLeft,
            'l' => Action::ScrollRight,
            'J' => Action::PageDown,
            'K' => Action::PageUp,
            'G' => return Some((count.map(Action::Goto).unwrap_or(Action::Bottom), 1)),
            '+' | '=' => Action::ZoomIn,
            '-' => Action::ZoomOut,
            'a' => Action::FitPage,
            's' => Action::FitWidth,
            '/' => Action::SearchForward,
            '?' => Action::SearchBackward,
            'n' => Action::SearchNext,
            'N' => Action::SearchPrev,
            ':' => Action::CommandLine,
            'o' | 'O' => Action::Open,
            'b' => Action::Library,
            'q' => Action::Quit,
            'R' => Action::Reload,
            'x' => Action::Remove,
            'p' => Action::ToggleLayout,
            'd' => Action::ToggleTwoPages,
            'y' => Action::Yank,
            'g' | 'm' | '\'' | '`' | '[' | ']' => {
                self.count = count;
                self.pending = Some(c);
                return None;
            }
            _ => return None,
        };
        Some((action, n))
    }

    /// Feeds a non-text key (arrows, Ctrl+letter, function keys ...).
    pub fn feed_key(&mut self, key: egui::Key, m: egui::Modifiers) -> Option<(Action, usize)> {
        use egui::Key;
        let ctrl = m.ctrl || m.command;
        let action = if ctrl {
            match key {
                Key::F => Action::PageDown,
                Key::B => Action::PageUp,
                Key::D => Action::HalfPageDown,
                Key::U => Action::HalfPageUp,
                Key::R => Action::TogglePage,
                Key::O => Action::Open,
                Key::N => Action::ToggleStatusbar,
                Key::Q | Key::W => Action::Quit,
                Key::Comma => Action::Settings,
                Key::L => Action::Library,
                Key::Plus | Key::Equals => Action::ZoomIn,
                Key::Minus => Action::ZoomOut,
                Key::Num0 => Action::ZoomReset,
                Key::Home => Action::Top,
                Key::End => Action::Bottom,
                _ => return None,
            }
        } else if self.visual && matches!(key, Key::ArrowDown | Key::ArrowUp | Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End) {
            Action::Caret(match key {
                Key::ArrowDown => CaretMove::Down,
                Key::ArrowUp => CaretMove::Up,
                Key::ArrowLeft => CaretMove::Left,
                Key::ArrowRight => CaretMove::Right,
                Key::Home => CaretMove::LineStart,
                _ => CaretMove::LineEnd,
            })
        } else {
            match key {
                Key::ArrowDown => Action::ScrollDown,
                Key::ArrowUp => Action::ScrollUp,
                Key::ArrowLeft => Action::ScrollLeft,
                Key::ArrowRight => Action::ScrollRight,
                Key::PageDown => Action::PageDown,
                Key::PageUp => Action::PageUp,
                Key::Space if m.shift => Action::PageUp,
                Key::Space => Action::PageDown,
                Key::Home => Action::Top,
                Key::End => Action::Bottom,
                Key::Tab => Action::ToggleContents,
                Key::Escape => Action::Escape,
                Key::Enter => Action::Activate,
                Key::F1 => Action::Help,
                Key::F5 => Action::Reload,
                Key::F11 => Action::Fullscreen,
                Key::Delete => Action::Remove,
                _ => return None,
            }
        };
        let n = self.count.take().unwrap_or(1);
        self.pending = None;
        Some((action, n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(s: &str) -> Vec<(Action, usize)> {
        let mut k = KeyState::default();
        s.chars().filter_map(|c| k.feed_char(c)).collect()
    }

    #[test]
    fn counts_and_sequences() {
        assert_eq!(feed("5j"), vec![(Action::ScrollDown, 5)]);
        assert_eq!(feed("gg"), vec![(Action::Top, 1)]);
        assert_eq!(feed("42G"), vec![(Action::Goto(42), 1)]);
        assert_eq!(feed("12gg"), vec![(Action::Goto(12), 1)]);
        assert_eq!(feed("G"), vec![(Action::Bottom, 1)]);
        assert_eq!(feed("ma'a''"), vec![(Action::SetMark('a'), 1), (Action::JumpMark('a'), 1), (Action::JumpBack, 1)]);
        assert_eq!(feed("10"), vec![]);
        assert_eq!(feed("0j"), vec![(Action::ScrollDown, 1)]);
    }

    #[test]
    fn visual_mode_keys() {
        let mut k = KeyState { visual: true, ..Default::default() };
        let got: Vec<_> = "3wj0$oyv".chars().filter_map(|c| k.feed_char(c)).collect();
        assert_eq!(
            got,
            vec![
                (Action::Caret(CaretMove::WordFwd), 3),
                (Action::Caret(CaretMove::Down), 1),
                (Action::Caret(CaretMove::LineStart), 1),
                (Action::Caret(CaretMove::LineEnd), 1),
                (Action::Caret(CaretMove::Swap), 1),
                (Action::Yank, 1),
                (Action::Escape, 1),
            ]
        );
    }
}
