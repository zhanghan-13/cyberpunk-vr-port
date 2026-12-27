//! A short, stereo-consistent hold on the *engine base* of a seated transition.
//! Inputs are MAIN's or the story camera's native fixed-point coordinates
//! before any HMD motion or eye separation.
//! Neither leaning in the room nor moving the headset can start or extend a hold.

type Position = [i32; 3];
const UNITS: f64 = 131_072.0;
const STALE_MS: u64 = 250;
const WATCH_MS: u64 = 1_500;
const MAX_HOLD_MS: u64 = 2_400;
const QUIET_MS: u64 = 220;

fn beyond(a: Position, b: Position, metres: f64) -> bool {
    let d = |i: usize| a[i] as f64 - b[i] as f64;
    d(0).powi(2) + d(1).powi(2) + d(2).powi(2) > (metres * UNITS).powi(2)
}

fn rise(a: Position, b: Position) -> f64 {
    (b[2] as f64 - a[2] as f64) / UNITS
}

#[derive(Clone, Copy)]
struct Hold {
    anchor: Position,
    since: u64,
    quiet_at: u64,
    reference: Position,
    leaving: bool,
}

#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Idle,
    Watching { since: u64, standing: Position },
    Holding(Hold),
    Seated(Position),
}

impl Phase {
    fn hold(self, now: u64, anchor: Position, leaving: bool) -> Self {
        // A cancel, quick reverse or flapping signal must not renew the timeout.
        if let Self::Holding(h) = self {
            return Self::Holding(Hold { leaving, ..h });
        }
        Self::Holding(Hold { anchor, since: now, quiet_at: now, reference: anchor, leaving })
    }
}

#[derive(Default)]
pub struct WorkspotCamera {
    signal: Option<(u64, bool)>,
    source: (usize, u64),
    main: Option<(u64, Position)>,
    examined: Position,
    frame: u64,
    frame_at: u64,
    decision: Option<Position>,
    workspot: bool,
    tier_four: bool,
    phase: Phase,
    story_head: Option<[f32; 3]>,
}

impl WorkspotCamera {
    /// None means that ownership was lost. Reacquiring it starts with a clean baseline.
    pub fn publish(&mut self, now: u64, workspot: Option<bool>) {
        if workspot.is_none() || self.signal.is_some_and(|(time, _)| now.saturating_sub(time) > STALE_MS) {
            *self = Self::default();
        }
        self.signal = workspot.map(|v| (now, v));
    }

    /// The two camera jobs can arrive in either order. Only MAIN supplies a
    /// native position. VRCAM-first uses the preceding MAIN sample, then the
    /// decision stays the same for all writes carrying this XR pose ID.
    pub fn sample(
        &mut self,
        now: u64,
        source: (usize, u64),
        frame: u64,
        tier_four: bool,
        main: Option<Position>,
    ) -> Option<Position> {
        self.story_head = None;
        self.observe(now, source, frame, tier_four, main)
    }

    /// The scene camera has no native positional tracking. Acquire a relative
    /// room-space origin *only* when a transition starts. Keep it while seated
    /// so finishing the animation does not also undo the player's lean.
    pub fn story(
        &mut self,
        now: u64,
        source: (usize, u64),
        frame: u64,
        tier_four: bool,
        base: Position,
        head: [f32; 3],
    ) -> Option<(Position, [f32; 3])> {
        let held = self.observe(now, source, frame, tier_four, Some(base));
        if !head.iter().all(|v| v.is_finite()) || (held.is_none() && !matches!(self.phase, Phase::Seated(_))) {
            self.story_head = None;
            return None;
        }
        if held.is_some() && self.story_head.is_none() {
            self.story_head = Some(head);
        }
        let origin = self.story_head?;
        let lean = std::array::from_fn(|i| head[i] - origin[i]);
        Some((held.unwrap_or(base), lean))
    }

