//! A short, stereo-consistent hold on the *engine base* of a seated transition.
//! Inputs are MAIN's or the story camera's native fixed-point coordinates
//! before any HMD motion or eye separation.
//! Neither leaning in the room nor moving the headset can start or extend a hold.

type Position = [i32; 3];
const UNITS: f64 = 131_072.0;
const STALE_MS: u64 = 250;
const WATCH_MS: u64 = 1_500;
const MAX_HOLD_MS: u64 = 2_400;
// A car can take four seconds to cross the cabin. Keep the longer
// window only while we have an actual stationary vehicle to follow.
const BOARDING_MS: u64 = 4_600;
const QUIET_MS: u64 = 220;
// A handoff during boarding, a rolling stop or a drive-by is not an exit.
const PARKED_MS: u64 = 400;

/// Vehicle facts from the game thread. The car's own position (not V's
/// moving body) lets a departure cancel a hold before a camera settles.
#[derive(Clone, Copy, Debug)]
pub struct Mount {
    pub transition: bool,
    pub vehicle: Option<(usize, [f32; 3])>,
}

/// A physical XR position in room axes (right, forward, up) and the
/// corresponding world-space delta including all calibration offsets.
#[derive(Clone, Copy)]
pub struct Tracking {
    pub room: [f32; 3],
    pub yaw: f32,
    pub delta: Position,
}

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
    Boarding { hold: Hold, vehicle: Option<(usize, [f32; 3])> },
    Riding { still_at: u64, reference: Position },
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
    mount: Option<Mount>,
    last_mount: Option<u64>,
    at_door: Option<Tracking>,
    before_turn: Option<(u64, [f32; 4])>,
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
        self.publish_context(now, workspot, None);
    }

    pub fn publish_context(&mut self, now: u64, workspot: Option<bool>, mount: Option<Mount>) {
        if workspot.is_none() || self.signal.is_some_and(|(time, _)| now.saturating_sub(time) > STALE_MS) {
            *self = Self::default();
        }
        self.signal = workspot.map(|v| (now, v));
        self.mount = mount.filter(|_| workspot.is_some());
    }

    pub fn boarding(&self) -> bool {
        matches!(self.phase, Phase::Boarding { .. })
    }

    // Use the engine base, not the tracked eye, to recognise a stopped
    // vehicle. A transition from a moving car must keep live tracking.
    fn exit_signal(&self) -> bool {
        self.mount.map_or_else(|| self.signal.is_some_and(|(_, workspot)| workspot), |m| m.transition)
    }

    fn exit_edge(&self, now: u64) -> bool {
        matches!(self.phase, Phase::Riding { still_at, .. } if now.saturating_sub(still_at) >= PARKED_MS)
            && self.exit_signal()
    }

    fn exiting(&self) -> bool {
        matches!(self.phase, Phase::Boarding { hold: Hold { leaving: true, .. }, .. })
    }

    /// The game rotates the camera toward the dashboard or the door.
    /// Cache only the game basis. The fresh headset quaternion is composed
    /// by the caller on every frame, including the frames held at the door.
    pub fn heading(&mut self, now: u64, source: (usize, u64), current: [f32; 4]) -> [f32; 4] {
        if source.0 == 0 || source != self.source
            || self.signal.is_none_or(|(t, _)| now.saturating_sub(t) > STALE_MS)
            || now.saturating_sub(self.frame_at) > STALE_MS
        {
            self.before_turn = None;
            return current;
        }
        // Heading runs before position. On the first frame back on foot,
        // both camera jobs must already use the street heading.
        let holding = self.boarding() && (!self.exiting() || self.exit_signal());
        if holding || (self.mount.is_some() && self.last_mount.is_none()) || self.exit_edge(now) {
            if let Some((time, heading)) = self.before_turn {
                if now.saturating_sub(time) <= BOARDING_MS + STALE_MS {
                    return heading;
                }
            }
        } else if current.iter().all(|q| q.is_finite()) {
            self.before_turn = Some((now, current));
        } else {
            self.before_turn = None;
        }
        current
    }

    /// Keep the pre-entry calibration and heading while the engine blends
    /// into its vehicle offsets. Only real motion in the room moves the eye.
    pub fn tracked_delta(&mut self, current: Tracking) -> Position {
        if !self.boarding() {
            self.at_door = Some(current);
            return current.delta;
        }
        let origin = self.at_door.get_or_insert(current);
        let [x, y, z] = std::array::from_fn(|i| current.room[i] - origin.room[i]);
        let lean = crate::anchor::rotate_anchor_yaw(crate::anchor::av(x, y, z), origin.yaw);
        std::array::from_fn(|i| origin.delta[i].wrapping_add(([lean.x, lean.y, lean.z][i] * UNITS as f32) as i32))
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
        if self.boarding() && self.at_door.is_some() && head.iter().all(|v| v.is_finite()) {
            let delta = self.tracked_delta(Tracking { room: head, yaw: 0., delta: [0; 3] });
            return held.map(|anchor| (std::array::from_fn(|i| anchor[i].wrapping_add(delta[i])), [0.; 3]));
        }
        if !self.boarding() {
            self.at_door = None;
        }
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
            // A save loaded while seated, a recenter or a new player is not
            // a boarding edge. Never reuse an old world-space anchor.
            self.last_mount = self.mount.map(|_| now);
            self.at_door = None;
            self.before_turn = None;
            self.phase = main.filter(|_| workspot && self.mount.is_none()).map_or(Phase::Idle, Phase::Seated);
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
        // A parked seat has two ways out: a vehicle transition, or a
        // direct handoff to the exit workspot after losing the mount.
        if self.exit_edge(now) {
            let Phase::Holding(hold) = self.phase.hold(now, last, true) else { return None };
            self.phase = Phase::Boarding { hold, vehicle: self.mount.and_then(|m| m.vehicle) };
        }
        if let Some(mount) = self.mount {
            if self.last_mount.replace(now).is_none() {
                // A scene can report Transition, a real seat or Scene first.
                // Preserve a workspot hold that started before the mount.
                let Phase::Holding(hold) = self.phase.hold(now, last, false) else { return None };
                self.phase = Phase::Boarding { hold, vehicle: mount.vehicle };
            }
            if self.boarding() {
                return self.board(now, p, mount);
            }
            if mount.transition {
                self.phase = Phase::Idle;
            } else if !matches!(self.phase, Phase::Riding { reference, .. } if !beyond(reference, p, 0.055)) {
                self.phase = Phase::Riding { still_at: now, reference: p };
            }
            return None;
        }
        if let Some(at) = self.last_mount {
            if self.exiting() {
                // The engine can drop its vehicle handle before V is on
                // the pavement. Never keep the camera once walking resumes.
                if workspot {
                    return self.board(now, p, Mount { transition: true, vehicle: None });
                }
                self.phase = Phase::Idle;
                return None;
            }
            // The mount and PSM flags may briefly disagree during a handoff.
            // Exiting a car must never arm another ride at the same door.
            if now.saturating_sub(at) <= 120 && self.boarding() {
                return self.board(now, p, Mount { transition: true, vehicle: None });
            }
            self.phase = Phase::Idle;
            if now.saturating_sub(at) >= STALE_MS {
                self.last_mount = None;
            }
            return None;
        }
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

    fn board(&mut self, now: u64, p: Position, mount: Mount) -> Option<Position> {
        let Phase::Boarding { hold: mut h, vehicle } = self.phase else { return None };
        let departed = vehicle.zip(mount.vehicle).is_some_and(|((a, from), (b, to))| {
            a != b || from.into_iter().zip(to).map(|(x, y)| (x - y).powi(2)).sum::<f32>() > 0.08_f32.powi(2)
        });
        let age = now.saturating_sub(h.since);
        if mount.transition || beyond(h.reference, p, 0.02) {
            h.reference = p;
            h.quiet_at = now;
        }
        // A quiet pause at the door is not yet a seat. After the actual
        // handoff allow the native camera to settle before one cut to it.
        let settled = !mount.transition && age >= 400 && now.saturating_sub(h.quiet_at) >= QUIET_MS
            && (beyond(h.anchor, p, 0.045) || age >= 1_100);
        let limit = if mount.vehicle.is_some() && !h.leaving { BOARDING_MS } else { MAX_HOLD_MS };
        let cancelled_exit = h.leaving && !mount.transition;
        if cancelled_exit || departed || settled || age >= limit || beyond(h.anchor, p, 3.0) {
            self.phase = Phase::Idle;
            return None;
        }
        self.phase = Phase::Boarding { hold: h, vehicle: vehicle.or(mount.vehicle) };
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

    fn car(s: &mut WorkspotCamera, now: u64, transition: bool, x: f32) {
        let vehicle = Some((42, [x, 0., 0.]));
        s.publish_context(now, Some(false), Some(Mount { transition, vehicle }));
    }

    fn stopped_car() -> WorkspotCamera {
        let mut s = WorkspotCamera::default();
        for t in (1..=601).step_by(100) {
            car(&mut s, t, false, 0.);
            assert_eq!(s.sample(t, PLAYER, t, false, Some(SEAT)), None);
        }
        s
    }

    #[test]
    fn parked_exit_fixes_the_seat_and_basis_through_the_workspot_until_walking() {
        for main_first in [true, false] {
            let mut s = stopped_car();
            let seat = [0., 0., 1., 0.];
            let street = [0., 0., 0., 1.];
            let base = Tracking { room: [0., 0., 0.], yaw: 0., delta: [20, 30, 40] };
            assert_eq!(s.heading(602, PLAYER, seat), seat);
            assert_eq!(s.tracked_delta(base), base.delta);
            for t in [620, 700, 850, 950, 1110, 1200] {
                if t < 900 {
                    car(&mut s, t, true, 0.);
                } else {
                    s.publish(t, Some(true));
                }
                assert_eq!(s.heading(t, PLAYER, street), seat);
                let a = s.sample(t, PLAYER, t, false, main_first.then_some(STAND));
                let b = s.sample(t, PLAYER, t, false, (!main_first).then_some(STAND));
                assert_eq!((a, b), (Some(SEAT), Some(SEAT)));
                let lean = Tracking { room: [0., 0., 0.125], yaw: 1.5, delta: [9000; 3] };
                assert_eq!(s.tracked_delta(lean), [20, 30, 16424]);
            }
            s.publish(1300, Some(false));
            assert_eq!(s.heading(1300, PLAYER, street), street);
            assert_eq!(s.sample(1300, PLAYER, 1300, false, Some(STAND)), None);
            assert!(!s.boarding());
            assert_eq!(tick(&mut s, 1400, STAND, false, false), None);
        }
    }

    #[test]
    fn scripted_exit_can_start_after_detachment_but_cannot_outlive_the_workspot() {
        let mut s = stopped_car();
        s.publish(620, Some(true));
        assert_eq!(s.story(620, PLAYER, 620, true, STAND, [0.; 3]), Some((SEAT, [0.; 3])));
        s.publish(680, Some(true));
        assert_eq!(s.story(680, PLAYER, 680, true, STAND, [0.125, 0., 0.]), Some((SEAT, [0.125, 0., 0.])));
        assert_eq!(tick(&mut s, 700, STAND, false, true), None);
        let mut s = stopped_car();
        assert_eq!(tick(&mut s, 620, STAND, false, false), None);
    }

    #[test]
    fn moving_or_interrupted_exits_release_the_camera_and_never_rearm_mid_transition() {
        let mut s = stopped_car();
        let rolling = [SEAT[0] + 40000, SEAT[1], SEAT[2]];
        car(&mut s, 610, false, 0.3);
        assert_eq!(s.sample(610, PLAYER, 610, false, Some(rolling)), None);
        car(&mut s, 620, true, 0.4);
        assert_eq!(s.sample(620, PLAYER, 620, false, Some(STAND)), None);
        for case in 0..5 {
            let mut s = stopped_car();
            car(&mut s, 610, true, 0.);
            assert_eq!(s.sample(610, PLAYER, 610, true, Some(SEAT)), Some(SEAT));
            let mut player = PLAYER;
            let mut p = STAND;
            car(&mut s, 710, true, 0.);
            match case {
                0 => car(&mut s, 710, true, 0.1),
                1 => car(&mut s, 710, false, 0.),
                2 => p[0] += 700_000,
                3 => player.1 += 1,
                _ => s.publish(710, None),
            }
            assert_eq!(s.sample(710, player, 710, false, Some(p)), None);
            assert!(!s.boarding());
        }
        let mut s = stopped_car();
        for t in (610..=3410).step_by(100) {
            car(&mut s, t, true, 0.);
            assert_eq!(s.sample(t, PLAYER, t, false, Some(SEAT)), (t < 3010).then_some(SEAT));
        }
    }

    #[test]
    fn boarding_waits_through_the_door_pause_then_cuts_once_for_both_eyes() {
        for main_first in [true, false] {
            let mut s = WorkspotCamera::default();
            tick(&mut s, 0, STAND, false, false);
            for t in [10, 140, 300, 500, 690, 830, 1000, 1180, 1330, 1500] {
                car(&mut s, t, t < 1000, 0.);
                let p = if t < 830 { STAND } else { SEAT };
                let a = s.sample(t, PLAYER, t, false, main_first.then_some(p));
                let b = s.sample(t, PLAYER, t, false, (!main_first).then_some(p));
                assert_eq!(a, b);
                // A VRCAM-first frame observes the last MAIN one frame later.
                assert_eq!(a, (t < if main_first { 1180 } else { 1330 }).then_some(STAND));
            }
            car(&mut s, 1620, true, 0.);
            assert_eq!(s.sample(1620, PLAYER, 1620, true, Some(STAND)), None);
        }
    }

    #[test]
    fn scripted_boarding_without_a_transition_flag_keeps_tracking_and_cuts_once() {
        let mut s = WorkspotCamera::default();
        tick(&mut s, 0, STAND, false, false);
        let head = [0.25, -0.5, 0.125];
        car(&mut s, 10, false, 0.);
        assert_eq!(s.story(10, PLAYER, 10, true, SEAT, head), Some((STAND, [0.; 3])));
        car(&mut s, 210, false, 0.);
        assert_eq!(s.story(210, PLAYER, 210, true, SEAT, [0.375, -0.5, 0.125]), Some((STAND, [0.125, 0., 0.])));
        car(&mut s, 410, false, 0.);
        assert!(s.story(410, PLAYER, 410, true, SEAT, head).is_none());
        car(&mut s, 550, false, 1.);
        assert!(s.story(550, PLAYER, 550, true, STAND, head).is_none());
    }

    #[test]
    fn vehicle_auto_turn_is_held_only_until_seated_and_never_across_recentering() {
        let mut s = WorkspotCamera::default();
        let door = [0., 0., 0., 1.];
        let dashboard = [0., 0., 1., 0.];
        tick(&mut s, 0, STAND, false, false);
        assert_eq!(s.heading(0, PLAYER, door), door);
        for t in [10, 150, 301, 471, 602] {
            car(&mut s, t, t <= 301, 0.);
            assert_eq!(s.heading(t, PLAYER, dashboard), door);
            s.sample(t, PLAYER, t, false, Some(SEAT));
        }
        assert!(!s.boarding());
        assert_eq!(s.heading(610, PLAYER, dashboard), dashboard);
        assert_eq!(s.heading(611, (PLAYER.0, PLAYER.1 + 1), dashboard), dashboard);
    }

    #[test]
    fn long_vehicle_entry_can_outlast_a_chair_but_still_times_out() {
        let mut s = WorkspotCamera::default();
        tick(&mut s, 0, STAND, false, false);
        for t in (10..=4810).step_by(100) {
            car(&mut s, t, true, 0.);
            assert_eq!(s.sample(t, PLAYER, t, false, Some(SEAT)), (t < 4610).then_some(STAND));
        }
    }

    #[test]
    fn cabin_offset_and_heading_blends_cannot_move_a_stationary_head_at_the_door() {
        let mut s = WorkspotCamera::default();
        tick(&mut s, 0, STAND, false, false);
        let before = Tracking { room: [0.5, 0., 0.], yaw: 0., delta: [10, 20, 30] };
        s.tracked_delta(before);
        car(&mut s, 10, true, 0.);
        assert_eq!(s.sample(10, PLAYER, 10, false, Some(SEAT)), Some(STAND));
        let after = Tracking { yaw: 1.5, delta: [50000, 100, 200], ..before };
        assert_eq!(s.tracked_delta(after), before.delta);
        let leaned = Tracking { room: [0.625, 0., 0.], ..after };
        assert_eq!(s.tracked_delta(leaned), [16394, 20, 30]);
        car(&mut s, 100, false, 0.);
        let placed = s.story(100, PLAYER, 100, true, SEAT, leaned.room).unwrap();
        assert_eq!(placed, ([STAND[0] + 16394, STAND[1] + 20, STAND[2] + 30], [0.; 3]));
        car(&mut s, 200, false, 0.1);
        assert_eq!(s.sample(200, PLAYER, 200, false, Some(SEAT)), None);
        assert_eq!(s.tracked_delta(after), after.delta);
    }

    #[test]
    fn mounting_mid_workspot_preserves_the_anchor_until_the_car_moves() {
        let mut s = WorkspotCamera::default();
        tick(&mut s, 0, STAND, false, false);
        assert_eq!(tick(&mut s, 30, SEAT, true, true), Some(STAND));
        car(&mut s, 90, true, 1.);
        assert_eq!(s.sample(90, PLAYER, 90, true, Some(SEAT)), Some(STAND));
        assert_eq!(tick(&mut s, 120, SEAT, false, true), Some(STAND));
        car(&mut s, 170, false, 1.03);
        assert_eq!(s.sample(170, PLAYER, 170, true, Some(SEAT)), Some(STAND));
        car(&mut s, 210, false, 1.10);
        assert_eq!(s.sample(210, PLAYER, 210, true, Some(SEAT)), None);
        assert!(!s.boarding());
        car(&mut s, 250, false, 1.25);
        assert_eq!(s.sample(250, PLAYER, 250, true, Some(STAND)), None);
    }

    #[test]
    fn loading_or_recentering_in_a_car_never_starts_a_hold_and_a_stuck_transition_expires() {
        let mut s = WorkspotCamera::default();
        car(&mut s, 10, false, 0.);
        assert_eq!(s.sample(10, PLAYER, 10, false, Some(SEAT)), None);
        car(&mut s, 80, true, 0.);
        assert_eq!(s.sample(80, PLAYER, 80, true, Some(STAND)), None);
        s.publish(90, None);
        tick(&mut s, 100, STAND, false, false);
        for t in (110..=2810).step_by(100) {
            s.publish_context(t, Some(false), Some(Mount { transition: true, vehicle: None }));
            assert_eq!(s.sample(t, PLAYER, t, true, Some(SEAT)), (t < 2510).then_some(STAND));
        }
        car(&mut s, 2880, true, 0.);
        assert_eq!(s.sample(2880, (PLAYER.0, 3), 2880, true, Some(SEAT)), None);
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
