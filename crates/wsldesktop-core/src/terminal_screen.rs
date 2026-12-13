use std::collections::VecDeque;

const MAX_SCROLLBACK: usize = 2000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerminalColor {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalStyle {
    pub fg: TerminalColor,
    pub bg: TerminalColor,
    pub bold: bool,
    pub inverse: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalCell {
    pub ch: char,
    pub style: TerminalStyle,
}

impl Default for TerminalCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            style: TerminalStyle::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyledSpan {
    pub text: String,
    pub style: TerminalStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParserState {
    Ground,
    Escape,
    Csi,
    Osc,
    OscEscape,
}

#[derive(Clone, Debug)]
pub struct TerminalScreen {
    cols: usize,
    rows: usize,
    grid: VecDeque<Vec<TerminalCell>>,
    scrollback: VecDeque<Vec<TerminalCell>>,
    alt_grid: Option<VecDeque<Vec<TerminalCell>>>,
    alt_cursor: Option<(usize, usize)>,
    cursor_row: usize,
    cursor_col: usize,
    saved_cursor: (usize, usize),
    scroll_top: usize,
    scroll_bottom: usize,
    style: TerminalStyle,
    cursor_visible: bool,
    wrap_next: bool,
    state: ParserState,
    csi_params: String,
    osc_buffer: String,
    utf8_pending: Vec<u8>,
    title: Option<String>,
}

impl TerminalScreen {
    pub fn new(cols: u16, rows: u16) -> Self {
        let cols = usize::from(cols.max(20));
        let rows = usize::from(rows.max(5));
        let mut grid = VecDeque::with_capacity(rows);
        for _ in 0..rows {
            grid.push_back(vec![TerminalCell::default(); cols]);
        }
        Self {
            cols,
            rows,
            grid,
            scrollback: VecDeque::new(),
            alt_grid: None,
            alt_cursor: None,
            cursor_row: 0,
            cursor_col: 0,
            saved_cursor: (0, 0),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            style: TerminalStyle::default(),
            cursor_visible: true,
            wrap_next: false,
            state: ParserState::Ground,
            csi_params: String::with_capacity(32),
            osc_buffer: String::new(),
            utf8_pending: Vec::new(),
            title: None,
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.cursor_row, self.cursor_col)
    }

    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    pub fn total_lines(&self) -> usize {
        if self.alt_grid.is_some() {
            self.rows
        } else {
            self.scrollback.len() + self.rows
        }
    }

    pub fn line_cells(&self, line_index: usize) -> Option<&[TerminalCell]> {
        if self.alt_grid.is_some() {
            return self.grid.get(line_index).map(Vec::as_slice);
        }
        if line_index < self.scrollback.len() {
            self.scrollback.get(line_index).map(Vec::as_slice)
        } else {
            self.grid
                .get(line_index - self.scrollback.len())
                .map(Vec::as_slice)
        }
    }

    pub fn line_spans(&self, line_index: usize) -> Vec<StyledSpan> {
        let Some(cells) = self.line_cells(line_index) else {
            return Vec::new();
        };
        let mut end = cells.len();
        while end > 0
            && cells[end - 1].ch == ' '
            && cells[end - 1].style.bg == TerminalColor::Default
            && !cells[end - 1].style.inverse
        {
            end -= 1;
        }
        let mut spans: Vec<StyledSpan> = Vec::new();
        let mut ix = 0;
        while ix < end {
            let style = cells[ix].style;
            let start = ix;
            let mut byte_len = cells[ix].ch.len_utf8();
            ix += 1;
            while ix < end && cells[ix].style == style {
                byte_len += cells[ix].ch.len_utf8();
                ix += 1;
            }
            let mut text = String::with_capacity(byte_len);
            for cell in &cells[start..ix] {
                text.push(cell.ch);
            }
            spans.push(StyledSpan { text, style });
        }
        spans
    }

    pub fn plain_text(&self) -> String {
        let total = self.total_lines();
        let mut lines: Vec<String> = (0..total)
            .filter_map(|ix| self.line_cells(ix))
            .map(|cells| {
                let s: String = cells.iter().map(|c| c.ch).collect();
                s.trim_end().to_owned()
            })
            .collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines.join("\n")
    }

    pub fn clear(&mut self) {
        self.scrollback.clear();
        for row in &mut self.grid {
            row.fill(TerminalCell::default());
        }
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.wrap_next = false;
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let new_cols = usize::from(cols.max(20));
        let new_rows = usize::from(rows.max(5));
        if new_cols == self.cols && new_rows == self.rows {
            return;
        }
        for row in &mut self.grid {
            row.resize(new_cols, TerminalCell::default());
        }
        if new_rows > self.rows {
            self.grid
                .resize(new_rows, vec![TerminalCell::default(); new_cols]);
        } else if new_rows < self.rows {
            let overflow = self.rows - new_rows;
            if self.alt_grid.is_none() {
                for _ in 0..overflow {
                    if self.cursor_row >= new_rows {
                        if let Some(top) = self.grid.pop_front() {
                            self.push_scrollback(top);
                        }
                        self.cursor_row = self.cursor_row.saturating_sub(1);
                    } else {
                        self.grid.pop_back();
                    }
                }
            } else {
                self.grid.truncate(new_rows);
            }
        }
        self.cols = new_cols;
        self.rows = new_rows;
        self.scroll_top = 0;
        self.scroll_bottom = new_rows - 1;
        self.cursor_row = self.cursor_row.min(new_rows - 1);
        self.cursor_col = self.cursor_col.min(new_cols - 1);
        self.wrap_next = false;
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() && self.utf8_pending.is_empty() {
            return;
        }
        let owned;
        let buf: &[u8] = if self.utf8_pending.is_empty() {
            bytes
        } else {
            let mut combined = std::mem::take(&mut self.utf8_pending);
            combined.extend_from_slice(bytes);
            owned = combined;
            &owned
        };
        let mut index = 0;
        while index < buf.len() {
            let slice = &buf[index..];
            match std::str::from_utf8(slice) {
                Ok(text) => {
                    self.process_text(text);
                    index = buf.len();
                }
                Err(error) => {
                    let valid_up_to = error.valid_up_to();
                    if valid_up_to > 0 {
                        let valid = std::str::from_utf8(&slice[..valid_up_to]).unwrap_or_default();
                        self.process_text(valid);
                        index += valid_up_to;
                    }
                    match error.error_len() {
                        Some(invalid_len) => {
                            self.process_char('\u{FFFD}');
                            index += invalid_len;
                        }
                        None => break,
                    }
                }
            }
        }
        if index < buf.len() {
            self.utf8_pending.extend_from_slice(&buf[index..]);
        }
    }

    fn process_text(&mut self, text: &str) {
        let bytes = text.as_bytes();
        let mut ix = 0;
        while ix < bytes.len() {
            if self.state == ParserState::Ground {
                let b = bytes[ix];
                if (0x20..=0x7E).contains(&b) {
                    let start = ix;
                    ix += 1;
                    while ix < bytes.len() && (0x20..=0x7E).contains(&bytes[ix]) {
                        ix += 1;
                    }
                    self.put_ascii_run(&bytes[start..ix]);
                    continue;
                }
                if b == 0x1b
                    && ix + 1 < bytes.len()
                    && bytes[ix + 1] == b'['
                    && let Some(consumed) = self.try_fast_csi(&bytes[ix + 2..])
                {
                    ix += 2 + consumed;
                    continue;
                }
                if b == b'\r' {
                    self.cursor_col = 0;
                    self.wrap_next = false;
                    ix += 1;
                    continue;
                }
                if b == b'\n' {
                    self.line_feed();
                    self.wrap_next = false;
                    ix += 1;
                    continue;
                }
                if b < 0x80 {
                    ix += 1;
                    self.process_char(char::from(b));
                    continue;
                }
            } else if bytes[ix] < 0x80 {
                let b = bytes[ix];
                ix += 1;
                self.process_char(char::from(b));
                continue;
            }
            let ch = text[ix..].chars().next().expect("non-empty UTF-8 slice");
            ix += ch.len_utf8();
            self.process_char(ch);
        }
    }

    fn try_fast_csi(&mut self, rest: &[u8]) -> Option<usize> {
        let mut ix = 0;
        let private = rest.first() == Some(&b'?');
        while ix < rest.len() && matches!(rest[ix], b'?' | b'>' | b'!' | b' ') {
            ix += 1;
        }
        let mut nums = [0usize; 16];
        let mut num_len = 0usize;
        let mut has_digits = false;
        let mut current = 0usize;
        let mut any_param_byte = false;
        while ix < rest.len() {
            let b = rest[ix];
            if (b'@'..=b'~').contains(&b) {
                if any_param_byte || has_digits {
                    if num_len >= nums.len() {
                        return None;
                    }
                    nums[num_len] = current;
                    num_len += 1;
                }
                self.dispatch_csi(private, &nums[..num_len], char::from(b));
                return Some(ix + 1);
            }
            if ix >= 128 {
                return None;
            }
            if b.is_ascii_digit() {
                current = current
                    .checked_mul(10)
                    .and_then(|v| v.checked_add(usize::from(b - b'0')))
                    .unwrap_or(0);
                has_digits = true;
                any_param_byte = true;
            } else if b == b';' {
                if num_len >= nums.len() {
                    return None;
                }
                nums[num_len] = current;
                num_len += 1;
                current = 0;
                has_digits = false;
                any_param_byte = true;
            } else {
                return None;
            }
            ix += 1;
        }
        None
    }

    fn put_ascii_run(&mut self, mut run: &[u8]) {
        let style = self.style;
        let cols = self.cols;
        while !run.is_empty() {
            if self.wrap_next {
                self.cursor_col = 0;
                self.line_feed();
                self.wrap_next = false;
            }
            let avail = cols - self.cursor_col;
            let count = run.len().min(avail);
            if let Some(row) = self.grid.get_mut(self.cursor_row) {
                let start = self.cursor_col;
                for (offset, &byte) in run[..count].iter().enumerate() {
                    row[start + offset] = TerminalCell {
                        ch: char::from(byte),
                        style,
                    };
                }
            }
            if count == avail {
                self.cursor_col = cols - 1;
                self.wrap_next = true;
            } else {
                self.cursor_col += count;
            }
            run = &run[count..];
        }
    }

    fn process_char(&mut self, ch: char) {
        match self.state {
            ParserState::Ground => match ch {
                '\x1b' => self.state = ParserState::Escape,
                '\r' => {
                    self.cursor_col = 0;
                    self.wrap_next = false;
                }
                '\n' | '\x0b' | '\x0c' => {
                    self.line_feed();
                    self.wrap_next = false;
                }
                '\x08' => {
                    self.wrap_next = false;
                    self.cursor_col = self.cursor_col.saturating_sub(1);
                }
                '\t' => {
                    self.wrap_next = false;
                    let next = ((self.cursor_col / 8) + 1) * 8;
                    self.cursor_col = next.min(self.cols - 1);
                }
                '\x07' | '\0' => {}
                c if c.is_control() => {}
                c => self.put_char(c),
            },
            ParserState::Escape => match ch {
                '[' => {
                    self.csi_params.clear();
                    self.state = ParserState::Csi;
                }
                ']' => {
                    self.osc_buffer.clear();
                    self.state = ParserState::Osc;
                }
                '7' => {
                    self.saved_cursor = (self.cursor_row, self.cursor_col);
                    self.state = ParserState::Ground;
                }
                '8' => {
                    self.cursor_row = self.saved_cursor.0.min(self.rows - 1);
                    self.cursor_col = self.saved_cursor.1.min(self.cols - 1);
                    self.wrap_next = false;
                    self.state = ParserState::Ground;
                }
                'D' => {
                    self.line_feed();
                    self.state = ParserState::Ground;
                }
                'M' => {
                    self.reverse_index();
                    self.state = ParserState::Ground;
                }
                'c' => {
                    self.clear();
                    self.style = TerminalStyle::default();
                    self.state = ParserState::Ground;
                }
                '(' | ')' | '*' | '+' => {
                    self.state = ParserState::Ground;
                }
                _ => self.state = ParserState::Ground,
            },
            ParserState::Csi => {
                if ('@'..='~').contains(&ch) {
                    let mut stack = [0u8; 132];
                    let len = self.csi_params.len().min(stack.len());
                    stack[..len].copy_from_slice(&self.csi_params.as_bytes()[..len]);
                    self.csi_params.clear();
                    self.state = ParserState::Ground;
                    let params = std::str::from_utf8(&stack[..len]).unwrap_or_default();
                    self.handle_csi(params, ch);
                } else if self.csi_params.len() < 128 {
                    self.csi_params.push(ch);
                }
            }
            ParserState::Osc => match ch {
                '\x07' => {
                    self.finish_osc();
                    self.state = ParserState::Ground;
                }
                '\x1b' => self.state = ParserState::OscEscape,
                c => {
                    if self.osc_buffer.len() < 512 {
                        self.osc_buffer.push(c);
                    }
                }
            },
            ParserState::OscEscape => {
                if ch == '\\' {
                    self.finish_osc();
                }
                self.state = ParserState::Ground;
            }
        }
    }

    fn finish_osc(&mut self) {
        if let Some((code, rest)) = self.osc_buffer.split_once(';')
            && matches!(code, "0" | "2")
        {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                self.title = Some(trimmed.to_owned());
            }
        }
        self.osc_buffer.clear();
    }

    fn put_char(&mut self, ch: char) {
        if self.wrap_next {
            self.cursor_col = 0;
            self.line_feed();
            self.wrap_next = false;
        }
        if let Some(cell) = self
            .grid
            .get_mut(self.cursor_row)
            .and_then(|row| row.get_mut(self.cursor_col))
        {
            cell.ch = ch;
            cell.style = self.style;
        }
        if self.cursor_col + 1 >= self.cols {
            self.wrap_next = true;
        } else {
            self.cursor_col += 1;
        }
    }

    fn line_feed(&mut self) {
        if self.cursor_row == self.scroll_bottom {
            self.scroll_up(1);
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        if self.cursor_row == self.scroll_top {
            self.scroll_down(1);
        } else {
            self.cursor_row = self.cursor_row.saturating_sub(1);
        }
    }

    fn scroll_up(&mut self, count: usize) {
        let full_region = self.scroll_top == 0 && self.scroll_bottom + 1 == self.grid.len();
        for _ in 0..count {
            if self.scroll_top < self.grid.len() && self.scroll_bottom < self.grid.len() {
                let removed = if full_region {
                    self.grid.pop_front().expect("non-empty grid")
                } else {
                    self.grid.remove(self.scroll_top).expect("valid scroll_top")
                };
                let mut blank = if self.alt_grid.is_none() && self.scroll_top == 0 {
                    if let Some(mut recycled) = self.push_scrollback(removed) {
                        recycled.resize(self.cols, TerminalCell::default());
                        recycled.fill(TerminalCell::default());
                        recycled
                    } else {
                        vec![TerminalCell::default(); self.cols]
                    }
                } else {
                    let mut recycled = removed;
                    recycled.resize(self.cols, TerminalCell::default());
                    recycled.fill(TerminalCell::default());
                    recycled
                };
                if blank.len() != self.cols {
                    blank.resize(self.cols, TerminalCell::default());
                }
                if full_region {
                    self.grid.push_back(blank);
                } else {
                    self.grid.insert(self.scroll_bottom, blank);
                }
            }
        }
    }

    fn scroll_down(&mut self, count: usize) {
        let full_region = self.scroll_top == 0 && self.scroll_bottom + 1 == self.grid.len();
        for _ in 0..count {
            if self.scroll_top < self.grid.len() && self.scroll_bottom < self.grid.len() {
                let mut recycled = if full_region {
                    self.grid.pop_back().expect("non-empty grid")
                } else {
                    self.grid
                        .remove(self.scroll_bottom)
                        .expect("valid scroll_bottom")
                };
                recycled.resize(self.cols, TerminalCell::default());
                recycled.fill(TerminalCell::default());
                if full_region {
                    self.grid.push_front(recycled);
                } else {
                    self.grid.insert(self.scroll_top, recycled);
                }
            }
        }
    }

    fn push_scrollback(&mut self, line: Vec<TerminalCell>) -> Option<Vec<TerminalCell>> {
        let evicted = if self.scrollback.len() >= MAX_SCROLLBACK {
            self.scrollback.pop_front()
        } else {
            None
        };
        self.scrollback.push_back(line);
        evicted
    }

    fn handle_csi(&mut self, raw: &str, final_char: char) {
        let private = raw.starts_with('?');
        let cleaned = raw.trim_start_matches(['?', '>', '!', ' ']);
        let mut stack_nums = [0usize; 16];
        let mut stack_len = 0usize;
        let mut overflow_nums: Option<Vec<usize>> = None;
        if !cleaned.is_empty() {
            for part in cleaned.split(';') {
                let value = part.parse::<usize>().unwrap_or(0);
                if let Some(vec) = &mut overflow_nums {
                    vec.push(value);
                } else if stack_len < stack_nums.len() {
                    stack_nums[stack_len] = value;
                    stack_len += 1;
                } else {
                    let mut vec = Vec::with_capacity(32);
                    vec.extend_from_slice(&stack_nums);
                    vec.push(value);
                    overflow_nums = Some(vec);
                }
            }
        }
        let nums: &[usize] = overflow_nums.as_deref().unwrap_or(&stack_nums[..stack_len]);
        self.dispatch_csi(private, nums, final_char);
    }

    fn dispatch_csi(&mut self, private: bool, nums: &[usize], final_char: char) {
        let p = |ix: usize, default: usize| -> usize {
            nums.get(ix)
                .copied()
                .filter(|value| *value > 0)
                .unwrap_or(default)
        };

        if private {
            match final_char {
                'h' => {
                    for &mode in nums {
                        match mode {
                            25 => self.cursor_visible = true,
                            1049 | 1047 | 47 => self.enter_alt_screen(),
                            _ => {}
                        }
                    }
                }
                'l' => {
                    for &mode in nums {
                        match mode {
                            25 => self.cursor_visible = false,
                            1049 | 1047 | 47 => self.leave_alt_screen(),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            return;
        }

        match final_char {
            'A' => {
                self.wrap_next = false;
                self.cursor_row = self.cursor_row.saturating_sub(p(0, 1));
            }
            'B' => {
                self.wrap_next = false;
                self.cursor_row = (self.cursor_row + p(0, 1)).min(self.rows - 1);
            }
            'C' => {
                self.wrap_next = false;
                self.cursor_col = (self.cursor_col + p(0, 1)).min(self.cols - 1);
            }
            'D' => {
                self.wrap_next = false;
                self.cursor_col = self.cursor_col.saturating_sub(p(0, 1));
            }
            'E' => {
                self.wrap_next = false;
                self.cursor_row = (self.cursor_row + p(0, 1)).min(self.rows - 1);
                self.cursor_col = 0;
            }
            'F' => {
                self.wrap_next = false;
                self.cursor_row = self.cursor_row.saturating_sub(p(0, 1));
                self.cursor_col = 0;
            }
            'G' => {
                self.wrap_next = false;
                self.cursor_col = p(0, 1).saturating_sub(1).min(self.cols - 1);
            }
            'H' | 'f' => {
                self.wrap_next = false;
                self.cursor_row = p(0, 1).saturating_sub(1).min(self.rows - 1);
                self.cursor_col = p(1, 1).saturating_sub(1).min(self.cols - 1);
            }
            'J' => {
                let mode = nums.first().copied().unwrap_or(0);
                let blank = TerminalCell {
                    ch: ' ',
                    style: self.style,
                };
                match mode {
                    0 => {
                        for col in self.cursor_col..self.cols {
                            self.grid[self.cursor_row][col] = blank;
                        }
                        for row in (self.cursor_row + 1)..self.rows {
                            self.grid[row].fill(blank);
                        }
                    }
                    1 => {
                        for row in 0..self.cursor_row {
                            self.grid[row].fill(blank);
                        }
                        for col in 0..=self.cursor_col.min(self.cols - 1) {
                            self.grid[self.cursor_row][col] = blank;
                        }
                    }
                    2 | 3 => {
                        for row in &mut self.grid {
                            row.fill(blank);
                        }
                        if mode == 3 {
                            self.scrollback.clear();
                        }
                    }
                    _ => {}
                }
            }
            'K' => {
                let mode = nums.first().copied().unwrap_or(0);
                let blank = TerminalCell {
                    ch: ' ',
                    style: self.style,
                };
                let row = &mut self.grid[self.cursor_row];
                match mode {
                    0 => {
                        for cell in &mut row[self.cursor_col..] {
                            *cell = blank;
                        }
                    }
                    1 => {
                        let end = (self.cursor_col + 1).min(self.cols);
                        for cell in &mut row[..end] {
                            *cell = blank;
                        }
                    }
                    2 => row.fill(blank),
                    _ => {}
                }
            }
            'L' => {
                let count = p(0, 1).min(self.rows - self.cursor_row);
                for _ in 0..count {
                    if self.cursor_row <= self.scroll_bottom
                        && let Some(mut recycled) = self.grid.remove(self.scroll_bottom)
                    {
                        recycled.resize(self.cols, TerminalCell::default());
                        recycled.fill(TerminalCell::default());
                        self.grid.insert(self.cursor_row, recycled);
                    }
                }
            }
            'M' => {
                let count = p(0, 1).min(self.rows - self.cursor_row);
                for _ in 0..count {
                    if self.cursor_row <= self.scroll_bottom
                        && let Some(mut recycled) = self.grid.remove(self.cursor_row)
                    {
                        recycled.resize(self.cols, TerminalCell::default());
                        recycled.fill(TerminalCell::default());
                        self.grid.insert(self.scroll_bottom, recycled);
                    }
                }
            }
            'P' => {
                let count = p(0, 1).min(self.cols - self.cursor_col);
                let row = &mut self.grid[self.cursor_row];
                row.drain(self.cursor_col..self.cursor_col + count);
                row.resize(self.cols, TerminalCell::default());
            }
            '@' => {
                let count = p(0, 1).min(self.cols - self.cursor_col);
                let row = &mut self.grid[self.cursor_row];
                for _ in 0..count {
                    row.insert(self.cursor_col, TerminalCell::default());
                    row.pop();
                }
            }
            'X' => {
                let count = p(0, 1).min(self.cols - self.cursor_col);
                let blank = TerminalCell {
                    ch: ' ',
                    style: self.style,
                };
                for cell in
                    &mut self.grid[self.cursor_row][self.cursor_col..self.cursor_col + count]
                {
                    *cell = blank;
                }
            }
            'S' => self.scroll_up(p(0, 1)),
            'T' => self.scroll_down(p(0, 1)),
            'r' => {
                let top = p(0, 1).saturating_sub(1).min(self.rows - 1);
                let bottom = p(1, self.rows).saturating_sub(1).min(self.rows - 1);
                if top < bottom {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                } else {
                    self.scroll_top = 0;
                    self.scroll_bottom = self.rows - 1;
                }
                self.cursor_row = 0;
                self.cursor_col = 0;
                self.wrap_next = false;
            }
            's' => self.saved_cursor = (self.cursor_row, self.cursor_col),
            'u' => {
                self.cursor_row = self.saved_cursor.0.min(self.rows - 1);
                self.cursor_col = self.saved_cursor.1.min(self.cols - 1);
                self.wrap_next = false;
            }
            'm' => self.apply_sgr(nums),
            _ => {}
        }
    }

    fn enter_alt_screen(&mut self) {
        if self.alt_grid.is_none() {
            let mut alt = VecDeque::with_capacity(self.rows);
            for _ in 0..self.rows {
                alt.push_back(vec![TerminalCell::default(); self.cols]);
            }
            let saved = std::mem::replace(&mut self.grid, alt);
            self.alt_grid = Some(saved);
            self.alt_cursor = Some((self.cursor_row, self.cursor_col));
            self.cursor_row = 0;
            self.cursor_col = 0;
            self.wrap_next = false;
        }
    }

    fn leave_alt_screen(&mut self) {
        if let Some(saved) = self.alt_grid.take() {
            self.grid = saved;
            if let Some((row, col)) = self.alt_cursor.take() {
                self.cursor_row = row.min(self.rows - 1);
                self.cursor_col = col.min(self.cols - 1);
            }
            self.wrap_next = false;
        }
    }

    fn apply_sgr(&mut self, nums: &[usize]) {
        if nums.is_empty() {
            self.style = TerminalStyle::default();
            return;
        }
        let mut i = 0;
        while i < nums.len() {
            match nums[i] {
                0 => self.style = TerminalStyle::default(),
                1 => self.style.bold = true,
                22 => self.style.bold = false,
                7 => self.style.inverse = true,
                27 => self.style.inverse = false,
                30..=37 => self.style.fg = TerminalColor::Indexed((nums[i] - 30) as u8),
                39 => self.style.fg = TerminalColor::Default,
                40..=47 => self.style.bg = TerminalColor::Indexed((nums[i] - 40) as u8),
                49 => self.style.bg = TerminalColor::Default,
                90..=97 => self.style.fg = TerminalColor::Indexed((nums[i] - 90 + 8) as u8),
                100..=107 => self.style.bg = TerminalColor::Indexed((nums[i] - 100 + 8) as u8),
                38 => {
                    if let Some((color, consumed)) = parse_extended_color(&nums[i + 1..]) {
                        self.style.fg = color;
                        i += consumed;
                    }
                }
                48 => {
                    if let Some((color, consumed)) = parse_extended_color(&nums[i + 1..]) {
                        self.style.bg = color;
                        i += consumed;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}

fn parse_extended_color(rest: &[usize]) -> Option<(TerminalColor, usize)> {
    match rest.first().copied()? {
        5 if rest.len() >= 2 => Some((TerminalColor::Indexed(rest[1].min(255) as u8), 2)),
        2 if rest.len() >= 4 => Some((
            TerminalColor::Rgb(
                rest[1].min(255) as u8,
                rest[2].min(255) as u8,
                rest[3].min(255) as u8,
            ),
            4,
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_plain_text_carriage_return_and_multibyte_utf8_across_chunks() {
        let mut screen = TerminalScreen::new(40, 10);
        let msg = "你好世界\r\nhello";
        let bytes = msg.as_bytes();
        screen.feed(&bytes[..2]);
        screen.feed(&bytes[2..]);
        assert_eq!(screen.plain_text(), "你好世界\nhello");
        assert_eq!(screen.cursor(), (1, 5));
    }

    #[test]
    fn parses_ansi_colors_cursor_moves_and_alternate_screen() {
        let mut screen = TerminalScreen::new(40, 10);
        screen.feed(b"\x1b]0;Ubuntu\x07\x1b[1;32mok\x1b[0m\r\n");
        assert_eq!(screen.title(), Some("Ubuntu"));
        let spans = screen.line_spans(0);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "ok");
        assert!(spans[0].style.bold);
        assert_eq!(spans[0].style.fg, TerminalColor::Indexed(2));

        screen.feed(b"\x1b[?1049hALT\x1b[?1049l");
        assert_eq!(screen.plain_text(), "ok");
    }

    #[test]
    fn scrolls_into_scrollback_when_output_exceeds_viewport() {
        let mut screen = TerminalScreen::new(20, 5);
        for i in 0..8 {
            screen.feed(format!("line-{i}\r\n").as_bytes());
        }
        assert!(screen.scrollback_len() >= 3);
        let text = screen.plain_text();
        assert!(text.contains("line-0"));
        assert!(text.contains("line-7"));
    }

    #[test]
    fn recycled_scrollback_and_chunked_csi_match_unbuffered_output() {
        let mut payload = Vec::new();
        for i in 0..2_050 {
            payload.extend_from_slice(
                format!("\x1b[1;38;5;{}mrow-{:04}\x1b[0m\r\n", i % 16, i).as_bytes(),
            );
        }
        let mut whole = TerminalScreen::new(40, 10);
        whole.feed(&payload);
        let mut chunked = TerminalScreen::new(40, 10);
        for chunk in payload.chunks(7) {
            chunked.feed(chunk);
        }
        assert_eq!(whole.scrollback_len(), MAX_SCROLLBACK);
        assert_eq!(chunked.scrollback_len(), MAX_SCROLLBACK);
        assert_eq!(whole.plain_text(), chunked.plain_text());
        for ix in 0..whole.total_lines() {
            assert_eq!(whole.line_spans(ix), chunked.line_spans(ix));
        }
    }
}
