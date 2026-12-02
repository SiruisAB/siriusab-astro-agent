//! Pure-Rust VT100 / xterm-256color terminal emulator and egui renderer.

use std::collections::VecDeque;

use eframe::egui;

const MAX_SCROLLBACK: usize = 4000;
const BG_DEFAULT: egui::Color32 = egui::Color32::from_rgb(17, 22, 34);
const FG_DEFAULT: egui::Color32 = egui::Color32::from_rgb(230, 237, 243);
const CURSOR_COLOR: egui::Color32 = egui::Color32::from_rgb(96, 165, 250);
const SELECTION_BG: egui::Color32 = egui::Color32::from_rgba_premultiplied(37, 99, 235, 110);
const FIND_HIT_BG: egui::Color32 = egui::Color32::from_rgba_premultiplied(234, 179, 8, 95);

const ANSI_16: [egui::Color32; 16] = [
    egui::Color32::from_rgb(30, 36, 48),    // 0 black
    egui::Color32::from_rgb(248, 113, 113), // 1 red
    egui::Color32::from_rgb(74, 222, 128),  // 2 green
    egui::Color32::from_rgb(250, 204, 21),  // 3 yellow
    egui::Color32::from_rgb(96, 165, 250),  // 4 blue
    egui::Color32::from_rgb(192, 132, 252), // 5 magenta
    egui::Color32::from_rgb(34, 211, 238),  // 6 cyan
    egui::Color32::from_rgb(226, 232, 240), // 7 white
    egui::Color32::from_rgb(100, 116, 139), // 8 bright black
    egui::Color32::from_rgb(252, 165, 165), // 9 bright red
    egui::Color32::from_rgb(134, 239, 172), // 10 bright green
    egui::Color32::from_rgb(253, 224, 71),  // 11 bright yellow
    egui::Color32::from_rgb(147, 197, 253), // 12 bright blue
    egui::Color32::from_rgb(216, 180, 254), // 13 bright magenta
    egui::Color32::from_rgb(103, 232, 249), // 14 bright cyan
    egui::Color32::from_rgb(248, 250, 252), // 15 bright white
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TermColor {
    DefaultFg,
    DefaultBg,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl TermColor {
    fn to_color32(self, is_fg: bool, dim: bool, bold: bool) -> egui::Color32 {
        let base = match self {
            TermColor::DefaultFg => FG_DEFAULT,
            TermColor::DefaultBg => BG_DEFAULT,
            TermColor::Indexed(idx) => indexed_color(if bold && is_fg && idx < 8 { idx + 8 } else { idx }),
            TermColor::Rgb(r, g, b) => egui::Color32::from_rgb(r, g, b),
        };
        if dim && is_fg {
            egui::Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 168)
        } else {
            base
        }
    }
}

fn indexed_color(idx: u8) -> egui::Color32 {
    if idx < 16 {
        return ANSI_16[idx as usize];
    }
    if idx < 232 {
        let i = idx - 16;
        let r = i / 36;
        let g = (i % 36) / 6;
        let b = i % 6;
        let ch = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
        return egui::Color32::from_rgb(ch(r), ch(g), ch(b));
    }
    let gray = 8 + (idx - 232) * 10;
    egui::Color32::from_rgb(gray, gray, gray)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Cell {
    ch: char,
    width: u8,
    fg: TermColor,
    bg: TermColor,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    reverse: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            width: 1,
            fg: TermColor::DefaultFg,
            bg: TermColor::DefaultBg,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            reverse: false,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct PenStyle {
    fg: TermColor,
    bg: TermColor,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    reverse: bool,
}

impl Default for TermColor {
    fn default() -> Self {
        TermColor::DefaultFg
    }
}

impl PenStyle {
    fn reset() -> Self {
        Self {
            fg: TermColor::DefaultFg,
            bg: TermColor::DefaultBg,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            reverse: false,
        }
    }

    fn blank_cell(self) -> Cell {
        Cell {
            ch: ' ',
            width: 1,
            fg: self.fg,
            bg: self.bg,
            bold: self.bold,
            dim: self.dim,
            italic: self.italic,
            underline: self.underline,
            reverse: self.reverse,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ParseState {
    Ground,
    Escape,
    EscapeIntermediate,
    Csi,
    Osc,
    OscEsc,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GridPos {
    pub line: usize, // absolute index across scrollback + active rows
    pub col: usize,
}

pub struct TerminalEmulator {
    cols: usize,
    rows: usize,
    scrollback: VecDeque<Vec<Cell>>,
    grid: Vec<Vec<Cell>>,
    alt_grid: Vec<Vec<Cell>>,
    alt_active: bool,
    cursor_row: usize,
    cursor_col: usize,
    pending_wrap: bool,
    saved_cursor: (usize, usize, PenStyle),
    saved_alt_cursor: (usize, usize, PenStyle),
    scroll_top: usize,
    scroll_bottom: usize,
    pen: PenStyle,
    state: ParseState,
    intermediates: Vec<u8>,
    csi_buf: String,
    osc_buf: String,
    utf8_buf: [u8; 4],
    utf8_len: usize,
    utf8_expected: usize,
    pub application_cursor: bool,
    pub bracketed_paste: bool,
    pub cursor_visible: bool,
    pub title: String,
    pub remote_cwd: String,
    pub scroll_offset: usize, // lines scrolled back from live bottom
    pub selection: Option<(GridPos, GridPos)>,
    selecting: bool,
    pending_replies: Vec<String>,
}

impl TerminalEmulator {
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(20);
        let rows = rows.max(5);
        let grid = vec![vec![Cell::default(); cols]; rows];
        let alt_grid = vec![vec![Cell::default(); cols]; rows];
        Self {
            cols,
            rows,
            scrollback: VecDeque::new(),
            grid,
            alt_grid,
            alt_active: false,
            cursor_row: 0,
            cursor_col: 0,
            pending_wrap: false,
            saved_cursor: (0, 0, PenStyle::reset()),
            saved_alt_cursor: (0, 0, PenStyle::reset()),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            pen: PenStyle::reset(),
            state: ParseState::Ground,
            intermediates: Vec::new(),
            csi_buf: String::new(),
            osc_buf: String::new(),
            utf8_buf: [0; 4],
            utf8_len: 0,
            utf8_expected: 0,
            application_cursor: false,
            bracketed_paste: false,
            cursor_visible: true,
            title: String::new(),
            remote_cwd: String::new(),
            scroll_offset: 0,
            selection: None,
            selecting: false,
            pending_replies: Vec::new(),
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    pub fn take_replies(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_replies)
    }

    pub fn clear_all(&mut self) {
        self.scrollback.clear();
        for row in &mut self.grid {
            row.fill(Cell::default());
        }
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.pending_wrap = false;
        self.scroll_offset = 0;
        self.selection = None;
    }

    pub fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let new_cols = new_cols.max(20);
        let new_rows = new_rows.max(5);
        if new_cols == self.cols && new_rows == self.rows {
            return;
        }
        for target in [&mut self.grid, &mut self.alt_grid] {
            for row in target.iter_mut() {
                row.resize(new_cols, Cell::default());
            }
            if new_rows > target.len() {
                target.resize(new_rows, vec![Cell::default(); new_cols]);
            } else if new_rows < target.len() {
                // Keep cursor row inside visible screen by pushing top rows to scrollback on main grid
                let excess = target.len() - new_rows;
                let remove_top = excess.min(self.cursor_row);
                target.drain(0..remove_top);
                target.truncate(new_rows);
            }
        }
        self.cols = new_cols;
        self.rows = new_rows;
        self.cursor_row = self.cursor_row.min(new_rows - 1);
        self.cursor_col = self.cursor_col.min(new_cols - 1);
        self.pending_wrap = false;
        self.scroll_top = 0;
        self.scroll_bottom = new_rows - 1;
        self.selection = None;
    }

    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.state == ParseState::Ground {
                if self.utf8_expected > 0 {
                    if (b & 0b1100_0000) == 0b1000_0000 {
                        self.utf8_buf[self.utf8_len] = b;
                        self.utf8_len += 1;
                        if self.utf8_len == self.utf8_expected {
                            if let Ok(s) = std::str::from_utf8(&self.utf8_buf[..self.utf8_len]) {
                                if let Some(ch) = s.chars().next() {
                                    self.put_char(ch);
                                }
                            }
                            self.utf8_len = 0;
                            self.utf8_expected = 0;
                        }
                        continue;
                    } else {
                        self.utf8_len = 0;
                        self.utf8_expected = 0;
                    }
                }
                if b >= 0x80 {
                    let expected = if (b & 0b1110_0000) == 0b1100_0000 {
                        2
                    } else if (b & 0b1111_0000) == 0b1110_0000 {
                        3
                    } else if (b & 0b1111_1000) == 0b1111_0000 {
                        4
                    } else {
                        0
                    };
                    if expected > 0 {
                        self.utf8_buf[0] = b;
                        self.utf8_len = 1;
                        self.utf8_expected = expected;
                        continue;
                    }
                }
            }
            self.feed_byte(b);
        }
    }

    fn feed_byte(&mut self, b: u8) {
        match self.state {
            ParseState::Ground => match b {
                0x1b => {
                    self.state = ParseState::Escape;
                    self.intermediates.clear();
                }
                0x07 => {} // bell
                0x08 => self.backspace(),
                0x09 => self.tab(),
                0x0a..=0x0c => self.line_feed(),
                0x0d => {
                    self.cursor_col = 0;
                    self.pending_wrap = false;
                }
                0x00..=0x1f | 0x7f => {}
                ascii => self.put_char(ascii as char),
            },
            ParseState::Escape => match b {
                b'[' => {
                    self.state = ParseState::Csi;
                    self.csi_buf.clear();
                }
                b']' => {
                    self.state = ParseState::Osc;
                    self.osc_buf.clear();
                }
                b'(' | b')' | b'*' | b'+' | b'#' | b' ' => {
                    self.intermediates.push(b);
                    self.state = ParseState::EscapeIntermediate;
                }
                b'7' => {
                    self.save_cursor();
                    self.state = ParseState::Ground;
                }
                b'8' => {
                    self.restore_cursor();
                    self.state = ParseState::Ground;
                }
                b'D' => {
                    self.line_feed();
                    self.state = ParseState::Ground;
                }
                b'E' => {
                    self.cursor_col = 0;
                    self.line_feed();
                    self.state = ParseState::Ground;
                }
                b'M' => {
                    self.reverse_index();
                    self.state = ParseState::Ground;
                }
                b'c' => {
                    self.reset_state();
                    self.state = ParseState::Ground;
                }
                _ => {
                    self.state = ParseState::Ground;
                }
            },
            ParseState::EscapeIntermediate => {
                if (0x20..=0x2f).contains(&b) {
                    self.intermediates.push(b);
                } else {
                    self.state = ParseState::Ground;
                }
            }
            ParseState::Csi => {
                if (0x40..=0x7e).contains(&b) {
                    let params = std::mem::take(&mut self.csi_buf);
                    self.dispatch_csi(&params, b as char);
                    self.state = ParseState::Ground;
                } else if b == 0x1b {
                    self.state = ParseState::Escape;
                } else if b < 0x20 {
                    self.handle_c0_in_seq(b);
                } else if self.csi_buf.len() < 256 {
                    self.csi_buf.push(b as char);
                }
            }
            ParseState::Osc => {
                if b == 0x07 {
                    let osc = std::mem::take(&mut self.osc_buf);
                    self.dispatch_osc(&osc);
                    self.state = ParseState::Ground;
                } else if b == 0x1b {
                    self.state = ParseState::OscEsc;
                } else if self.osc_buf.len() < 1024 {
                    self.osc_buf.push(b as char);
                }
            }
            ParseState::OscEsc => {
                if b == b'\\' {
                    let osc = std::mem::take(&mut self.osc_buf);
                    self.dispatch_osc(&osc);
                    self.state = ParseState::Ground;
                } else {
                    self.state = ParseState::Ground;
                }
            }
        }
    }

    fn handle_c0_in_seq(&mut self, b: u8) {
        match b {
            0x08 => self.backspace(),
            0x09 => self.tab(),
            0x0a..=0x0c => self.line_feed(),
            0x0d => {
                self.cursor_col = 0;
                self.pending_wrap = false;
            }
            _ => {}
        }
    }

    fn reset_state(&mut self) {
        self.alt_active = false;
        self.pen = PenStyle::reset();
        self.application_cursor = false;
        self.bracketed_paste = false;
        self.cursor_visible = true;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.clear_all();
    }

    fn backspace(&mut self) {
        self.pending_wrap = false;
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        }
    }

    fn tab(&mut self) {
        self.pending_wrap = false;
        let next = ((self.cursor_col / 8) + 1) * 8;
        self.cursor_col = next.min(self.cols - 1);
    }

    fn line_feed(&mut self) {
        self.pending_wrap = false;
        if self.cursor_row == self.scroll_bottom {
            self.scroll_up_region(1);
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.pending_wrap = false;
        if self.cursor_row == self.scroll_top {
            self.scroll_down_region(1);
        } else if self.cursor_row > 0 {
            self.cursor_row -= 1;
        }
    }

    fn blank_row(&self) -> Vec<Cell> {
        vec![self.pen.blank_cell(); self.cols]
    }

    fn push_scrollback(&mut self, row: Vec<Cell>) {
        if self.alt_active {
            return;
        }
        if self.scrollback.len() >= MAX_SCROLLBACK {
            self.scrollback.pop_front();
        }
        self.scrollback.push_back(row);
        if self.scroll_offset > 0 {
            self.scroll_offset = (self.scroll_offset + 1).min(self.scrollback.len());
        }
    }

    fn scroll_up_region(&mut self, count: usize) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1);
        if top > bottom {
            return;
        }
        let region_len = bottom - top + 1;
        let steps = count.min(region_len);
        for _ in 0..steps {
            let removed = self.grid.remove(top);
            if top == 0 {
                self.push_scrollback(removed);
            }
            self.grid.insert(bottom, self.blank_row());
        }
    }

    fn scroll_down_region(&mut self, count: usize) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1);
        if top > bottom {
            return;
        }
        let region_len = bottom - top + 1;
        let steps = count.min(region_len);
        for _ in 0..steps {
            self.grid.remove(bottom);
            self.grid.insert(top, self.blank_row());
        }
    }

    fn put_char(&mut self, ch: char) {
        let w = char_display_width(ch);
        if w == 0 {
            return;
        }
        if self.pending_wrap || (w == 2 && self.cursor_col + 1 >= self.cols) {
            self.cursor_col = 0;
            self.line_feed();
        }
        let col = self.cursor_col.min(self.cols - 1);
        let row = self.cursor_row.min(self.rows - 1);

        // If overwriting the trailing half of a wide char, clear its leading half
        if self.grid[row][col].width == 0 && col > 0 {
            self.grid[row][col - 1].ch = ' ';
            self.grid[row][col - 1].width = 1;
        }
        // If overwriting a wide char, clear its trailing continuation cell
        if self.grid[row][col].width == 2 && col + 1 < self.cols {
            self.grid[row][col + 1].ch = ' ';
            self.grid[row][col + 1].width = 1;
        }

        self.grid[row][col] = Cell {
            ch,
            width: w as u8,
            fg: self.pen.fg,
            bg: self.pen.bg,
            bold: self.pen.bold,
            dim: self.pen.dim,
            italic: self.pen.italic,
            underline: self.pen.underline,
            reverse: self.pen.reverse,
        };
        if w == 2 && col + 1 < self.cols {
            self.grid[row][col + 1] = Cell {
                ch: ' ',
                width: 0,
                fg: self.pen.fg,
                bg: self.pen.bg,
                bold: self.pen.bold,
                dim: self.pen.dim,
                italic: self.pen.italic,
                underline: self.pen.underline,
                reverse: self.pen.reverse,
            };
        }
        if col + w >= self.cols {
            self.cursor_col = self.cols - 1;
            self.pending_wrap = true;
        } else {
            self.cursor_col = col + w;
            self.pending_wrap = false;
        }
    }

    fn save_cursor(&mut self) {
        if self.alt_active {
            self.saved_alt_cursor = (self.cursor_row, self.cursor_col, self.pen);
        } else {
            self.saved_cursor = (self.cursor_row, self.cursor_col, self.pen);
        }
    }

    fn restore_cursor(&mut self) {
        let (r, c, pen) = if self.alt_active {
            self.saved_alt_cursor
        } else {
            self.saved_cursor
        };
        self.cursor_row = r.min(self.rows - 1);
        self.cursor_col = c.min(self.cols - 1);
        self.pen = pen;
        self.pending_wrap = false;
    }

    fn set_alt_screen(&mut self, enable: bool) {
        if enable == self.alt_active {
            return;
        }
        std::mem::swap(&mut self.grid, &mut self.alt_grid);
        self.alt_active = enable;
        if enable {
            for row in &mut self.grid {
                row.fill(Cell::default());
            }
            self.cursor_row = 0;
            self.cursor_col = 0;
            self.scroll_offset = 0;
        }
        self.pending_wrap = false;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.selection = None;
    }

    fn dispatch_osc(&mut self, osc: &str) {
        let Some((code, body)) = osc.split_once(';') else {
            return;
        };
        match code {
            "0" | "2" => {
                self.title = body.to_owned();
            }
            "7" => {
                if let Some(rest) = body.strip_prefix("file://") {
                    if let Some((_, path)) = rest.split_once('/') {
                        let decoded = percent_decode(&format!("/{path}"));
                        if !decoded.is_empty() {
                            self.remote_cwd = decoded;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn dispatch_csi(&mut self, raw_params: &str, final_ch: char) {
        let private = raw_params.starts_with('?');
        let cleaned = raw_params.trim_start_matches('?').trim_start_matches('>');
        let nums: Vec<usize> = if cleaned.is_empty() {
            Vec::new()
        } else {
            cleaned
                .split(';')
                .map(|part| part.parse::<usize>().unwrap_or(0))
                .collect()
        };
        let p = |idx: usize, default: usize| -> usize {
            nums.get(idx).copied().filter(|&v| v > 0).unwrap_or(default)
        };

        if private {
            let set = final_ch == 'h';
            if final_ch == 'h' || final_ch == 'l' {
                for &mode in &nums {
                    match mode {
                        1 => self.application_cursor = set,
                        25 => self.cursor_visible = set,
                        47 | 1047 => self.set_alt_screen(set),
                        1049 => {
                            if set {
                                self.save_cursor();
                                self.set_alt_screen(true);
                            } else {
                                self.set_alt_screen(false);
                                self.restore_cursor();
                            }
                        }
                        2004 => self.bracketed_paste = set,
                        _ => {}
                    }
                }
            }
            return;
        }

        match final_ch {
            'A' => {
                self.pending_wrap = false;
                self.cursor_row = self.cursor_row.saturating_sub(p(0, 1)).max(self.scroll_top);
            }
            'B' => {
                self.pending_wrap = false;
                self.cursor_row = (self.cursor_row + p(0, 1)).min(self.scroll_bottom);
            }
            'C' => {
                self.pending_wrap = false;
                self.cursor_col = (self.cursor_col + p(0, 1)).min(self.cols - 1);
            }
            'D' => {
                self.pending_wrap = false;
                self.cursor_col = self.cursor_col.saturating_sub(p(0, 1));
            }
            'E' => {
                self.pending_wrap = false;
                self.cursor_row = (self.cursor_row + p(0, 1)).min(self.scroll_bottom);
                self.cursor_col = 0;
            }
            'F' => {
                self.pending_wrap = false;
                self.cursor_row = self.cursor_row.saturating_sub(p(0, 1)).max(self.scroll_top);
                self.cursor_col = 0;
            }
            'G' | '`' => {
                self.pending_wrap = false;
                self.cursor_col = (p(0, 1) - 1).min(self.cols - 1);
            }
            'd' => {
                self.pending_wrap = false;
                self.cursor_row = (p(0, 1) - 1).min(self.rows - 1);
            }
            'H' | 'f' => {
                self.pending_wrap = false;
                self.cursor_row = (p(0, 1) - 1).min(self.rows - 1);
                self.cursor_col = (p(1, 1) - 1).min(self.cols - 1);
            }
            'J' => {
                let mode = nums.first().copied().unwrap_or(0);
                let blank = self.pen.blank_cell();
                match mode {
                    0 => {
                        for c in self.cursor_col..self.cols {
                            self.grid[self.cursor_row][c] = blank;
                        }
                        for r in (self.cursor_row + 1)..self.rows {
                            self.grid[r].fill(blank);
                        }
                    }
                    1 => {
                        for r in 0..self.cursor_row {
                            self.grid[r].fill(blank);
                        }
                        for c in 0..=self.cursor_col.min(self.cols - 1) {
                            self.grid[self.cursor_row][c] = blank;
                        }
                    }
                    2 | 3 => {
                        if mode == 3 {
                            self.scrollback.clear();
                            self.scroll_offset = 0;
                        }
                        for row in &mut self.grid {
                            row.fill(blank);
                        }
                    }
                    _ => {}
                }
            }
            'K' => {
                let mode = nums.first().copied().unwrap_or(0);
                let blank = self.pen.blank_cell();
                let r = self.cursor_row;
                match mode {
                    0 => {
                        for c in self.cursor_col..self.cols {
                            self.grid[r][c] = blank;
                        }
                    }
                    1 => {
                        for c in 0..=self.cursor_col.min(self.cols - 1) {
                            self.grid[r][c] = blank;
                        }
                    }
                    2 => self.grid[r].fill(blank),
                    _ => {}
                }
            }
            'L' => {
                let count = p(0, 1).min(self.scroll_bottom - self.cursor_row + 1);
                for _ in 0..count {
                    self.grid.remove(self.scroll_bottom);
                    self.grid.insert(self.cursor_row, self.blank_row());
                }
            }
            'M' => {
                let count = p(0, 1).min(self.scroll_bottom - self.cursor_row + 1);
                for _ in 0..count {
                    self.grid.remove(self.cursor_row);
                    self.grid.insert(self.scroll_bottom, self.blank_row());
                }
            }
            '@' => {
                let count = p(0, 1).min(self.cols - self.cursor_col);
                let r = self.cursor_row;
                let blank = self.pen.blank_cell();
                for _ in 0..count {
                    self.grid[r].pop();
                    self.grid[r].insert(self.cursor_col, blank);
                }
            }
            'P' => {
                let count = p(0, 1).min(self.cols - self.cursor_col);
                let r = self.cursor_row;
                let blank = self.pen.blank_cell();
                for _ in 0..count {
                    self.grid[r].remove(self.cursor_col);
                    self.grid[r].push(blank);
                }
            }
            'X' => {
                let count = p(0, 1).min(self.cols - self.cursor_col);
                let blank = self.pen.blank_cell();
                for c in self.cursor_col..(self.cursor_col + count) {
                    self.grid[self.cursor_row][c] = blank;
                }
            }
            'S' => self.scroll_up_region(p(0, 1)),
            'T' => self.scroll_down_region(p(0, 1)),
            'r' => {
                let top = p(0, 1).saturating_sub(1).min(self.rows - 1);
                let bottom = p(1, self.rows).saturating_sub(1).min(self.rows - 1);
                if top < bottom {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                    self.cursor_row = 0;
                    self.cursor_col = 0;
                    self.pending_wrap = false;
                }
            }
            's' => self.save_cursor(),
            'u' => self.restore_cursor(),
            'n' => {
                if nums.first().copied() == Some(6) {
                    self.pending_replies.push(format!(
                        "\x1b[{};{}R",
                        self.cursor_row + 1,
                        self.cursor_col + 1
                    ));
                }
            }
            'm' => self.apply_sgr(&nums),
            _ => {}
        }
    }

    fn apply_sgr(&mut self, nums: &[usize]) {
        if nums.is_empty() {
            self.pen = PenStyle::reset();
            return;
        }
        let mut i = 0;
        while i < nums.len() {
            match nums[i] {
                0 => self.pen = PenStyle::reset(),
                1 => self.pen.bold = true,
                2 => self.pen.dim = true,
                3 => self.pen.italic = true,
                4 => self.pen.underline = true,
                7 => self.pen.reverse = true,
                22 => {
                    self.pen.bold = false;
                    self.pen.dim = false;
                }
                23 => self.pen.italic = false,
                24 => self.pen.underline = false,
                27 => self.pen.reverse = false,
                30..=37 => self.pen.fg = TermColor::Indexed((nums[i] - 30) as u8),
                39 => self.pen.fg = TermColor::DefaultFg,
                40..=47 => self.pen.bg = TermColor::Indexed((nums[i] - 40) as u8),
                49 => self.pen.bg = TermColor::DefaultBg,
                90..=97 => self.pen.fg = TermColor::Indexed((nums[i] - 90 + 8) as u8),
                100..=107 => self.pen.bg = TermColor::Indexed((nums[i] - 100 + 8) as u8),
                38 | 48 => {
                    let is_fg = nums[i] == 38;
                    if i + 2 < nums.len() && nums[i + 1] == 5 {
                        let color = TermColor::Indexed((nums[i + 2] & 0xff) as u8);
                        if is_fg {
                            self.pen.fg = color;
                        } else {
                            self.pen.bg = color;
                        }
                        i += 2;
                    } else if i + 4 < nums.len() && nums[i + 1] == 2 {
                        let color = TermColor::Rgb(
                            nums[i + 2].min(255) as u8,
                            nums[i + 3].min(255) as u8,
                            nums[i + 4].min(255) as u8,
                        );
                        if is_fg {
                            self.pen.fg = color;
                        } else {
                            self.pen.bg = color;
                        }
                        i += 4;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    pub fn total_lines(&self) -> usize {
        if self.alt_active {
            self.rows
        } else {
            self.scrollback.len() + self.rows
        }
    }

    fn line_at(&self, abs_line: usize) -> Option<&Vec<Cell>> {
        if self.alt_active {
            return self.grid.get(abs_line);
        }
        let sb_len = self.scrollback.len();
        if abs_line < sb_len {
            self.scrollback.get(abs_line)
        } else {
            self.grid.get(abs_line - sb_len)
        }
    }

    pub fn line_text(&self, abs_line: usize) -> String {
        let Some(row) = self.line_at(abs_line) else {
            return String::new();
        };
        let mut s = String::new();
        for cell in row {
            if cell.width > 0 {
                s.push(cell.ch);
            }
        }
        s.trim_end().to_owned()
    }

    pub fn selected_text(&self) -> String {
        let Some((a, b)) = self.selection else {
            return String::new();
        };
        let (start, end) = ordered_pair(a, b);
        if start == end {
            return String::new();
        }
        let mut lines = Vec::new();
        for abs_line in start.line..=end.line {
            let Some(row) = self.line_at(abs_line) else {
                continue;
            };
            let c_start = if abs_line == start.line { start.col } else { 0 };
            let c_end = if abs_line == end.line {
                end.col.min(row.len().saturating_sub(1))
            } else {
                row.len().saturating_sub(1)
            };
            let mut s = String::new();
            for c in c_start..=c_end {
                if let Some(cell) = row.get(c) {
                    if cell.width > 0 {
                        s.push(cell.ch);
                    }
                }
            }
            lines.push(s.trim_end().to_owned());
        }
        lines.join("\n")
    }

    pub fn tail_text(&self, max_lines: usize) -> String {
        let total = self.total_lines();
        let mut collected: Vec<String> = Vec::new();
        for idx in (0..total).rev() {
            let t = self.line_text(idx);
            if !collected.is_empty() || !t.is_empty() {
                collected.push(t);
                if collected.len() >= max_lines {
                    break;
                }
            }
        }
        collected.reverse();
        collected.join("\n").trim().to_owned()
    }

    pub fn find_all(&self, query: &str) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for line in 0..self.total_lines() {
            if self.line_text(line).to_lowercase().contains(&q) {
                hits.push(line);
            }
        }
        hits
    }

    pub fn jump_to_line(&mut self, abs_line: usize) {
        if self.alt_active {
            return;
        }
        let total = self.total_lines();
        if abs_line >= total {
            self.scroll_offset = 0;
            return;
        }
        let target_top = abs_line.saturating_sub(self.rows / 3);
        let bottom_top = self.scrollback.len();
        self.scroll_offset = bottom_top.saturating_sub(target_top).min(self.scrollback.len());
    }
}

fn ordered_pair(a: GridPos, b: GridPos) -> (GridPos, GridPos) {
    if a.line < b.line || (a.line == b.line && a.col <= b.col) {
        (a, b)
    } else {
        (b, a)
    }
}

fn char_display_width(ch: char) -> usize {
    let code = ch as u32;
    if code < 0x20 || code == 0x7f {
        return 0;
    }
    if (0x1100..=0x115f).contains(&code)
        || (0x2e80..=0xa4cf).contains(&code) && code != 0x303f
        || (0xac00..=0xd7a3).contains(&code)
        || (0xf900..=0xfaff).contains(&code)
        || (0xfe10..=0xfe19).contains(&code)
        || (0xfe30..=0xfe6f).contains(&code)
        || (0xff01..=0xff60).contains(&code)
        || (0xffe0..=0xffe6).contains(&code)
        || (0x1f300..=0x1faff).contains(&code)
        || (0x20000..=0x3ffff).contains(&code)
    {
        2
    } else {
        1
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(s) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(s, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub struct TerminalRenderResult {
    pub input_to_send: String,
    pub resized: Option<(usize, usize)>,
    pub send_to_ai: Option<String>,
    pub toggle_find: bool,
    pub copied_notice: bool,
}

pub fn render_terminal(
    ui: &mut egui::Ui,
    term: &mut TerminalEmulator,
    id_salt: impl std::hash::Hash,
    font_size: f32,
    find_query: &str,
    can_write: bool,
) -> TerminalRenderResult {
    let mut result = TerminalRenderResult {
        input_to_send: String::new(),
        resized: None,
        send_to_ai: None,
        toggle_find: false,
        copied_notice: false,
    };

    let avail = ui.available_size();
    let frame_rect = ui.allocate_rect(
        egui::Rect::from_min_size(ui.next_widget_position(), egui::vec2(avail.x.max(120.0), avail.y.max(80.0))),
        egui::Sense::click_and_drag(),
    );
    let response = frame_rect;
    let rect = response.rect;

    ui.painter().rect_filled(rect, 8.0, BG_DEFAULT);
    let has_focus = response.has_focus();
    ui.painter().rect_stroke(
        rect,
        8.0,
        egui::Stroke::new(
            if has_focus { 1.5 } else { 1.0 },
            if has_focus {
                crate::theme::ACCENT
            } else {
                egui::Color32::from_rgb(38, 49, 70)
            },
        ),
        egui::StrokeKind::Inside,
    );

    let padding = 8.0;
    let inner = rect.shrink(padding);
    let font_id = egui::FontId::monospace(font_size.clamp(10.0, 24.0));
    let sample = ui
        .painter()
        .layout_no_wrap("M".into(), font_id.clone(), FG_DEFAULT);
    let cell_w = sample.rect.width().max(6.0);
    let cell_h = (sample.rect.height() + 2.0).max(13.0);

    let cols = ((inner.width() - 8.0) / cell_w).floor().max(20.0) as usize;
    let rows = (inner.height() / cell_h).floor().max(5.0) as usize;
    if (cols, rows) != term.size() {
        term.resize(cols, rows);
        result.resized = Some((cols, rows));
    }

    if response.clicked() {
        response.request_focus();
    }
    if has_focus {
        ui.memory_mut(|mem| {
            mem.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
    }

    let sb_len = if term.alt_active {
        0
    } else {
        term.scrollback.len()
    };
    term.scroll_offset = term.scroll_offset.min(sb_len);
    let top_abs_line = sb_len.saturating_sub(term.scroll_offset);

    // Mouse wheel scrollback
    if response.hovered() {
        let scroll_delta = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll_delta.abs() > 1.0 {
            let lines = (scroll_delta / cell_h).round() as isize;
            if lines != 0 {
                if lines > 0 {
                    term.scroll_offset = (term.scroll_offset + lines as usize).min(sb_len);
                } else {
                    term.scroll_offset = term.scroll_offset.saturating_sub((-lines) as usize);
                }
            }
        }
    }

    // Pointer selection
    let total_lines = term.total_lines();
    let pointer_to_grid = |pos: egui::Pos2| -> GridPos {
        let rel_col = ((pos.x - inner.left()) / cell_w).floor().max(0.0) as usize;
        let rel_row = ((pos.y - inner.top()) / cell_h).floor().max(0.0) as usize;
        GridPos {
            line: (top_abs_line + rel_row.min(rows - 1)).min(total_lines.saturating_sub(1)),
            col: rel_col.min(cols - 1),
        }
    };
    if response.drag_started_by(egui::PointerButton::Primary) {
        response.request_focus();
        if let Some(pos) = response.interact_pointer_pos() {
            let g = pointer_to_grid(pos);
            term.selection = Some((g, g));
            term.selecting = true;
        }
    }
    if term.selecting && response.dragged_by(egui::PointerButton::Primary) {
        if let Some(pos) = ui.input(|i| i.pointer.latest_pos()) {
            let g = pointer_to_grid(pos);
            if let Some((start, _)) = term.selection {
                term.selection = Some((start, g));
            }
        }
    }
    if response.drag_stopped() {
        term.selecting = false;
    }

    // Right-click context menu
    response.context_menu(|ui| {
        let selected = term.selected_text();
        if ui
            .add_enabled(!selected.is_empty(), egui::Button::new("复制选中内容"))
            .clicked()
        {
            ui.ctx().copy_text(selected.clone());
            result.copied_notice = true;
            ui.close();
        }
        if ui
            .add_enabled(can_write, egui::Button::new("粘贴文本"))
            .clicked()
        {
            // Trigger OS paste via keyboard shortcut note or clipboard read unavailable directly; ask egui to paste?
            ui.close();
        }
        if ui.button("发送末尾输出给 AI 对话").clicked() {
            let txt = if !selected.is_empty() {
                selected.clone()
            } else {
                term.tail_text(60)
            };
            if !txt.is_empty() {
                result.send_to_ai = Some(txt);
            }
            ui.close();
        }
        if ui.button("清空滚动缓冲").clicked() {
            term.clear_all();
            ui.close();
        }
    });

    // Keyboard input when focused
    if has_focus {
        let mut out = String::new();
        let events = ui.input(|i| i.events.clone());
        let app_cursor = term.application_cursor;
        let bracketed = term.bracketed_paste;
        for ev in events {
            match ev {
                egui::Event::Copy => {
                    let selected = term.selected_text();
                    if !selected.is_empty() {
                        ui.ctx().copy_text(selected);
                        result.copied_notice = true;
                    } else if can_write {
                        out.push('\x03');
                    }
                }
                egui::Event::Paste(text) => {
                    if can_write && !text.is_empty() {
                        if bracketed {
                            out.push_str("\x1b[200~");
                            out.push_str(&text);
                            out.push_str("\x1b[201~");
                        } else {
                            out.push_str(&text);
                        }
                    }
                }
                egui::Event::Text(text) => {
                    if can_write && !text.is_empty() {
                        term.scroll_offset = 0;
                        out.push_str(&text);
                    }
                }
                egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                    if can_write && !text.is_empty() {
                        term.scroll_offset = 0;
                        out.push_str(&text);
                    }
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if modifiers.ctrl && modifiers.shift && key == egui::Key::C {
                        let selected = term.selected_text();
                        if !selected.is_empty() {
                            ui.ctx().copy_text(selected);
                            result.copied_notice = true;
                        }
                        continue;
                    }
                    if modifiers.ctrl && modifiers.shift && key == egui::Key::F {
                        result.toggle_find = true;
                        continue;
                    }
                    if modifiers.shift && key == egui::Key::PageUp {
                        term.scroll_offset = (term.scroll_offset + rows.saturating_sub(2)).min(sb_len);
                        continue;
                    }
                    if modifiers.shift && key == egui::Key::PageDown {
                        term.scroll_offset = term.scroll_offset.saturating_sub(rows.saturating_sub(2));
                        continue;
                    }
                    if !can_write {
                        continue;
                    }
                    if let Some(seq) = translate_key(key, modifiers, app_cursor) {
                        term.scroll_offset = 0;
                        out.push_str(&seq);
                    }
                }
                _ => {}
            }
        }
        if !out.is_empty() {
            result.input_to_send = out;
        }
    }

    // Paint terminal grid
    let painter = ui.painter_at(rect);
    let sel_range = term.selection.map(|(a, b)| ordered_pair(a, b));
    let find_q = find_query.trim().to_lowercase();

    for vis_r in 0..rows {
        let abs_line = top_abs_line + vis_r;
        let Some(row) = term.line_at(abs_line) else {
            break;
        };
        let y = inner.top() + vis_r as f32 * cell_h;
        let line_match = !find_q.is_empty() && term.line_text(abs_line).to_lowercase().contains(&find_q);
        if line_match {
            painter.rect_filled(
                egui::Rect::from_min_size(egui::pos2(inner.left(), y), egui::vec2(inner.width(), cell_h)),
                0.0,
                FIND_HIT_BG,
            );
        }

        // Background & selection spans
        let mut c = 0;
        while c < cols && c < row.len() {
            let cell = row[c];
            let selected = sel_range.is_some_and(|(s, e)| {
                (abs_line > s.line || (abs_line == s.line && c >= s.col))
                    && (abs_line < e.line || (abs_line == e.line && c <= e.col))
            });
            let bg = if selected {
                SELECTION_BG
            } else if cell.reverse {
                cell.fg.to_color32(true, false, cell.bold)
            } else {
                cell.bg.to_color32(false, false, false)
            };
            if bg != BG_DEFAULT {
                painter.rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(inner.left() + c as f32 * cell_w, y),
                        egui::vec2(cell_w * (cell.width.max(1) as f32), cell_h),
                    ),
                    0.0,
                    bg,
                );
            }
            c += 1;
        }

        // Foreground text grouped into runs of same color/style (skipping continuation width=0 cells)
        let mut c = 0;
        while c < cols && c < row.len() {
            let cell = row[c];
            if cell.width == 0 || cell.ch == ' ' {
                if cell.underline {
                    let fg = effective_fg(cell);
                    painter.line_segment(
                        [
                            egui::pos2(inner.left() + c as f32 * cell_w, y + cell_h - 1.5),
                            egui::pos2(inner.left() + (c + 1) as f32 * cell_w, y + cell_h - 1.5),
                        ],
                        egui::Stroke::new(1.0, fg),
                    );
                }
                c += 1;
                continue;
            }
            let start_col = c;
            let fg = effective_fg(cell);
            let underline = cell.underline;
            let mut text_run = String::new();
            while c < cols && c < row.len() {
                let cur = row[c];
                if cur.width == 0 {
                    c += 1;
                    continue;
                }
                if cur.width == 2 || effective_fg(cur) != fg || cur.underline != underline || cur.ch == ' ' {
                    if c == start_col {
                        text_run.push(cur.ch);
                        c += cur.width as usize;
                    }
                    break;
                }
                text_run.push(cur.ch);
                c += 1;
            }
            let x = inner.left() + start_col as f32 * cell_w;
            painter.text(
                egui::pos2(x, y + 1.0),
                egui::Align2::LEFT_TOP,
                &text_run,
                font_id.clone(),
                fg,
            );
            if underline {
                let end_x = inner.left() + c as f32 * cell_w;
                painter.line_segment(
                    [egui::pos2(x, y + cell_h - 1.5), egui::pos2(end_x, y + cell_h - 1.5)],
                    egui::Stroke::new(1.0, fg),
                );
            }
        }
    }

    // Cursor
    if term.scroll_offset == 0 && term.cursor_visible {
        let cur_x = inner.left() + term.cursor_col.min(cols - 1) as f32 * cell_w;
        let cur_y = inner.top() + term.cursor_row.min(rows - 1) as f32 * cell_h;
        let cur_rect = egui::Rect::from_min_size(egui::pos2(cur_x, cur_y + 1.0), egui::vec2(cell_w, cell_h - 2.0));
        if has_focus {
            painter.rect_filled(
                cur_rect,
                1.5,
                egui::Color32::from_rgba_unmultiplied(CURSOR_COLOR.r(), CURSOR_COLOR.g(), CURSOR_COLOR.b(), 150),
            );
        } else {
            painter.rect_stroke(cur_rect, 1.5, egui::Stroke::new(1.0, CURSOR_COLOR), egui::StrokeKind::Inside);
        }
    }

    // Scrollbar indicator
    if sb_len > 0 {
        let track = egui::Rect::from_min_max(
            egui::pos2(rect.right() - 6.0, inner.top()),
            egui::pos2(rect.right() - 2.0, inner.bottom()),
        );
        let total = (sb_len + rows) as f32;
        let frac_h = (rows as f32 / total).clamp(0.06, 1.0);
        let thumb_h = track.height() * frac_h;
        let pos_frac = (top_abs_line as f32 / sb_len as f32).clamp(0.0, 1.0);
        let thumb_y = track.top() + (track.height() - thumb_h) * pos_frac;
        painter.rect_filled(
            egui::Rect::from_min_size(egui::pos2(track.left(), thumb_y), egui::vec2(track.width(), thumb_h)),
            2.0,
            egui::Color32::from_rgb(71, 85, 105),
        );
    }

    let _ = id_salt;
    result
}

fn effective_fg(cell: Cell) -> egui::Color32 {
    if cell.reverse {
        cell.bg.to_color32(false, false, false)
    } else {
        cell.fg.to_color32(true, cell.dim, cell.bold)
    }
}

fn translate_key(key: egui::Key, modifiers: egui::Modifiers, app_cursor: bool) -> Option<String> {
    if modifiers.ctrl && !modifiers.alt && !modifiers.shift {
        let ctrl_char = match key {
            egui::Key::A => Some(1u8),
            egui::Key::B => Some(2),
            egui::Key::C => Some(3),
            egui::Key::D => Some(4),
            egui::Key::E => Some(5),
            egui::Key::F => Some(6),
            egui::Key::G => Some(7),
            egui::Key::H => Some(8),
            egui::Key::I => Some(9),
            egui::Key::J => Some(10),
            egui::Key::K => Some(11),
            egui::Key::L => Some(12),
            egui::Key::M => Some(13),
            egui::Key::N => Some(14),
            egui::Key::O => Some(15),
            egui::Key::P => Some(16),
            egui::Key::Q => Some(17),
            egui::Key::R => Some(18),
            egui::Key::S => Some(19),
            egui::Key::T => Some(20),
            egui::Key::U => Some(21),
            egui::Key::V => Some(22),
            egui::Key::W => Some(23),
            egui::Key::X => Some(24),
            egui::Key::Y => Some(25),
            egui::Key::Z => Some(26),
            egui::Key::OpenBracket => Some(27),
            egui::Key::Backslash => Some(28),
            egui::Key::CloseBracket => Some(29),
            _ => None,
        };
        if let Some(code) = ctrl_char {
            return Some((code as char).to_string());
        }
    }

    let prefix = if app_cursor { "\x1bO" } else { "\x1b[" };
    match key {
        egui::Key::Enter => Some("\r".into()),
        egui::Key::Backspace => Some(if modifiers.alt { "\x1b\x7f" } else { "\x7f" }.into()),
        egui::Key::Tab => Some(if modifiers.shift { "\x1b[Z" } else { "\t" }.into()),
        egui::Key::Escape => Some("\x1b".into()),
        egui::Key::ArrowUp => Some(format!("{prefix}A")),
        egui::Key::ArrowDown => Some(format!("{prefix}B")),
        egui::Key::ArrowRight => Some(format!("{prefix}C")),
        egui::Key::ArrowLeft => Some(format!("{prefix}D")),
        egui::Key::Home => Some(format!("{prefix}H")),
        egui::Key::End => Some(format!("{prefix}F")),
        egui::Key::Insert => Some("\x1b[2~".into()),
        egui::Key::Delete => Some("\x1b[3~".into()),
        egui::Key::PageUp => Some("\x1b[5~".into()),
        egui::Key::PageDown => Some("\x1b[6~".into()),
        egui::Key::F1 => Some("\x1bOP".into()),
        egui::Key::F2 => Some("\x1bOQ".into()),
        egui::Key::F3 => Some("\x1bOR".into()),
        egui::Key::F4 => Some("\x1bOS".into()),
        egui::Key::F5 => Some("\x1b[15~".into()),
        egui::Key::F6 => Some("\x1b[17~".into()),
        egui::Key::F7 => Some("\x1b[18~".into()),
        egui::Key::F8 => Some("\x1b[19~".into()),
        egui::Key::F9 => Some("\x1b[20~".into()),
        egui::Key::F10 => Some("\x1b[21~".into()),
        egui::Key::F11 => Some("\x1b[23~".into()),
        egui::Key::F12 => Some("\x1b[24~".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cjk_sgr_cursor_and_alt_screen() {
        let mut term = TerminalEmulator::new(40, 10);
        term.feed_bytes(b"\x1b[32mhello \xe4\xb8\xad\xe6\x96\x87\x1b[0m\r\nsecond");
        assert_eq!(term.line_text(0), "hello 中文");
        assert_eq!(term.line_text(1), "second");

        // Enter alternate screen, write htop header, then exit back
        term.feed_bytes(b"\x1b[?1049h\x1b[1;1HALT SCREEN");
        assert_eq!(term.line_text(0), "ALT SCREEN");
        term.feed_bytes(b"\x1b[?1049l");
        assert_eq!(term.line_text(0), "hello 中文");
        assert_eq!(term.line_text(1), "second");
    }

    #[test]
    fn tracks_osc7_cwd_and_selection_text() {
        let mut term = TerminalEmulator::new(40, 10);
        term.feed_bytes(b"\x1b]7;file://gpu01/home/lee/astro%20run\x07line0\r\nline1");
        assert_eq!(term.remote_cwd, "/home/lee/astro run");
        term.selection = Some((GridPos { line: 0, col: 1 }, GridPos { line: 1, col: 3 }));
        assert_eq!(term.selected_text(), "ine0\nline");
    }
}
