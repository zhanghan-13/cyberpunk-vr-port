//! Temporary pad bindings while the game offers dialogue choices or fast-forward.
//! Only the game thread reads the choice list. XInput gets a short-lived snapshot.
use core::sync::atomic::{AtomicU64, Ordering};

const A: u16 = 0x1000;
const B: u16 = 0x2000;
const X: u16 = 0x4000;
const UP: u16 = 1;
const DOWN: u16 = 2;
const LEFT: u16 = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Context {
    #[default]
    Idle,
    Choices(u32),
    Skip,
}

/// ActiveChoiceHubID can still be -1 before the first focus move. Only route
/// a visible list with items, and never guess between several unfocused lists.
/// Rows are (hub ID, EVisualizerActivityState, choice count).
pub fn for_hubs(
    active: i32,
    rows: impl Iterator<Item = Option<(i32, i32, usize)>>,
    fallback: Context,
) -> Option<Context> {
    let mut visible = 0;
    let mut focused = 0;
    let mut selected = None;
    for row in rows {
        let (id, state, count) = row?;
        if count == 0 || !matches!(state, 1..=3) {
            continue;
        }
        let id = u32::try_from(id).ok()?;
        visible += 1;
        if Some(id) == u32::try_from(active).ok() {
            return Some(Context::Choices(id));
        }
        if state == 3 {
            focused += 1;
        }
        if visible == 1 || state == 3 {
            selected = Some(Context::Choices(id));
        }
    }
    match (visible, focused) {
        (0, _) => Some(fallback),
        (1, _) | (_, 1) => selected,
        _ => None,
    }
}

static CURRENT: AtomicU64 = AtomicU64::new(0);

pub fn publish(context: Context, now: u64) {
    let key = match context {
        Context::Idle => 0,
        Context::Choices(id) if id <= i32::MAX as u32 => id + 1,
        Context::Choices(_) => 0,
        Context::Skip => u32::MAX,
    };
    CURRENT.store((now << 32) | u64::from(key), Ordering::Release);
}

pub fn current(now: u64) -> Context {
    let stamp = CURRENT.load(Ordering::Acquire);
    match stamp as u32 {
        _ if (now as u32).wrapping_sub((stamp >> 32) as u32) >= 200 => Context::Idle,
        0 => Context::Idle,
        u32::MAX => Context::Skip,
        key => Context::Choices(key - 1),
    }
}

#[derive(Default)]
pub struct State {
    context: Context,
    swallowed: u16,
    was_down: u16,
    held_stick: bool,
    direction: u16,
    confirm_until: u64,
    forwarding: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub mask: u16,
    pub pad: u16,
    pub stick: bool,
}

