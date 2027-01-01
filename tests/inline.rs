use std::{
    cell::{Cell, RefCell},
    ops::Range,
};
use tingkey::inline::{Draft, Editor, Position};

struct Field {
    value: RefCell<Vec<u16>>,
    selection: RefCell<Range<usize>>,
    writes: RefCell<Vec<String>>,
    reject: Cell<bool>,
    adjust: Cell<bool>,
}

impl Field {
    fn new(value: &str, offset: usize) -> Self {
        Self {
            value: RefCell::new(value.encode_utf16().collect()),
            selection: RefCell::new(offset..offset),
            writes: RefCell::default(),
            reject: Cell::default(),
            adjust: Cell::default(),
        }
    }
    fn text(&self) -> String {
        String::from_utf16(&self.value.borrow()).unwrap()
    }
}

impl Editor for Field {
    fn position(&self) -> Option<Position> {
        Some(Position {
            selection: self.selection.borrow().clone(),
            characters: self.value.borrow().len(),
        })
    }
    fn matches(&self, range: Range<usize>, expected: &str) -> bool {
        self.value
            .borrow()
            .get(range)
            .is_some_and(|v| v.iter().copied().eq(expected.encode_utf16()))
    }
    fn select(&self, mut range: Range<usize>) -> bool {
        if self.adjust.get() {
            range.start = 0
        }
        self.selection.replace(range);
        true
    }
    fn replace_selection(&self, expected: Range<usize>, text: &str) -> bool {
        assert_eq!(*self.selection.borrow(), expected);
        self.writes.borrow_mut().push(text.into());
        if self.reject.get() {
            return false;
        }
        let range = self.selection.borrow().clone();
        let end = range.start + text.encode_utf16().count();
        self.value.borrow_mut().splice(range, text.encode_utf16());
        self.select(end..end)
    }
}

#[test]
fn partial_append_revision_and_final_preserve_surrounding_text() {
    let field = Field::new("🎙甲乙", 3);
    let mut draft = Draft::begin(&field).unwrap();
    for s in [
        "我",
        "我买",
        "我买",
        "我卖",
        "我卖🎤",
        "我卖🎙️。",
        "我卖🎙️。",
    ] {
        draft.update(&field, s).unwrap();
        assert_eq!(field.text(), format!("🎙甲{s}乙"));
    }
    assert_eq!(*field.writes.borrow(), ["我", "买", "卖", "🎤", "🎙️。"]);
}

#[test]
fn shorter_hypothesis_and_escape_remove_only_owned_text() {
    let field = Field::new("前后", 1);
    let mut draft = Draft::begin(&field).unwrap();
    draft.update(&field, "今天下午三点半").unwrap();
    draft.update(&field, "今天下午").unwrap();
    assert_eq!(field.text(), "前今天下午后");
    draft.update(&field, "").unwrap();
    assert!(!draft.has_text());
    assert_eq!(field.text(), "前后");
    assert_eq!(*field.selection.borrow(), 1..1);
}

#[test]
fn existing_selection_does_not_start_live_input() {
    let field = Field::new("原文", 0);
    field.select(0..2);
    assert!(Draft::begin(&field).is_none());
    assert!(field.writes.borrow().is_empty());
}

#[test]
fn moving_the_caret_or_editing_the_same_number_of_characters_loses_ownership() {
    let field = Field::new("前后", 1);
    let mut draft = Draft::begin(&field).unwrap();
    field.select(0..0);
    assert!(draft.update(&field, "不应输入").is_err());
    field.select(1..1);
    draft.update(&field, "好").unwrap();
    field.select(1..1);
    assert!(draft.update(&field, "").is_err());
    field.select(2..2);
    field.value.borrow_mut()[1] = '改' as u16;
    assert!(draft.update(&field, "完成").is_err());
    assert!(draft.update(&field, "").is_err());
    assert_eq!(field.text(), "前改后");
}

