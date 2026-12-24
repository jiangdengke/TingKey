//! Reconcile full recognition hypotheses against one initially empty insertion
//! point. Offsets are UTF-16 units. AppKit usually confirms changes immediately,
//! whereas a renderer process can publish the updated selection several frames later.
use std::{
    ops::Range,
    time::{Duration, Instant},
};

#[derive(PartialEq, Eq)]
pub struct Position {
    pub selection: Range<usize>,
    pub characters: usize,
}

pub trait Editor {
    fn position(&self) -> Option<Position>;
    fn matches(&self, range: Range<usize>, expected: &str) -> bool;
    fn select(&self, range: Range<usize>) -> bool;
    fn replace_selection(&self, expected: Range<usize>, text: &str) -> bool;
    fn asynchronous(&self) -> bool {
        false
    }
}

enum Pending {
    Selection {
        from: usize,
        shared: usize,
        next: String,
    },
    Write,
}

pub struct Draft {
    start: usize,
    original_len: usize,
    written: String,
    pending: Option<(Pending, Instant)>,
    // An empty contenteditable can report its placeholder <br> as one
    // character. It disappears on the first insertion and returns on Esc.
    placeholder: bool,
    cancelling: bool,
}

const MOVED: &str = "光标或文字已变化，已停止实时输入";
const UNCONFIRMED: &str = "无法确认实时输入，已停止以免重复";
const ACK_TIMEOUT: Duration = Duration::from_millis(800);

impl Draft {
    pub fn begin(editor: &impl Editor) -> Option<Self> {
        let Position {
            selection,
            characters,
        } = editor.position()?;
        if selection.start != selection.end || selection.end > characters {
            return None;
        }
        Some(Self {
            start: selection.start,
            original_len: characters,
            written: String::new(),
            pending: None,
            placeholder: editor.asynchronous() && characters == 1 && selection.start == 0,
            cancelling: false,
        })
    }

    pub fn has_text(&self) -> bool {
        !self.written.is_empty()
    }
    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    fn end(&self) -> usize {
        self.start + self.written.encode_utf16().count()
    }
    fn owns(&self, editor: &impl Editor, selection: Range<usize>) -> bool {
        let len = self.written.encode_utf16().count();
        let Some(total) = self.original_len.checked_add(len) else {
            return false;
        };
        editor.position()
            == Some(Position {
                selection,
                characters: total,
            })
            && (len == 0 || editor.matches(self.start..self.start + len, &self.written))
    }

    /// Call only with the newest complete hypothesis, after any prior
    /// mutation was acknowledged. Never simulate a series of backspaces.
    pub fn update(&mut self, editor: &impl Editor, next: &str) -> Result<(), &'static str> {
        let end = self.end();
        if self.waiting() || !self.owns(editor, end..end) {
            return Err(MOVED);
        }
        if next == self.written {
            return Ok(());
        }
        let shared = self
            .written
            .chars()
            .zip(next.chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum::<usize>();
        let from = self.start + next[..shared].encode_utf16().count();
        if from < end {
            self.select(editor, from, shared, next.to_owned())?;
        } else {
            self.write(editor, next.to_owned(), shared)?;
        }
        self.poll(editor)
    }

    fn select(
        &mut self,
        editor: &impl Editor,
        from: usize,
        shared: usize,
        next: String,
    ) -> Result<(), &'static str> {
        if !editor.select(from..self.end()) {
            return Err(MOVED);
        }
        self.pending = Some((Pending::Selection { from, shared, next }, Instant::now()));
        Ok(())
    }

    fn write(
        &mut self,
        editor: &impl Editor,
        next: String,
        shared: usize,
    ) -> Result<(), &'static str> {
        let end = self.end();
        let from = self.start + next[..shared].encode_utf16().count();
        if !editor.replace_selection(from..end, &next[shared..]) {
            if from < end && self.owns(editor, from..end) {
                editor.select(end..end);
            }
            return Err(UNCONFIRMED);
        }
        self.written = next;
        self.pending = Some((Pending::Write, Instant::now()));
        Ok(())
    }

    fn confirmed(&mut self, editor: &impl Editor) -> bool {
        let end = self.end();
        if self.owns(editor, end..end) {
            if self.has_text() {
                self.placeholder = false;
            }
            return true;
        }
        // Accept the disappearing placeholder only with a verified full
        // match at offset zero. Never use the count alone as confirmation.
        if self.placeholder
            && self.has_text()
            && editor.position()
                == Some(Position {
                    selection: end..end,
                    characters: end,
                })
            && editor.matches(0..end, &self.written)
        {
            self.original_len = 0;
            self.placeholder = false;
            return true;
        }
        false
    }

    /// Wait without blocking the main run loop. A stale selection is never
    /// treated as permission to overwrite, and a write is never repeated.
    pub fn poll(&mut self, editor: &impl Editor) -> Result<(), &'static str> {
        while let Some((pending, since)) = self.pending.take() {
            if since.elapsed() >= ACK_TIMEOUT {
                return Err(UNCONFIRMED);
            }
            match pending {
                Pending::Selection { from, shared, next }
                    if self.owns(editor, from..self.end()) =>
                {
                    if self.cancelling && from != self.start {
                        self.select(editor, self.start, 0, String::new())?;
                    } else if self.cancelling {
                        self.write(editor, String::new(), 0)?;
                    } else {
                        self.write(editor, next, shared)?;
                    }
                }
                Pending::Write if self.confirmed(editor) => {
                    if self.cancelling && self.has_text() {
                        self.select(editor, self.start, 0, String::new())?;
                    }
                }
                // Completion of a clear needs no further mutation. In an
                // empty rich editor the placeholder may already be back.
                Pending::Write if self.cancelling && !self.has_text() => {}
                _ if editor.asynchronous() => {
                    self.pending = Some((pending, since));
                    break;
                }
                Pending::Selection { .. } => return Err(MOVED),
                Pending::Write => return Err(UNCONFIRMED),
            }
        }
        Ok(())
    }

    pub fn cancel(&mut self, editor: &impl Editor) -> Result<(), &'static str> {
        self.cancelling = true;
        if self.waiting() {
            self.poll(editor)
        } else {
            self.update(editor, "")
        }
    }
}
