// The app's motion: one curve, and a mark that glides between items and can be turned mid-way.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::*;

pub const TAB: Duration = Duration::from_millis(180);
pub const VIEW: Duration = Duration::from_millis(160);
pub const MARK: Duration = Duration::from_millis(165);
pub const LIST: Duration = Duration::from_millis(135);
pub const ICON: Duration = Duration::from_millis(130);
pub const ARRIVE: Duration = Duration::from_millis(120);

// cubic-bezier(0.2, 0.8, 0.2, 1.0)
pub fn ease(t: f32) -> f32 {
    let curve = |a: f32, b: f32, s: f32| 3. * a * s * (1. - s).powi(2) + 3. * b * s * s * (1. - s) + s.powi(3);
    let (mut low, mut high) = (0f32, 1f32);
    for _ in 0..20 {
        let mid = (low + high) / 2.;
        if curve(0.2, 0.2, mid) < t { low = mid } else { high = mid }
    }
    curve(0.8, 1.0, (low + high) / 2.)
}

pub fn animation(length: Duration) -> Animation {
    Animation::new(length).with_easing(ease)
}

pub struct Glide {
    length: Duration,
    // Items as laid out this frame, by key.
    slots: RefCell<Vec<(usize, Bounds<Pixels>)>>,
    picked: Cell<Option<usize>>,
    shown: Cell<Option<Bounds<Pixels>>>,
    from: Cell<Bounds<Pixels>>,
    start: Cell<Option<Instant>>,
}

impl Glide {
    pub fn new(length: Duration) -> Rc<Self> {
        Rc::new(Self {
            length,
            slots: RefCell::default(),
            picked: Cell::default(),
            shown: Cell::default(),
            from: Cell::default(),
            start: Cell::default(),
        })
    }

    // Goes inside an item to measure it.
    pub fn slot(self: &Rc<Self>, key: usize) -> impl IntoElement {
        let this = self.clone();
        canvas(move |bounds, _, _| this.slots.borrow_mut().push((key, bounds)), |_, _, _, _| {})
            .absolute()
            .top_0()
            .left_0()
            .size_full()
    }

    // Goes first in the items' parent, so it paints under them.
    pub fn mark(
        self: &Rc<Self>,
        picked: Option<usize>,
        cx: &App,
        draw: impl Fn(Bounds<Pixels>, &mut Window) + 'static,
    ) -> impl IntoElement {
        let (this, still) = (self.clone(), cx.reduce_motion());
        let paint = move |_, _, window: &mut Window, _: &mut App| {
            let target = picked.and_then(|key| this.slots.borrow().iter().find(|(at, _)| *at == key).map(|(_, b)| *b));
            this.slots.borrow_mut().clear();
            let Some(target) = target else {
                this.picked.set(None);
                this.shown.set(None);
                return;
            };
            if this.picked.replace(picked) != picked {
                this.from.set(this.shown.get().unwrap_or(target));
                this.start.set((this.shown.get().is_some() && !still).then(Instant::now));
            }
            let done = this.start.get().map_or(1., |start| start.elapsed().as_secs_f32() / this.length.as_secs_f32());
            let now = if done < 1. {
                window.request_animation_frame();
                between(this.from.get(), target, ease(done))
            } else {
                target
            };
            this.shown.set(Some(now));
            draw(now, window);
        };
        canvas(|_, _, _| {}, paint).absolute().size_full()
    }
}

fn between(from: Bounds<Pixels>, to: Bounds<Pixels>, t: f32) -> Bounds<Pixels> {
    let mix = |a: Pixels, b: Pixels| a + (b - a) * t;
    Bounds::new(
        point(mix(from.origin.x, to.origin.x), mix(from.origin.y, to.origin.y)),
        size(mix(from.size.width, to.size.width), mix(from.size.height, to.size.height)),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn eases_out_fast_and_lands() {
        let ease = super::ease;
        assert!(ease(0.).abs() < 1e-3 && (ease(1.) - 1.).abs() < 1e-3);
        assert!(ease(0.25) > 0.6 && ease(0.5) > 0.9);
        assert!((0..10).all(|i| ease(i as f32 / 10.) <= ease((i + 1) as f32 / 10.)));
    }
}
