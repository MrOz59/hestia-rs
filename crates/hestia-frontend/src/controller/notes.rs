//! Messages at the bottom of the screen, one at a time: a toast or the
//! stream's banner waits for the one showing to finish instead of covering
//! it.

use std::collections::VecDeque;
use std::time::Duration;

use super::{Controller, Shared};

/// Messages kept waiting at most; the oldest waiting one goes first.
const MAX_WAITING: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    Toast,
    /// The stream's banner, for stream `generation` only.
    Banner {
        generation: u64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Note {
    pub(super) id: u64,
    pub(super) kind: Kind,
    pub(super) text: String,
    pub(super) shown_for: Duration,
}

#[derive(Default)]
pub(super) struct NoteQueue {
    next_id: u64,
    showing: Option<Note>,
    waiting: VecDeque<Note>,
}

impl NoteQueue {
    /// Adds a message; returns it when it can show right away.
    pub(super) fn push(&mut self, kind: Kind, text: String, shown_for: Duration) -> Option<Note> {
        // The same message again (a repeated error, say) isn't queued twice,
        // nor one that is already a line of a toast showing or waiting.
        let same = |n: &Note| n.kind == kind && (n.text == text || n.text.lines().any(|l| l == text));
        if self.showing.as_ref().is_some_and(same) || self.waiting.iter().any(same) {
            return None;
        }
        self.next_id += 1;
        let note = Note {
            id: self.next_id,
            kind,
            text,
            shown_for,
        };
        if self.showing.is_none() {
            self.showing = Some(note.clone());
            return Some(note);
        }
        if self.waiting.len() == MAX_WAITING {
            self.waiting.pop_front();
        }
        self.waiting.push_back(note);
        None
    }

    /// Message `id` has had its time; returns what to clear and what shows next.
    pub(super) fn done(&mut self, id: u64) -> Option<(Note, Option<Note>)> {
        if self.showing.as_ref().is_none_or(|n| n.id != id) {
            return None;
        }
        let finished = self.showing.take()?;
        self.showing = self.waiting.pop_front();
        Some((finished, self.showing.clone()))
    }
}

impl Controller {
    /// Queues a message; it shows once the one before it is gone.
    pub(super) fn note(self: &Shared, kind: Kind, text: String, shown_for: Duration) {
        let now = self.notes().push(kind, text, shown_for);
        if let Some(note) = now {
            self.show_note(note);
        }
    }

    fn show_note(self: &Shared, note: Note) {
        // A banner for a stream that has already ended is dropped.
        if let Kind::Banner { generation } = note.kind
            && !self.stream_is(generation)
        {
            return self.note_done(note.id);
        }
        let text = note.text.clone();
        match note.kind {
            Kind::Toast => self.ui(move |ui| ui.set_toast(text)),
            Kind::Banner { .. } => self.ui(move |ui| ui.set_stream_banner(text)),
        }
        let c = self.clone();
        let id = note.id;
        self.ui_after(note.shown_for, move |_| c.note_done(id));
    }

    fn note_done(self: &Shared, id: u64) {
        let Some((finished, next)) = self.notes().done(id) else {
            return;
        };
        match finished.kind {
            Kind::Toast => self.ui(|ui| ui.set_toast(String::new())),
            Kind::Banner { .. } => self.ui(|ui| ui.set_stream_banner(String::new())),
        }
        if let Some(next) = next {
            // A short gap, so the next one reads as a new message.
            let c = self.clone();
            self.ui_after(Duration::from_millis(250), move |_| c.show_note(next));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(4);

    #[test]
    fn messages_show_one_after_the_other() {
        let mut q = NoteQueue::default();
        let first = q.push(Kind::Toast, "one".into(), S).expect("shows now");
        assert!(q.push(Kind::Banner { generation: 1 }, "two".into(), S).is_none());
        assert!(q.push(Kind::Toast, "three".into(), S).is_none());
        let (done, next) = q.done(first.id).unwrap();
        assert_eq!(done.text, "one");
        let next = next.unwrap();
        assert_eq!(next.text, "two");
        let (_, next) = q.done(next.id).unwrap();
        let next = next.unwrap();
        assert_eq!(next.text, "three");
        assert_eq!(q.done(next.id).unwrap().1, None);
    }

    #[test]
    fn a_stale_timer_changes_nothing() {
        let mut q = NoteQueue::default();
        let first = q.push(Kind::Toast, "one".into(), S).unwrap();
        q.push(Kind::Toast, "two".into(), S);
        let (_, second) = q.done(first.id).unwrap();
        assert!(q.done(first.id).is_none());
        assert_eq!(second.unwrap().text, "two");
    }

    #[test]
    fn repeats_are_dropped_and_the_wait_is_bounded() {
        let mut q = NoteQueue::default();
        let first = q.push(Kind::Toast, "busy".into(), S).unwrap();
        assert!(q.push(Kind::Toast, "busy".into(), S).is_none());
        for i in 0..10 {
            q.push(Kind::Toast, format!("m{i}"), S);
        }
        assert_eq!(q.waiting.len(), MAX_WAITING);
        let (_, next) = q.done(first.id).unwrap();
        assert_eq!(next.unwrap().text, "m6");
    }

    #[test]
    fn a_line_already_in_the_toast_is_not_shown_again() {
        let mut q = NoteQueue::default();
        q.push(Kind::Toast, "HDR is 8-bit.\nReceiving HDR10.".into(), S)
            .unwrap();
        assert!(q.push(Kind::Toast, "Receiving HDR10.".into(), S).is_none());
        assert!(q.waiting.is_empty());
    }
}