impl State {
    /// Logical VR controls after handedness, before gameplay generates synthetic presses.
    pub fn sample(&mut self, context: Context, buttons: u16, stick: [f32; 2], now: u64) -> Output {
        let choices = matches!(context, Context::Choices(_));
        let mask = match context {
            Context::Idle => 0,
            Context::Choices(_) => A | X | B,
            Context::Skip => B,
        };
        // Changing hubs, entering the menu or losing permission cancels every synthetic
        // press. Inputs already held on entry are never interpreted as new choices.
        let [x, y] = stick;
        let centered = x.abs() < 0.25 && y.abs() < 0.25;
        if self.context != context {
            // Even a partial push below the scroll threshold could start a teleport.
            self.held_stick |=
                (choices || matches!(self.context, Context::Choices(_))) && !centered;
            self.context = context;
            self.direction = 0;
            self.confirm_until = 0;
            self.forwarding = false;
            self.was_down = buttons;
        }
        self.swallowed = (self.swallowed | mask) & buttons;
        let mut out = Output {
            mask: mask | self.swallowed,
            stick: choices || self.held_stick,
            pad: 0,
        };
        if centered {
            self.held_stick = false;
            self.direction = 0;
        }
        if choices {
            if !self.held_stick && y.abs() > 0.60 && y.abs() > x.abs() {
                self.direction = if y > 0.0 { UP } else { DOWN };
                self.held_stick = true;
            }
            // One scroll per push. A held button can't also trigger Choice1_Hold.
            if buttons & (A | X) != 0 && self.was_down & (A | X) == 0 && centered {
                self.confirm_until = now + 90;
            }
            if buttons & (A | X) == 0 || !centered {
                self.confirm_until = 0;
            }
            out.pad = if now < self.confirm_until {
                X
            } else {
                self.direction
            };
        } else if context == Context::Skip {
            if buttons & B == 0 {
                self.forwarding = false;
            } else if self.was_down & B == 0 {
                self.forwarding = true;
            }
            if self.forwarding {
                out.pad = LEFT;
            }
        }
        self.was_down = buttons;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{Context::*, *};

    #[test]
    fn first_focus_works_with_one_list_but_ambiguous_dialogues_do_not_skip_or_choose() {
        let resolve =
            |id, rows: &[(i32, i32, usize)]| for_hubs(id, rows.iter().copied().map(Some), Skip);
        assert_eq!(resolve(-1, &[(4, 1, 2)]), Some(Choices(4)));
        assert_eq!(
            resolve(-1, &[(4, 2, 1), (5, 0, 3), (6, 3, 0)]),
            Some(Choices(4))
        );
        assert_eq!(resolve(-1, &[(4, 2, 1), (5, 1, 2)]), None);
        assert_eq!(resolve(-1, &[(4, 3, 1), (5, 3, 2)]), None);
        assert_eq!(resolve(-1, &[(4, 1, 1), (5, 3, 2)]), Some(Choices(5)));
        assert_eq!(resolve(4, &[(4, 2, 1), (5, 1, 2)]), Some(Choices(4)));
        assert_eq!(resolve(4, &[(4, 0, 1), (5, 1, 0)]), Some(Skip));
    }

    #[test]
    fn held_inputs_never_select_the_first_or_next_line() {
        let mut s = State::default();
        let stick = [0., 0.95];
        for context in [Idle, Choices(1), Choices(2)] {
            assert_eq!(s.sample(context, A, stick, 10).pad, 0);
        }
        s.sample(Choices(2), 0, [0.; 2], 20);
        assert_eq!(s.sample(Choices(2), A, [0.; 2], 30).pad, X);
        assert_eq!(s.sample(Choices(2), A, [0.; 2], 125).pad, 0);
        assert_eq!(s.sample(Choices(3), A, [0.; 2], 130).pad, 0);
        let leaving = s.sample(Idle, A, [0.; 2], 140);
        assert_eq!((leaving.pad, leaving.mask), (0, A));
        assert_eq!(s.sample(Idle, 0, [0.; 2], 150), Output::default());
    }

    #[test]
    fn vertical_navigation_requires_center_and_never_confirms_in_motion() {
        let mut s = State::default();
        let mut step = |buttons, y| s.sample(Choices(3), buttons, [0., y], 100).pad;
        assert_eq!(step(0, 0.), 0);
        assert_eq!(step(X, 0.9), UP);
        assert_eq!(step(X, -0.9), UP);
        assert_eq!(step(X, 0.), 0);
        assert_eq!(step(0, -0.9), DOWN);
        assert_eq!(step(0, 0.), 0);
        assert_eq!(step(X, 0.), X);
        assert_eq!(step(0, 0.9), UP);
        assert!(s.sample(Idle, 0, [0., 1.], 110).stick);
        s.sample(Idle, 0, [0.; 2], 120);
        assert_eq!(s.sample(Idle, A | X | B, [0., 1.], 130), Output::default());
    }

    #[test]
    fn skip_follows_the_press_and_cannot_leak_into_a_reply_or_crouch() {
        let mut s = State::default();
        let mut step = |context, buttons, now| s.sample(context, buttons, [0.; 2], now);
        assert_eq!(step(Skip, B, 1).pad, 0);
        step(Skip, 0, 10);
        assert_eq!(step(Skip, B, 15).pad, LEFT);
        assert_eq!(step(Skip, B, 500).pad, LEFT);
        assert_eq!(step(Choices(1), B, 501).pad, 0);
        assert_eq!(step(Idle, B, 502).mask, B);
        assert_eq!(step(Idle, 0, 510), Output::default());
        assert_eq!(step(Idle, B, 520), Output::default());
    }

    #[test]
    fn partial_push_on_exit_needs_a_centered_sample_before_movement() {
        let mut s = State::default();
        s.sample(Choices(0), 0, [0.; 2], 0);
        s.sample(Choices(0), 0, [0.1, 0.4], 20);
        assert!(s.sample(Skip, 0, [0.1, 0.4], 30).stick);
        assert!(s.sample(Idle, 0, [0., 0.8], 40).stick);
        s.sample(Idle, 0, [0.; 2], 50);
        assert!(!s.sample(Idle, 0, [0., 0.8], 60).stick);
    }

    #[test]
    fn expired_or_invalid_hubs_do_not_capture_controls() {
        let now = u64::from(u32::MAX);
        publish(Choices(0), now);
        assert_eq!(current(now + 199), Choices(0));
        assert_eq!(current(now + 200), Idle);
        publish(Choices(u32::MAX), now);
        assert_eq!(current(now), Idle);
        publish(Skip, now);
        assert_eq!(current(now + 50), Skip);
        publish(Idle, now);
        assert_eq!(current(now), Idle);
    }
}
