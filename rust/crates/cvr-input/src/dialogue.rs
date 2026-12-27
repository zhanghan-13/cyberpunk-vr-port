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
static CROUCH_UNTIL: AtomicU64 = AtomicU64::new(0);
static TAP_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Game thread permission, renewed only while the player is free to crouch.
pub fn publish_crouch(allowed: bool, now: u64) {
    CROUCH_UNTIL.store(if allowed { now + 200 } else { 0 }, Ordering::Release);
    if !allowed {
        TAP_UNTIL.store(0, Ordering::Release);
    }
}

pub fn crouch_allowed(now: u64) -> bool {
    now < CROUCH_UNTIL.load(Ordering::Acquire)
}

/// Match the short native R3 pulse used by the stick-down gesture. Separate
/// storage keeps this press out of the weapon's reload and melee click paths.
pub fn crouch_tap(now: u64) -> bool {
    now < TAP_UNTIL.load(Ordering::Acquire) && crouch_allowed(now)
}

pub fn signal_crouch(now: u64) {
    if crouch_allowed(now) {
        TAP_UNTIL.store(now + 90, Ordering::Release);
    }
}

/// A normal mounted scene may take the vanilla UI path. Preserve native X
/// interactions and dialogue pulses without reintroducing ExitVehicle on B.
pub fn scene_buttons(buttons: u16, dialogue_pad: u16, protect_exit: bool) -> u16 {
    (if protect_exit { buttons & !B } else { buttons }) | dialogue_pad
}