#[test]
fn selection_rounding_never_overwrites_neighboring_content() {
    let field = Field::new("左右", 1);
    let mut draft = Draft::begin(&field).unwrap();
    draft.update(&field, "当中").unwrap();
    field.adjust.set(true);
    assert!(draft.update(&field, "中间").is_err());
    assert_eq!(field.text(), "左当中右");
}

#[test]
fn rejected_correction_does_not_leave_the_draft_selected() {
    let field = Field::new("甲乙", 1);
    let mut draft = Draft::begin(&field).unwrap();
    draft.update(&field, "再见").unwrap();
    field.reject.set(true);
    assert!(draft.update(&field, "再建").is_err());
    assert_eq!(*field.selection.borrow(), 3..3);
    assert_eq!(field.text(), "甲再见乙");
}

// A Chromium-like field posts its new state later, on another run loop turn.
struct Delayed {
    field: Field,
    change: RefCell<Option<Change>>,
    // Chromium can include generated CSS text and a trailing <br> in AX.
    empty_position: Option<(usize, usize)>,
}
enum Change {
    Select(Range<usize>),
    Text(Range<usize>, String),
}
impl Delayed {
    fn new(value: &str, offset: usize) -> Self {
        Self {
            field: Field::new(value, offset),
            change: RefCell::default(),
            empty_position: value.is_empty().then_some((0, 1)),
        }
    }
    fn flush(&self) {
        match self.change.take().expect("one pending operation") {
            Change::Select(range) => {
                self.field.select(range);
            }
            Change::Text(range, text) => {
                self.field.replace_selection(range, &text);
            }
        }
    }
    fn settle(&self, draft: &mut Draft) {
        // An edit can require a selection acknowledgement, then a write.
        for _ in 0..2 {
            if self.change.borrow().is_none() {
                break;
            }
            self.flush();
            draft.poll(self).unwrap();
        }
        assert!(!draft.waiting());
    }
}
impl Editor for Delayed {
    fn position(&self) -> Option<Position> {
        let mut p = self.field.position()?;
        if p.characters == 0
            && let Some((caret, count)) = self.empty_position
        {
            p.selection = caret..caret;
            p.characters = count;
        }
        Some(p)
    }
    fn matches(&self, range: Range<usize>, expected: &str) -> bool {
        self.field.matches(range, expected)
    }
    fn select(&self, range: Range<usize>) -> bool {
        assert!(self.change.replace(Some(Change::Select(range))).is_none());
        true
    }
    fn replace_selection(&self, expected: Range<usize>, text: &str) -> bool {
        assert_eq!(self.position().unwrap().selection, expected);
        let expected = self.field.position().unwrap().selection;
        assert!(
            self.change
                .replace(Some(Change::Text(expected, text.to_owned())))
                .is_none()
        );
        true
    }
    fn asynchronous(&self) -> bool {
        true
    }
    fn generated_hint(&self) -> Option<bool> {
        Some(
            self.empty_position.is_some_and(|(caret, _)| caret > 0)
                && self.field.value.borrow().is_empty(),
        )
    }
}

#[test]
fn generated_hint_disappears_on_first_write_and_returns_on_escape() {
    for geometry in [(9, 10), (9, 9), (3, 3)] {
        let mut e = Delayed::new("", 0);
        e.empty_position = Some(geometry);
        let mut d = Draft::begin(&e).unwrap();
        for text in ["听🎤", "听🎤测试", "听键测试。"] {
            d.update(&e, text).unwrap();
            e.settle(&mut d);
            assert_eq!(e.field.text(), text);
        }
        d.cancel(&e).unwrap();
        e.settle(&mut d);
        assert_eq!(e.field.text(), "");
        assert_eq!(*e.field.writes.borrow(), ["听🎤", "测试", "键测试。", ""]);
    }
}

