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
    /// Chromium may expose a CSS placeholder before the empty caret.
    fn generated_hint(&self) -> Option<bool> {
        Some(false)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placeholder {
    None,
    LineBreak,
    Overlay,
}

pub struct Draft {
    start: usize,
    original_len: usize,
    written: String,
    pending: Option<(Pending, Instant)>,
    delayed: bool,
    // Only the first insertion can displace an empty editor's hint.
    placeholder: Placeholder,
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
        // A bare <br> accounts for one character. In Hermes, Chromium
        // also counts ::before text and places the caret AFTER the hint,
        // immediately before the optional <br>. Don't assume it's empty.
        let placeholder = if editor.asynchronous() && selection.start == 0 && characters == 1 {
            Placeholder::LineBreak
        } else if selection.start > 0
            && characters - selection.start <= 1
            && editor.generated_hint() == Some(true)
        {
            tracing::debug!("detected editor placeholder overlay");
            Placeholder::Overlay
        } else {
            Placeholder::None
        };
        Some(Self {
            start: selection.start,
            original_len: characters,
            written: String::new(),
            pending: None,
            delayed: false,
            placeholder,
            cancelling: false,
        })
    }

    pub fn has_text(&self) -> bool {
        !self.written.is_empty()
    }
    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }
    pub fn delayed(&self) -> bool {
        self.delayed
    }

    fn end(&self) -> usize {
        self.start + self.written.encode_utf16().count()
    }
    fn owns(&self, editor: &impl Editor, selection: Range<usize>) -> bool {
        editor
            .position()
            .is_some_and(|pos| self.owns_at(editor, &pos, selection))
    }
    fn owns_at(&self, editor: &impl Editor, pos: &Position, selection: Range<usize>) -> bool {
        let len = self.written.encode_utf16().count();
        pos.selection == selection
            && self.original_len.checked_add(len) == Some(pos.characters)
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
        let Some(pos) = editor.position() else {
            return false;
        };
        let end = self.end();
        // A renderer can briefly report both the CSS hint AND the new
        // text. Do not commit an insertion point inside that transient frame.
        if self.placeholder != Placeholder::Overlay && self.owns_at(editor, &pos, end..end) {
            self.placeholder = Placeholder::None;
            return true;
        }
        let len = end - self.start;
        if self.placeholder == Placeholder::None
            || len == 0
            || pos.selection != (len..len)
            || pos.characters != len
            // If the hint and the write have the same length, require
            // evidence that the overlay itself has actually disappeared.
            || (self.start == len && self.original_len == len && editor.generated_hint() != Some(false))
            || !editor.matches(0..len, &self.written)
        {
            return false;
        }
        self.start = 0;
        self.original_len = 0;
        self.placeholder = Placeholder::None;
        true
    }

    /// Wait without blocking the main run loop. A stale selection is never
    /// treated as permission to overwrite, and a write is never repeated.
    pub fn poll(&mut self, editor: &impl Editor) -> Result<(), &'static str> {
        self.poll_pending(editor, false)
    }

    /// While recognition is running, a slow renderer must not end capture.
    /// Keep the outstanding operation and wait for proof that it took effect.
    /// Final delivery and Esc still use the bounded check in `poll`.
    pub fn poll_streaming(&mut self, editor: &impl Editor) -> Result<(), &'static str> {
        self.poll_pending(editor, true)
    }

    fn poll_pending(&mut self, editor: &impl Editor, streaming: bool) -> Result<(), &'static str> {
        while let Some((pending, since)) = self.pending.take() {
            let was_delayed = std::mem::take(&mut self.delayed);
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
                    // A late run-loop turn can already see the correct
                    // result. Only time out an acknowledgement still missing.
                    if since.elapsed() >= ACK_TIMEOUT {
                        let operation = match pending {
                            Pending::Write => "write",
                            Pending::Selection { .. } => "selection",
                        };
                        if !streaming || self.cancelling {
                            tracing::debug!(operation, placeholder = ?self.placeholder, "editor acknowledgement timed out");
                            return Err(UNCONFIRMED);
                        }
                        if !was_delayed {
                            tracing::info!(
                                operation,
                                "editor acknowledgement delayed, continuing dictation"
                            );
                        }
                        self.delayed = true;
                    }
                    self.pending = Some((pending, since));
                    break;
                }
                Pending::Selection { .. } => return Err(MOVED),
                Pending::Write => return Err(UNCONFIRMED),
            }
        }
        Ok(())
    }

    /// End without applying a pending correction. If its selection has
    /// landed, collapse only our own range so typing won't overwrite it.
    pub fn preserve(mut self, editor: &impl Editor) -> bool {
        if !self.has_text() {
            return false;
        }
        if let Some((Pending::Selection { from, .. }, _)) = self.pending.take() {
            let end = self.end();
            if self.owns(editor, from..end) {
                editor.select(end..end);
                return true;
            }
        }
        self.confirmed(editor)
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
