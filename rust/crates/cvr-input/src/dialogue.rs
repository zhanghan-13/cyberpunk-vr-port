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
    skip_allowed: bool,
    pair: bool,
    right: bool,
    tapped_at: Option<u64>,
    last: u64,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Clicks {
    pub pair: bool,
    pub right: bool,
    pub request: Option<u64>,
    pub settings: bool,
    pub crouch: bool,
}

impl StickClicks {
    /// Physical buttons, before the overlay, D-pad and grip chords. A request
    /// belongs to the segment in which the first stick went down. A single
    /// R3 tap is decided on release, so L3 joining it can never also crouch.
    pub fn sample(
        &mut self,
        now: u64,
        down: [bool; 2],
        live: bool,
        scene: Option<u64>,
        allow_skip: bool,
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
            self.skip_allowed = allow_skip;
            if right && !left && can_crouch {
                self.right = true;
                self.tapped_at = Some(now);
            }
        }
        if !can_crouch || left {
            self.tapped_at = None;
        }
        // The same gesture cannot skip and open settings. Wait for the
        // first release before sending a short press to the game thread.
        self.skip_allowed &= allow_skip;
        self.pending = self.pending.filter(|&(id, start)| {
            scene == Some(id) && (self.pair || now.saturating_sub(start) <= 300)
        });
        if left && right && scene.is_some() && !self.pair {
            self.pair = true;
            self.together_since = self.pending.map(|_| now);
        }
        let mut out = Clicks::default();
        if let Some(start) = self.together_since {
            if self.pending.is_none() {
                self.together_since = None;
            } else if now.saturating_sub(start) >= 500 {
                self.together_since = None;
                self.pending = None;
                out.settings = true;
            } else if !left || !right {
                self.together_since = None;
                out.request = self.pending.take().filter(|_| self.skip_allowed).map(|(id, _)| id);
            }
        }
        if !left && !right {
            out.crouch = can_crouch && self.tapped_at.is_some_and(|at| now.saturating_sub(at) <= 400);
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
    fn mounted_scene_suppresses_only_exit_and_preserves_native_dialogue() {
        let y = 0x8000;
        assert_eq!(scene_buttons(B, 0, true), 0);
        assert_eq!(scene_buttons(A | X | B | y, LEFT, true), A | X | y | LEFT);
        assert_eq!(scene_buttons(B, X, true), X);
        assert_eq!(scene_buttons(B, DOWN, false), B | DOWN);
    }

    #[test]
    fn one_long_held_stick_is_not_a_skip_chord() {
        for first in [[true, false], [false, true]] {
            for (delay, expected) in [(300, Some(11)), (301, None)] {
                let mut s = StickClicks::default();
                let mut press = |t, buttons| s.sample(t, buttons, true, Some(11), true, true);
                press(0, [false; 2]);
                press(10, first);
                press(160, first);
                let both = press(10 + delay, [true; 2]);
                assert!(both.request.is_none());
                assert!(both.pair);
                let release = press(325, [false; 2]);
                assert_eq!(release.request, expected);
                assert!(!release.crouch);
            }
        }
    }

    #[test]
    fn crouch_is_one_release_tap_only_in_uninterrupted_free_movement() {
        let mut s = StickClicks::default();
        let mut step = |now, right, free| s.sample(now, [false, right], true, None, false, free);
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
    fn playable_quest_tier_allows_a_solo_crouch_but_a_pair_only_skips() {
        let mut s = StickClicks::default();
        let mut step = |t, buttons| s.sample(t, buttons, true, Some(11), true, true);
        step(0, [false; 2]);
        assert!(step(10, [false, true]).right);
        assert!(step(75, [false; 2]).crouch);
        step(150, [false, true]);
        assert!(step(165, [true; 2]).request.is_none());
        let release = step(200, [false; 2]);
        assert_eq!(release.request, Some(11));
        assert!(!release.crouch);
    }

    #[test]
    fn both_sticks_still_open_the_normal_menu_without_crouching() {
        let mut s = StickClicks::default();
        s.sample(0, [false; 2], true, None, false, true);
        s.sample(10, [false, true], true, None, false, true);
        let both = s.sample(30, [true; 2], true, None, false, true);
        assert!(!both.pair && both.request.is_none());
        assert!(
            !s.sample(40, [false, true], false, None, false, false)
                .crouch
        );
        assert!(!s.sample(50, [false; 2], true, None, false, true).crouch);
    }

    #[test]
    fn pair_requests_once_in_a_permitted_segment_and_owns_both_releases() {
        for first in [[true, false], [false, true], [true, true]] {
            let mut s = StickClicks::default();
            s.sample(0, [false; 2], true, Some(9), true, false);
            let a = s.sample(10, first, true, Some(9), true, false);
            let b = s.sample(40, [true; 2], true, Some(9), true, false);
            assert!(a.request.is_none() && b.request.is_none());
            let first_release = s.sample(55, [false, true], true, Some(9), true, false);
            assert_eq!(first_release.request, Some(9));
            assert!(b.pair);
            for buttons in [[true, true], [false, true], [true, true], [true, false]] {
                let out = s.sample(60, buttons, true, Some(10), true, false);
                assert!(out.pair && out.request.is_none() && !out.crouch);
            }
            assert_eq!(
                s.sample(70, [false; 2], true, None, false, true),
                Clicks::default()
            );
        }
    }

    #[test]
    fn a_pair_cannot_outlive_a_choice_or_tracking_change() {
        for (first, live, permitted) in [(1, true, false), (2, true, true), (1, false, true)] {
            let mut s = StickClicks::default();
            s.sample(0, [false; 2], true, Some(first), true, false);
            s.sample(10, [true, false], live, Some(first), permitted, false);
            let out = s.sample(45, [true; 2], true, Some(1), true, false);
            assert!(out.pair && out.request.is_none());
            assert!(s.sample(80, [false; 2], true, Some(1), true, false).request.is_none());
        }
    }

    #[test]
    fn hold_in_a_scene_opens_settings_once_without_skipping_or_crouching() {
        for can_skip in [true, false] {
            let mut s = StickClicks::default();
            let mut step = |t, down| s.sample(t, [down; 2], true, Some(4), can_skip, true);
            step(0, false);
            for t in [10, 110, 210, 310, 410, 509, 510, 610] {
                let out = step(t, true);
                assert_eq!(out.settings, t == 510);
                assert!(out.pair && out.request.is_none() && !out.crouch);
            }
            assert_eq!(step(640, false), Clicks::default());
        }
    }

    #[test]
    fn release_during_a_scene_change_or_lost_focus_does_nothing() {
        for (live, token, can_skip) in [(false, 1, true), (true, 2, true), (true, 1, false)] {
            let mut s = StickClicks::default();
            s.sample(0, [false; 2], true, Some(1), true, false);
            s.sample(10, [true; 2], true, Some(1), true, false);
            let out = s.sample(140, [false; 2], live, Some(token), can_skip, false);
            assert_eq!(out, Clicks::default());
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