#[test]
fn a_frame_containing_both_hint_and_write_is_not_a_stable_anchor() {
    let mut e = Delayed::new("", 0);
    e.empty_position = Some((2, 3));
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "听").unwrap();
    e.flush();
    // The renderer has inserted the text, but has not yet removed its
    // generated ::before and trailing line break from the AX snapshot.
    e.field.value.replace("提示听\n".encode_utf16().collect());
    e.field.select(3..3);
    d.poll(&e).unwrap();
    assert!(d.waiting());
    assert!(e.change.borrow().is_none());
    e.field.value.replace("听".encode_utf16().collect());
    e.field.select(1..1);
    d.poll(&e).unwrap();
    assert!(!d.waiting());
    d.update(&e, "听键").unwrap();
    e.settle(&mut d);
    assert_eq!(*e.field.writes.borrow(), ["听", "键"]);
}

#[test]
fn unchanged_existing_text_is_never_claimed_as_a_disappearing_hint() {
    let e = Delayed::new("重复", 2);
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "重复").unwrap();
    assert!(d.waiting());
    e.settle(&mut d);
    assert_eq!(e.field.text(), "重复重复");
    d.cancel(&e).unwrap();
    e.settle(&mut d);
    assert_eq!(e.field.text(), "重复");
}

#[test]
fn hint_removal_requires_exact_text_and_caret_and_does_not_retry() {
    for (replacement, caret) in [("手改", 2), ("听键", 1)] {
        let mut e = Delayed::new("", 0);
        e.empty_position = Some((9, 10));
        let mut d = Draft::begin(&e).unwrap();
        d.update(&e, "听键").unwrap();
        e.flush();
        e.field.value.replace(replacement.encode_utf16().collect());
        e.field.select(caret..caret);
        d.poll(&e).unwrap();
        assert!(d.waiting());
        d.cancel(&e).unwrap();
        assert!(e.change.borrow().is_none());
        assert_eq!(e.field.text(), replacement);
        assert_eq!(*e.field.writes.borrow(), ["听键"]);
    }
}

#[test]
fn only_the_first_write_can_displace_a_hint() {
    let e = Delayed::new("原文", 2);
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "听").unwrap();
    e.settle(&mut d);
    d.update(&e, "听键").unwrap();
    e.flush();
    // Another edit removed the original prefix. A new matching suffix
    // at offset zero does not give us ownership of this changed field.
    e.field.value.borrow_mut().drain(..2);
    e.field.select(2..2);
    d.poll(&e).unwrap();
    assert!(d.waiting());
    assert!(e.change.borrow().is_none());
}

#[test]
fn already_visible_write_is_confirmed_even_after_a_late_poll() {
    let e = Delayed::new("", 0);
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "已输入").unwrap();
    e.flush();
    std::thread::sleep(std::time::Duration::from_millis(810));
    d.poll(&e).unwrap();
    assert!(!d.waiting());
    assert_eq!(*e.field.writes.borrow(), ["已输入"]);
}

#[test]
fn deferred_renderer_waits_for_each_ack_without_repeating_keys() {
    let e = Delayed::new("", 0);
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "苹果").unwrap();
    assert!(d.waiting());
    for _ in 0..3 {
        d.poll(&e).unwrap()
    }
    e.flush();
    d.poll(&e).unwrap();
    assert!(!d.waiting());
    d.update(&e, "苹菓。").unwrap();
    assert!(d.waiting());
    d.poll(&e).unwrap();
    assert_eq!(e.field.text(), "苹果");
    e.flush(); // selection is visible
    d.poll(&e).unwrap();
    assert_eq!(e.field.text(), "苹果");
    e.flush(); // text is visible
    d.poll(&e).unwrap();
    d.update(&e, "苹菓。").unwrap();
    assert!(!d.waiting());
    assert_eq!(e.field.text(), "苹菓。");
    assert_eq!(*e.field.writes.borrow(), ["苹果", "菓。"]);
}

