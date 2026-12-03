pub const COLUMNS: usize = 100;
pub const MAX_VISIBLE_ROWS: usize = 36;
pub const HISTORY_ROWS: usize = 64;

pub struct Scrollback {
    lines: [[u8; COLUMNS]; MAX_VISIBLE_ROWS + HISTORY_ROWS],
    oldest: usize,
    used: usize,
    height: usize,
    back: usize,
}

impl Scrollback {
    pub fn new(height: usize) -> Self {
        assert!((1..=MAX_VISIBLE_ROWS).contains(&height));
        Self {
            lines: [[b' '; COLUMNS]; MAX_VISIBLE_ROWS + HISTORY_ROWS],
            oldest: 0,
            used: height,
            height,
            back: 0,
        }
    }

    fn capacity(&self) -> usize {
        self.height + HISTORY_ROWS
    }

    fn index(&self, line: usize) -> usize {
        (self.oldest + line) % self.capacity()
    }

    pub fn visible(&self) -> impl Iterator<Item = &[u8; COLUMNS]> {
        let first = self.used - self.height - self.back;
        (first..first + self.height).map(|line| &self.lines[self.index(line)])
    }

    pub fn live_line(&mut self, row: usize) -> &mut [u8; COLUMNS] {
        assert!(row < self.height);
        let index = self.index(self.used - self.height + row);
        &mut self.lines[index]
    }

    pub fn advance(&mut self) {
        let tail = self.index(self.used);
        self.lines[tail].fill(b' ');
        if self.used == self.capacity() {
            self.oldest = self.index(1);
        } else {
            self.used += 1;
        }
        self.back = 0;
    }

    pub fn page_up(&mut self) -> bool {
        self.set_back((self.back + self.height).min(self.used - self.height))
    }

    pub fn page_down(&mut self) -> bool {
        self.set_back(self.back.saturating_sub(self.height))
    }

    pub fn end(&mut self) -> bool {
        self.set_back(0)
    }

    pub fn viewing_history(&self) -> bool {
        self.back != 0
    }

    fn set_back(&mut self, back: usize) -> bool {
        core::mem::replace(&mut self.back, back) != back
    }
}