    fn observe(&mut self, now: u64, source: (usize, u64), frame: u64, tier_four: bool, main: Option<Position>) -> Option<Position> {
        let (time, workspot) = self.signal?;
        if now.saturating_sub(time) > STALE_MS || source.0 == 0 || frame == 0 {
            *self = Self::default();
            return None;
        }
        let previous = self.main;
        if self.source != source
            || previous.is_none_or(|(at, _)| now.saturating_sub(at) > STALE_MS)
            || now.saturating_sub(self.frame_at) > STALE_MS
        {
            self.source = source;
            self.story_head = None;
            self.main = main.map(|p| (now, p));
            self.examined = main.unwrap_or_default();
            self.frame = frame;
            self.frame_at = now;
            self.workspot = workspot;
            self.tier_four = tier_four;
            self.phase = main.filter(|_| workspot).map_or(Phase::Idle, Phase::Seated);
            self.decision = None;
            return None;
        }
        let (_, last) = previous?;
        if let Some(p) = main {
            self.main = Some((now, p));
        }
        if frame != self.frame {
            self.frame = frame;
            self.frame_at = now;
            let p = main.unwrap_or(last);
            self.decision = self.advance(now, self.examined, p, workspot, tier_four);
            self.examined = p;
            self.workspot = workspot;
            self.tier_four = tier_four;
        }
        self.decision
    }

