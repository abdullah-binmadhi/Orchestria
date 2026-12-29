use crossterm::event::KeyCode;

#[derive(Debug, Clone, Default)]
pub struct CommandBarState {
    pub is_open: bool,
    pub input: String,
    pub cursor_pos: usize,
}

impl CommandBarState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(&mut self) {
        self.is_open = true;
        self.input.clear();
        self.cursor_pos = 0;
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.input.clear();
        self.cursor_pos = 0;
    }

    fn char_to_byte_idx(&self, char_idx: usize) -> usize {
        self.input
            .char_indices()
            .nth(char_idx)
            .map(|(b, _)| b)
            .unwrap_or(self.input.len())
    }

    pub fn handle_key(&mut self, code: KeyCode) -> Option<String> {
        let char_len = self.input.chars().count();
        self.cursor_pos = self.cursor_pos.min(char_len);
        match code {
            KeyCode::Esc => {
                self.close();
                None
            }
            KeyCode::Enter => {
                let cmd = self.input.trim().to_string();
                self.close();
                if cmd.is_empty() {
                    None
                } else {
                    Some(cmd)
                }
            }
            KeyCode::Char(c) => {
                let byte_idx = self.char_to_byte_idx(self.cursor_pos);
                self.input.insert(byte_idx, c);
                self.cursor_pos += 1;
                None
            }
            KeyCode::Backspace => {
                if self.cursor_pos > 0 {
                    self.cursor_pos -= 1;
                    let byte_idx = self.char_to_byte_idx(self.cursor_pos);
                    self.input.remove(byte_idx);
                }
                None
            }
            KeyCode::Left => {
                if self.cursor_pos > 0 {
                    self.cursor_pos -= 1;
                }
                None
            }
            KeyCode::Right => {
                if self.cursor_pos < char_len {
                    self.cursor_pos += 1;
                }
                None
            }
            _ => None,
        }
    }
}
