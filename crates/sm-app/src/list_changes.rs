use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui_kit::base::MotionReveal;
use gpui_kit::base::animation::ease_in_out_cubic;
use gpui_kit::*;
use sm_core::MessageSummary;

const SLIDE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    Stays,
    Arrives,
    Leaves,
}

// The open folder's last update, while rows animate.
pub struct Changes {
    pub folder: (usize, String),
    // Set on first draw so rows start from zero.
    started: Cell<Option<Instant>>,
    arrived: HashSet<String>,
    // Gone row -> next surviving row, so it closes in place.
    left: Vec<(MessageSummary, Option<String>)>,
    // Last drawn heights, for closing rows.
    heights: HashMap<String, Pixels>,
}

impl Changes {
    pub fn between(
        folder: (usize, String),
        old: &[MessageSummary],
        new: &[MessageSummary],
        heights: &HashMap<String, Pixels>,
    ) -> Option<Self> {
        let had: HashSet<&str> = old.iter().map(|message| message.id.as_str()).collect();
        let kept: HashSet<&str> = new.iter().map(|message| message.id.as_str()).collect();
        let arrived: HashSet<String> =
            new.iter().filter(|message| !had.contains(message.id.as_str())).map(|message| message.id.clone()).collect();
        let (mut left, mut next) = (Vec::new(), None);
        for message in old.iter().rev() {
            match kept.contains(message.id.as_str()) {
                true => next = Some(message.id.clone()),
                false => left.push((message.clone(), next.clone())),
            }
        }
        left.reverse();
        let changed = !arrived.is_empty() || !left.is_empty();
        changed.then(|| Self { folder, started: Cell::new(None), arrived, left, heights: heights.clone() })
    }

    // Eased progress; None when done.
    pub fn progress(&self, window: &Window) -> Option<f32> {
        let started = self.started.get().unwrap_or_else(Instant::now);
        self.started.set(Some(started));
        let done = started.elapsed().as_secs_f32() / SLIDE.as_secs_f32();
        (done < 1.).then(|| {
            window.request_animation_frame();
            ease_in_out_cubic(done)
        })
    }

    // New list with gone rows reinserted, and each row's motion.
    pub fn rows<'a>(&'a self, messages: &'a [MessageSummary]) -> Vec<(&'a MessageSummary, Motion)> {
        let gone_before = |id: Option<&str>| -> Vec<_> {
            self.left
                .iter()
                .filter(|(_, next)| next.as_deref() == id)
                .map(|(message, _)| (message, Motion::Leaves))
                .collect()
        };
        let mut rows = Vec::new();
        for message in messages {
            rows.extend(gone_before(Some(&message.id)));
            let motion = if self.arrived.contains(&message.id) { Motion::Arrives } else { Motion::Stays };
            rows.push((message, motion));
        }
        rows.extend(gone_before(None));
        rows
    }

    // Animates height and opacity.
    pub fn show(&self, key: String, motion: Motion, progress: f32, element: AnyElement) -> AnyElement {
        let shown = match motion {
            Motion::Stays => return element,
            Motion::Arrives => progress,
            Motion::Leaves => 1. - progress,
        };
        let faded = div().opacity(shown).child(element);
        match self.heights.get(&key).filter(|_| motion == Motion::Leaves) {
            // MotionReveal's first frame has no height.
            Some(height) => faded.h(*height * shown).overflow_hidden().into_any_element(),
            None => MotionReveal::new(SharedString::from(key), shown, faded.into_any_element()).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Changes, Motion};
    use sm_core::MessageSummary;

    fn list(ids: &[&str]) -> Vec<MessageSummary> {
        let summary = |id: &&str| MessageSummary {
            id: id.to_string(),
            from: String::new(),
            subject: String::new(),
            date: 0,
            preview: String::new(),
            unread: false,
            flagged: false,
            ..MessageSummary::default()
        };
        ids.iter().map(summary).collect()
    }

    #[test]
    fn puts_gone_rows_back_where_they_were_and_marks_the_new_ones() {
        let old = list(&["a", "b", "c", "d", "e"]);
        let new = list(&["n", "a", "c", "e"]);
        let changes = Changes::between((0, "INBOX".into()), &old, &new, &HashMap::new()).expect("changed");
        let rows: Vec<_> =
            changes.rows(&new).into_iter().map(|(message, motion)| (message.id.as_str(), motion)).collect();
        use Motion::*;
        assert_eq!(rows, [("n", Arrives), ("a", Stays), ("b", Leaves), ("c", Stays), ("d", Leaves), ("e", Stays)]);

        let shorter = list(&["a"]);
        let tail =
            Changes::between((0, "INBOX".into()), &list(&["a", "b", "c"]), &shorter, &HashMap::new()).expect("changed");
        let rows: Vec<_> =
            tail.rows(&shorter).into_iter().map(|(message, motion)| (message.id.as_str(), motion)).collect();
        assert_eq!(rows, [("a", Stays), ("b", Leaves), ("c", Leaves)]);

        assert!(Changes::between((0, "INBOX".into()), &old, &old, &HashMap::new()).is_none());
    }
}