    fn advance(&mut self, now: u64, last: Position, p: Position, workspot: bool, tier_four: bool) -> Option<Position> {
        // A cut, fast travel or a new camera must pass through immediately.
        if beyond(last, p, 0.85) {
            self.phase = Phase::Idle;
            return None;
        }
        let entered = workspot && !self.workspot;
        let left = !workspot && (self.workspot || (self.tier_four && !tier_four));
        if entered && !matches!(self.phase, Phase::Seated(_) | Phase::Holding(Hold { leaving: false, .. })) {
            self.phase = self.phase.hold(now, last, false);
        } else if left && matches!(self.phase, Phase::Seated(_) | Phase::Holding(Hold { leaving: false, .. })) {
            self.phase = self.phase.hold(now, last, true);
        } else if tier_four && !self.tier_four && !workspot && matches!(self.phase, Phase::Idle) {
            // Some FPP story seats have no workspot event. Merely entering
            // a scene never moves the camera. Require a real, local descent.
            self.phase = Phase::Watching { since: now, standing: last };
        }
        match self.phase {
            Phase::Watching { since, standing } => {
                if !tier_four || now.saturating_sub(since) > WATCH_MS || beyond(standing, p, 1.8) {
                    self.phase = Phase::Idle;
                } else if rise(standing, p) <= -0.06 {
                    self.phase = self.phase.hold(now, last, false);
                }
            }
            Phase::Seated(seat) => {
                // The engine often reports "finished" at the END of getting
                // up. Detect a rise above idle head bob while it still owns V.
                if beyond(seat, p, 1.8) {
                    self.phase = Phase::Idle;
                } else if rise(seat, p) >= 0.055 {
                    self.phase = self.phase.hold(now, last, true);
                }
            }
            _ => {}
        }
        let Phase::Holding(mut h) = self.phase else { return None };
        if beyond(h.anchor, p, 2.75) {
            self.phase = Phase::Idle;
            return None;
        }
        if beyond(h.reference, p, 0.015) {
            h.reference = p;
            h.quiet_at = now;
        }
        let age = now.saturating_sub(h.since);
        let moved = beyond(h.anchor, p, 0.045);
        let ready = age >= 380 && moved && now.saturating_sub(h.quiet_at) >= QUIET_MS;
        if ready || age >= MAX_HOLD_MS || (!moved && age >= 900) {
            self.phase = if !h.leaving && (workspot || (tier_four && rise(h.anchor, p) < -0.09)) {
                Phase::Seated(p)
            } else {
                Phase::Idle
            };
            return None;
        }
        self.phase = Phase::Holding(h);
        Some(h.anchor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAND: Position = [-163_840_000, -129_761_280, 2_310_144];
    const SEAT: Position = [STAND[0] + 52_000, STAND[1], STAND[2] - 57_000];
    const PLAYER: (usize, u64) = (0x100000, 2);

    fn tick(s: &mut WorkspotCamera, now: u64, p: Position, inside: bool, tier: bool) -> Option<Position> {
        s.publish(now, Some(inside));
        s.sample(now, PLAYER, now + 1, tier, Some(p))
    }

    #[test]
    fn entry_and_exit_jump_once_when_settled() {
        let mut s = WorkspotCamera::default();
        assert_eq!(tick(&mut s, 0, STAND, false, false), None);
        for (now, p) in [(10, STAND), (160, SEAT), (330, SEAT)] {
            assert_eq!(tick(&mut s, now, p, true, false), Some(STAND));
        }
        assert_eq!(tick(&mut s, 400, SEAT, true, false), None);
        assert_eq!(tick(&mut s, 510, SEAT, false, false), Some(SEAT));
        assert_eq!(tick(&mut s, 660, STAND, false, false), Some(SEAT));
        assert_eq!(tick(&mut s, 900, STAND, false, false), None);
        assert_eq!(tick(&mut s, 990, SEAT, false, false), None);
    }

    #[test]
    fn rising_while_still_marked_seated_never_replays_on_exit_event() {
        let mut s = WorkspotCamera::default();
        assert_eq!(tick(&mut s, 10, SEAT, true, true), None);
        let mut rising = SEAT;
        rising[2] += 8_000;
        assert_eq!(tick(&mut s, 80, rising, true, true), Some(SEAT));
        assert_eq!(tick(&mut s, 190, STAND, true, true), Some(SEAT));
        assert_eq!(tick(&mut s, 400, STAND, true, true), Some(SEAT));
        assert_eq!(tick(&mut s, 500, STAND, true, true), None);
        assert_eq!(tick(&mut s, 560, STAND, false, false), None);
    }

    #[test]
    fn dialogue_tier_or_horizontal_motion_alone_do_not_trigger_and_watch_expires() {
        let mut s = WorkspotCamera::default();
        assert_eq!(tick(&mut s, 0, STAND, false, false), None);
        let mut p = STAND;
        for t in (100..=1800).step_by(100) {
            p[0] += 5_000;
            p[2] = STAND[2] + if t % 200 == 0 { 2_000 } else { -2_000 };
            assert_eq!(tick(&mut s, t, p, false, true), None);
        }
        assert_eq!(tick(&mut s, 1900, SEAT, false, true), None);
        assert_eq!(tick(&mut s, 2000, STAND, false, false), None);
    }

    #[test]
    fn unmarked_story_seat_requires_descent_and_can_stand_before_scene_ends() {
        let mut s = WorkspotCamera::default();
        assert_eq!(tick(&mut s, 0, STAND, false, false), None);
        assert_eq!(tick(&mut s, 30, STAND, false, true), None);
        let mut dipping = STAND;
        dipping[2] -= 8_000;
        assert_eq!(tick(&mut s, 100, dipping, false, true), Some(STAND));
        assert_eq!(tick(&mut s, 230, SEAT, false, true), Some(STAND));
        assert_eq!(tick(&mut s, 420, SEAT, false, true), Some(STAND));
        assert_eq!(tick(&mut s, 520, SEAT, false, true), None);
        assert_eq!(tick(&mut s, 640, STAND, false, true), Some(SEAT));
        assert_eq!(tick(&mut s, 800, STAND, false, false), Some(SEAT));
        assert_eq!(tick(&mut s, 1030, STAND, false, false), None);
    }

    #[test]
    fn both_eye_orders_share_one_decision_even_if_a_signal_changes_mid_frame() {
        for main_first in [true, false] {
            let mut s = WorkspotCamera::default();
            tick(&mut s, 0, STAND, false, false);
            for now in [10, 100, 210, 380, 430, 520] {
                s.publish(now, Some(true));
                let left = s.sample(now, PLAYER, now, false, main_first.then_some(SEAT));
                s.publish(now, Some(false));
                let right = s.sample(now, PLAYER, now, false, (!main_first).then_some(SEAT));
                assert_eq!(left, right);
                assert_eq!(left, (now < 390).then_some(STAND));
            }
        }
    }

    #[test]
    fn reset_recenter_new_player_lost_frames_and_camera_cuts_drop_the_anchor() {
        for case in 0..7 {
            let mut s = WorkspotCamera::default();
            tick(&mut s, 0, STAND, false, false);
            assert_eq!(tick(&mut s, 20, SEAT, true, true), Some(STAND));
            let mut cut = SEAT;
            cut[1] += 1_000_000;
            let seen = match case {
                0 => {
                    s.publish(25, None);
                    tick(&mut s, 30, SEAT, false, false)
                }
                1 => s.sample(30, (PLAYER.0, 3), 22, true, Some(SEAT)),
                2 => s.sample(30, (0x200000, PLAYER.1), 22, true, Some(SEAT)),
                3 => s.sample(300, PLAYER, 22, true, Some(SEAT)),
                4 => tick(&mut s, 30, cut, true, true),
                5 => s.sample(30, PLAYER, 0, true, Some(SEAT)),
                _ => {
                    s.publish(200, Some(true));
                    s.publish(300, Some(true));
                    s.sample(300, PLAYER, 21, true, Some(SEAT))
                }
            };
            assert_eq!(seen, None, "case {case}");
        }
    }

    #[test]
    fn moving_camera_cannot_hold_indefinitely() {
        let mut s = WorkspotCamera::default();
        tick(&mut s, 0, STAND, false, false);
        for i in 0..=30 {
            let mut p = SEAT;
            p[0] += i * 3_000;
            let t = 10 + i as u64 * 100;
            assert_eq!(tick(&mut s, t, p, true, false), (i < 24).then_some(STAND));
        }
    }

    #[test]
    fn story_gate_keeps_relative_tracking_before_and_after_the_seat_snap() {
        let mut s = WorkspotCamera::default();
        tick(&mut s, 0, STAND, false, false);
        let head = [0.25, -0.5, 0.125];
        let leaning = [0.375, -0.25, 0.0625];
        let lean = [0.125, 0.25, -0.0625];
        s.publish(10, Some(false));
        assert_eq!(s.story(10, PLAYER, 10, true, STAND, head), None);
        s.publish(20, Some(false));
        assert_eq!(s.story(20, PLAYER, 20, true, SEAT, head), Some((STAND, [0.; 3])));
        s.publish(190, Some(false));
        assert_eq!(s.story(190, PLAYER, 190, true, SEAT, leaning), Some((STAND, lean)));
        s.publish(420, Some(false));
        assert_eq!(s.story(420, PLAYER, 420, true, SEAT, leaning), Some((SEAT, lean)));
        s.publish(500, Some(false));
        assert_eq!(s.story(500, PLAYER, 500, true, STAND, head), Some((SEAT, [0.; 3])));
        s.publish(510, None);
        assert_eq!(s.story(510, PLAYER, 510, true, STAND, head), None);
    }

    #[test]
    fn neither_head_motion_nor_a_distant_scene_cut_can_activate_a_story_seat() {
        let mut s = WorkspotCamera::default();
        tick(&mut s, 0, STAND, false, false);
        for i in 1..=5 {
            let t = 100 * i;
            s.publish(t, Some(false));
            assert_eq!(s.story(t, PLAYER, t, true, STAND, [0., 0., -0.1 * i as f32]), None);
        }
        let mut cut = SEAT;
        cut[0] += 800_000;
        s.publish(600, Some(false));
        assert_eq!(s.story(600, PLAYER, 600, true, cut, [0.; 3]), None);
    }

    #[test]
    fn reversing_entry_cannot_renew_the_time_limit_or_jump_mid_animation() {
        let mut s = WorkspotCamera::default();
        tick(&mut s, 0, STAND, false, false);
        for i in 0..=24 {
            let mut p = SEAT;
            p[0] += i * 3_000;
            assert_eq!(tick(&mut s, 10 + i as u64 * 100, p, i % 2 == 0, true), (i < 24).then_some(STAND));
        }
    }
}