#[test]
fn escape_while_waiting_for_selection_never_applies_the_correction() {
    let e = Delayed::new("甲乙", 1);
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "下午三点").unwrap();
    e.flush();
    d.poll(&e).unwrap();
    d.update(&e, "下午四点").unwrap();
    d.cancel(&e).unwrap();
    for _ in 0..3 {
        e.flush();
        d.poll(&e).unwrap()
    }
    assert_eq!(e.field.text(), "甲乙");
    assert_eq!(*e.field.writes.borrow(), ["下午三点", ""]);
    assert!(!d.waiting());
}

#[test]
fn cancel_in_flight_insert_verifies_before_removal() {
    let e = Delayed::new("", 0);
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "还没到").unwrap();
    d.cancel(&e).unwrap();
    for _ in 0..3 {
        e.flush();
        d.poll(&e).unwrap()
    }
    assert_eq!(e.field.text(), "");
    assert_eq!(*e.field.writes.borrow(), ["还没到", ""]);
    assert!(!d.waiting());
}

#[test]
fn unacknowledged_change_times_out_without_reposting() {
    let e = Delayed::new("", 0);
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "第一次").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(810));
    d.poll_streaming(&e).unwrap();
    assert!(d.delayed() && d.waiting());
    assert!(d.poll(&e).is_err());
    assert!(!d.delayed() && !d.waiting());
    assert_eq!(e.field.text(), "");
    e.flush();
    assert_eq!(*e.field.writes.borrow(), ["第一次"]);
}

#[test]
fn stalled_renderer_can_confirm_first_words_while_recording_continues() {
    let mut e = Delayed::new("", 0);
    e.empty_position = Some((9, 10));
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "今天").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(810));
    for _ in 0..3 {
        d.poll_streaming(&e).unwrap();
        assert!(d.delayed() && d.waiting());
        assert!(e.field.writes.borrow().is_empty());
    }
    e.flush();
    d.poll_streaming(&e).unwrap();
    assert!(!d.delayed() && !d.waiting());
    d.update(&e, "今天下午开会。").unwrap();
    e.settle(&mut d);
    assert_eq!(e.field.text(), "今天下午开会。");
    assert_eq!(*e.field.writes.borrow(), ["今天", "下午开会。"]);
}

#[test]
fn late_selection_never_overwrites_a_manual_change_or_replays_a_cancelled_edit() {
    let e = Delayed::new("原文", 2);
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "开会").unwrap();
    e.settle(&mut d);
    d.update(&e, "开车").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(810));
    d.poll_streaming(&e).unwrap();
    assert!(d.delayed() && d.waiting());
    e.flush();
    e.field.value.replace("原文开门".encode_utf16().collect());
    d.poll_streaming(&e).unwrap();
    assert!(d.delayed());
    assert!(d.cancel(&e).is_err());
    assert!(e.change.borrow().is_none());
    assert_eq!(e.field.text(), "原文开门");
    assert_eq!(*e.field.writes.borrow(), ["开会"]);
}

#[test]
fn timeout_preserves_text_without_applying_a_pending_revision() {
    let e = Delayed::new("甲乙", 1);
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "下午三点").unwrap();
    e.settle(&mut d);
    d.update(&e, "下午四点").unwrap();
    e.flush();
    assert!(d.preserve(&e));
    e.flush();
    assert_eq!(e.field.text(), "甲下午三点乙");
    assert_eq!(*e.field.selection.borrow(), 5..5);
    assert_eq!(*e.field.writes.borrow(), ["下午三点"]);
}

#[test]
fn timeout_does_not_claim_missing_or_user_edited_text() {
    let e = Field::new("原文", 2);
    assert!(!Draft::begin(&e).unwrap().preserve(&e));
    let mut d = Draft::begin(&e).unwrap();
    d.update(&e, "草稿").unwrap();
    e.select(1..3);
    assert!(!d.preserve(&e));
    assert_eq!(*e.selection.borrow(), 1..3);
    assert_eq!(e.text(), "原文草稿");
}