#[derive(Default)]
pub struct StickClicks {
    ready: bool,
    pending: Option<(u64, u64)>,
    together_since: Option<u64>,
    pair: bool,
    right: bool,
    tapped_at: Option<u64>,
    last: u64,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Clicks {
    pub pair: bool,
    pub right: bool,
    pub settings: bool,
    pub crouch: bool,
}

impl StickClicks {
    /// Physical buttons, before the overlay, D-pad and grip chords. A hold
    /// belongs to the segment in which the first stick went down. A single
    /// R3 tap is decided on release, so L3 joining it can never also crouch.
    pub fn sample(
        &mut self,
        now: u64,
        down: [bool; 2],
        live: bool,
        scene: Option<u64>,
        can_crouch: bool,
    ) -> Clicks {
        let [left, right] = down;
        let current = live && now.saturating_sub(self.last) <= 180;
        self.last = now;
        if !current {
            self.ready = false;
            self.tapped_at = None;
            self.pending = None;
            self.together_since = None;
        }
        if self.ready && (left || right) {
            self.ready = false;
            self.pending = scene.map(|id| (id, now));
            if right && !left && can_crouch {
                self.right = true;
                self.tapped_at = Some(now);
            }
        }
        if !can_crouch || left {
            self.tapped_at = None;
        }
        // Both clicks are only for the menu. Leave L3 + stick direction
        // alone, and never dispatch an action on a short pair release.
        self.pending = self.pending.filter(|&(id, start)| {
            scene == Some(id) && (self.pair || now.saturating_sub(start) <= 300)
        });
        if left && right && scene.is_some() && !self.pair {
            self.pair = true;
            self.together_since = self.pending.map(|_| now);
        }
        let mut out = Clicks::default();
        if let Some(start) = self.together_since {
            if self.pending.is_none() || !left || !right {
                self.together_since = None;
                self.pending = None;
            } else if now.saturating_sub(start) >= 500 {
                self.together_since = None;
                self.pending = None;
                out.settings = true;
            }
        }
        if !left && !right {
            out.crouch = can_crouch
                && self
                    .tapped_at
                    .is_some_and(|at| now.saturating_sub(at) <= 400);
            self.ready = live;
            self.pair = false;
            self.right = false;
            self.tapped_at = None;
            self.pending = None;
        }
        out.pair = self.pair;
        out.right = self.right;
        out
    }
}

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
    forwarding: u16,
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
            // Pass the original D-pad left chord through dialogue.pad, after
            // the vehicle radio remap. Hold it back until release if the
            // prompt goes away, just like B when it could become Exit.
            Context::Skip => B | LEFT,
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
            self.forwarding = 0;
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
            self.forwarding &= buttons;
            self.forwarding |= buttons & !self.was_down & (B | LEFT);
            if self.forwarding != 0 {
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
    fn mounted_scene_suppresses_only_exit_and_preserves_native_dialogue() {
        let y = 0x8000;
        assert_eq!(scene_buttons(B, 0, true), 0);
        assert_eq!(scene_buttons(A | X | B | y, LEFT, true), A | X | y | LEFT);
        assert_eq!(scene_buttons(B, X, true), X);
        assert_eq!(scene_buttons(B, DOWN, false), B | DOWN);
    }

    #[test]
    fn adding_a_second_stick_to_an_old_dpad_press_cannot_open_settings() {
        for first in [[true, false], [false, true]] {
            let mut s = StickClicks::default();
            let mut press = |t, buttons| s.sample(t, buttons, true, Some(11), true);
            press(0, [false; 2]);
            press(10, first);
            press(160, first);
            press(310, first);
            for t in [311, 460, 610, 760, 911] {
                let both = press(t, [true; 2]);
                assert!(both.pair && !both.settings && !both.crouch);
            }
            assert_eq!(press(930, [false; 2]), Clicks::default());
        }
    }

    #[test]
    fn crouch_is_one_release_tap_only_in_uninterrupted_free_movement() {
        let mut s = StickClicks::default();
        let mut step = |now, right, free| s.sample(now, [false, right], true, None, free);
        assert!(!step(0, true, true).right); // held on entry
        assert!(!step(10, false, true).crouch);
        assert!(step(20, true, true).right);
        assert!(step(115, false, true).crouch);
        assert!(!step(116, false, true).crouch);
        assert!(!step(120, true, false).right); // grip or scanner already owns it
        assert!(!step(135, false, true).crouch);
        assert!(step(155, true, true).right);
        assert!(step(185, true, false).right); // a menu opened while held
        assert!(!step(220, false, true).crouch);
        for now in [250, 400, 550, 685] {
            assert!(step(now, true, true).right);
        }
        assert!(!step(690, false, true).crouch);
        step(710, true, true);
        assert!(!step(1000, false, true).crouch); // stalled input
    }

    #[test]
    fn a_dpad_modifier_alone_never_claims_the_pair() {
        let mut s = StickClicks::default();
        for t in [0, 10, 140, 280, 420, 560, 700] {
            let clicks = s.sample(t, [t != 0, false], true, Some(5), true);
            assert_eq!(clicks, Clicks::default());
        }
        assert_eq!(
            s.sample(710, [false; 2], true, Some(5), true),
            Clicks::default()
        );
    }

    #[test]
    fn both_sticks_still_open_the_normal_menu_without_crouching() {
        let mut s = StickClicks::default();
        s.sample(0, [false; 2], true, None, true);
        s.sample(10, [false, true], true, None, true);
        let both = s.sample(30, [true; 2], true, None, true);
        assert!(!both.pair && !both.settings);
        assert!(!s.sample(40, [false, true], false, None, false).crouch);
        assert!(!s.sample(50, [false; 2], true, None, true).crouch);
    }

    #[test]
    fn short_pair_is_inert_in_either_order_and_cannot_crouch() {
        for first in [[true, false], [false, true], [true, true]] {
            for release in [[false, true], [true, false], [false, false]] {
                let mut s = StickClicks::default();
                let mut step = |t, down| s.sample(t, down, true, Some(9), true);
                step(0, [false; 2]);
                step(10, first);
                for t in [40, 150, 300, 450] {
                    let out = step(t, [true; 2]);
                    assert!(out.pair && !out.settings && !out.crouch);
                }
                let out = step(539, release);
                assert!(!out.settings && !out.crouch);
                assert_eq!(step(560, [false; 2]), Clicks::default());
            }
        }
    }

    #[test]
    fn dpad_left_skips_a_line_without_leaking_to_radio_or_blocking_right() {
        const RIGHT: u16 = 8;
        let mut s = State::default();
        let mut step = |cx, buttons| {
            let out = s.sample(cx, buttons, [0.; 2], 0);
            (buttons & !out.mask, out.pad)
        };
        assert_eq!(step(Skip, LEFT), (0, 0)); // held on entry
        assert_eq!(step(Skip, 0), (0, 0));
        assert_eq!(step(Skip, LEFT), (0, LEFT));
        assert_eq!(step(Skip, LEFT), (0, LEFT));
        assert_eq!(step(Choices(1), LEFT), (0, 0));
        assert_eq!(step(Idle, LEFT), (0, 0));
        assert_eq!(step(Idle, 0), (0, 0));
        assert_eq!(step(Idle, LEFT), (LEFT, 0)); // normal radio
        assert_eq!(step(Skip, RIGHT), (RIGHT, 0));
    }

    #[test]
    fn hold_in_a_scene_opens_settings_once_without_skipping_or_crouching() {
        let mut s = StickClicks::default();
        let mut step = |t, down| s.sample(t, [down; 2], true, Some(4), true);
        step(0, false);
        for t in [10, 110, 210, 310, 410, 509, 510, 610] {
            let out = step(t, true);
            assert_eq!(out.settings, t == 510);
            assert!(out.pair && !out.crouch);
        }
        assert_eq!(step(640, false), Clicks::default());
    }

    #[test]
    fn a_scene_change_or_lost_focus_cancels_settings_until_release() {
        for (live, token) in [(false, 1), (true, 2)] {
            let mut s = StickClicks::default();
            s.sample(0, [false; 2], true, Some(1), false);
            s.sample(10, [true; 2], true, Some(1), false);
            s.sample(140, [true; 2], live, Some(token), false);
            for t in [250, 350, 450, 550] {
                assert!(!s.sample(t, [true; 2], true, Some(1), false).settings);
            }
            assert_eq!(
                s.sample(560, [false; 2], true, Some(1), false),
                Clicks::default()
            );
        }
    }

    #[test]
    fn crouch_permission_and_press_expire_separately() {
        publish_crouch(true, 200);
        signal_crouch(220);
        assert!(crouch_tap(309));
        assert!(!crouch_tap(310));
        signal_crouch(390);
        assert!(!crouch_tap(400));
        publish_crouch(false, 410);
        publish_crouch(true, 420);
        assert!(!crouch_tap(421));
        publish_crouch(false, 430);
    }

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
