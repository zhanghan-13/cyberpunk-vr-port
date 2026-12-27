//! Opt-in stick teleport. All times in monotonic milliseconds.
//! Only the game thread makes landing decisions. Input and XR never call the game.
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

pub const MODE: i32 = 2;
pub type Stick = [f32; 2];

static ACTIONS_UNTIL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn actions_updated(active: bool) {
    ACTIONS_UNTIL.store(if active { now_ms() + 120 } else { 0 }, std::sync::atomic::Ordering::Release);
}

pub fn actions_live() -> bool {
    now_ms() < ACTIONS_UNTIL.load(std::sync::atomic::Ordering::Acquire)
}

/// A request must be acknowledged by the XR submitter before the game can
/// move V. Repeated, synthetic and single-eye frames do not count. Deadlines
/// also reopen the eyes if the game stops ticking while loading a save.
#[derive(Default)]
pub struct Blink {
    token: u64,
    until: u64,
    last: Option<u64>,
    moved: Option<u64>,
    frames: u8,
}

impl Blink {
    pub fn close(&mut self, now: u64) {
        *self = Self {
            token: now + 1,
            until: now + 240,
            ..Self::default()
        };
    }
    pub fn token(&self, now: u64) -> Option<u64> {
        (now < self.until && !(self.frames >= 2 && self.moved.is_some_and(|t| now >= t + 100))).then_some(self.token)
    }
    pub fn submitted(&mut self, token: u64, serial: u64) {
        if token != 0 && self.token == token && serial > self.last.unwrap_or(0) {
            self.last = Some(serial);
            self.frames = self.frames.saturating_add(1);
        }
    }
    pub fn covered(&self, now: u64) -> bool {
        self.moved.is_none() && self.token(now).is_some() && self.frames > 0
    }
    pub fn moved(&mut self, now: u64) {
        self.moved = Some(now);
        self.frames = 0;
        self.until = now + 500;
    }
    pub fn cancel(&mut self) {
        if self.moved.is_none() {
            *self = Self::default();
        }
    }
}

pub fn blink() -> std::sync::MutexGuard<'static, Blink> {
    static BLINK: LazyLock<Mutex<Blink>> = LazyLock::new(Mutex::default);
    BLINK.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn now_ms() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64
}

#[derive(Clone, Copy, Default)]
pub struct Input {
    pub stick: Option<Stick>,
    pub epoch: u64,
    pub kind: Kind,
    at: u64,
    press: u64,
    swim: Option<SwimStroke>,
}

/// One continuous deflection, sampled by XInput. No list or backlog:
/// a second push, input gap or cancelled context discards the first one.
#[derive(Clone, Copy)]
struct SwimStroke {
    start: u64,
    end: Option<u64>,
    axis: Stick,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Walk,
    Point { side: usize },
    Jump,
    Evade,
    Swim {
        vertical: f32,
        dive: bool,
        vertical_only: bool,
    },
}

/// Translate the logical controls after the left-handed swap. Stick Y on
/// the turn hand controls depth. A pure vertical push also arms the gesture.
pub fn controls(route: crate::comfort::Route, axis: Stick, turn_y: f32, jump: bool) -> (Stick, Kind) {
    let horizontal = axis[0].hypot(axis[1]);
    if route.water() {
        let vertical = ((turn_y.abs() - 0.35) / 0.60).clamp(0., 1.) * turn_y.signum();
        let vertical_only = horizontal < 0.2;
        let stick = if vertical_only { [0., vertical] } else { axis };
        (
            stick,
            Kind::Swim {
                vertical,
                dive: route == crate::comfort::Route::Diving,
                vertical_only,
            },
        )
    } else if turn_y >= 0.85 && !jump {
        (if horizontal < 0.2 { [0., 1.] } else { axis }, Kind::Evade)
    } else {
        (axis, if jump { Kind::Jump } else { Kind::Walk })
    }
}

impl Kind {
    pub fn delta(self, axis: Stick, forward: Stick, yaw: f32) -> Option<Stick> {
        let [x, y] = offset_scaled(axis, forward, yaw, self == Kind::Walk)?;
        match self {
            Kind::Point { .. } => None, // Never substitute head direction for a lost hand.
            Kind::Swim { vertical_only: true, .. } => Some([0., 0.]),
            Kind::Evade => {
                let k = 1.5 / x.hypot(y);
                Some([x * k, y * k])
            }
            _ => Some([x, y]),
        }
    }
}

/// XInput runs more often than the game. Invalidate the gesture even if the
/// backward cancel and the return to centre occur between two preview ticks.
pub fn aim_controls((stick, kind): (Stick, Kind), pointer: Option<usize>) -> Option<(Stick, Kind)> {
    match (kind, pointer) {
        (Kind::Walk, Some(side)) => (stick[1] >= -0.55).then_some((stick, Kind::Point { side })),
        _ => Some((stick, kind)),
    }
}

/// A two-stick gesture is released when *both* sticks return. Never silently
/// turn a sideways dodge into a forward dash as the movement stick springs back.
#[derive(Default)]
pub struct Combo {
    held: Option<(Stick, Kind)>,
    route: crate::comfort::Route,
}

impl Combo {
    pub fn sample(&mut self, route: crate::comfort::Route, axis: Stick, turn_y: f32, jump: bool) -> (Stick, Kind) {
        if route != self.route {
            self.held = None;
            self.route = route;
        }
        let mag = axis[0].hypot(axis[1]);
        if !mag.is_finite() || !turn_y.is_finite() {
            self.held = None;
            return ([f32::NAN; 2], Kind::Walk);
        }
        let current = controls(route, axis, turn_y, jump);
        let side = if route.water() { turn_y.abs() } else { turn_y.max(0.) };
        if mag < 0.15 && side < 0.35 {
            self.held = None;
            return current;
        }
        if let Some((previous, kind)) = self.held {
            match kind {
                Kind::Jump if !route.water() => {
                    // The button may spring up one poll before the stick.
                    // Keep the displayed jump until neutral or cancellation.
                    self.held = Some((axis, kind));
                    return (axis, kind);
                }
                Kind::Evade => {
                    let aim = if mag > 0.4 { axis } else { previous };
                    self.held = Some((aim, kind));
                    return (aim, kind);
                }
                Kind::Swim { vertical, vertical_only: false, .. } if route.water() && vertical != 0. && (mag < 0.25 || side < 0.4) => {
                    return (previous, kind)
                }
                _ => {}
            }
        }
        self.held = Some(current);
        current
    }
}

static INPUT: Mutex<Input> = Mutex::new(Input { stick: None, epoch: 0, kind: Kind::Walk, at: 0, press: 0, swim: None });

/// None on any lost input, click, or context switch. Even a cancellation between
/// two game frames must invalidate a held aim and any pending release.
pub fn publish(stick: Option<Stick>) {
    publish_controls(stick.map(|s| (s, Kind::Walk)));
}

pub fn publish_controls(controls: Option<(Stick, Kind)>) {
    INPUT.lock().unwrap_or_else(|p| p.into_inner()).record(now_ms(), controls);
}

impl Input {
    /// The last collision queries run on the game thread. Reject a fresh
    /// push even if it also returned to centre during those queries.
    pub fn still_released(self, prior: Self) -> bool {
        self.epoch == prior.epoch && self.press == prior.press && self.stick.is_some_and(|[x, y]| x.hypot(y) < 0.15)
    }

    fn record(&mut self, now: u64, controls: Option<(Stick, Kind)>) {
        let (stick, kind) = controls.map_or((None, Kind::Walk), |(s, k)| (Some(s), k));
        if stick.is_none() || now.saturating_sub(self.at) > 150 {
            self.epoch = self.epoch.wrapping_add(1);
            self.swim = None;
        }
        let mag = |[x, y]: Stick| x.hypot(y);
        if stick.is_some_and(|s| mag(s) >= 0.15) && self.stick.is_some_and(|s| mag(s) < 0.15) {
            self.press = self.press.wrapping_add(1);
            self.swim = None;
        }
        if let (Some(axis), Kind::Swim { dive, .. }) = (stick, kind) {
            if !mag(axis).is_finite() || !matches!(self.kind,Kind::Swim { dive: was, .. } if was == dive) {
                self.swim = None;
            } else if mag(axis) >= 0.25 {
                let stroke = self.swim.get_or_insert(SwimStroke { start: now, end: None, axis, kind });
                // Keep the last stable value through the spring return.
                if mag(axis) + 0.09 >= mag(stroke.axis) {
                    stroke.axis = axis;
                    stroke.kind = kind;
                }
            } else if mag(axis) < 0.15 {
                if let Some(stroke) = self.swim.as_mut() {
                    stroke.end.get_or_insert(now);
                }
            }
        } else {
            self.swim = None;
        }
        self.stick = stick;
        self.kind = kind;
        self.at = now;
    }
}

pub fn read_input() -> Input {
    let mut i = *INPUT.lock().unwrap_or_else(|p| p.into_inner());
    if now_ms().saturating_sub(i.at) > 150 {
        i.stick = None;
    }
    i
}

/// Player forward in world XY, plus headset yaw relative to the body.
/// Fixed-speed walking quantises the stick, so this takes the original axes.
pub fn offset(axis: Stick, forward: Stick, yaw: f32) -> Option<Stick> {
    offset_scaled(axis, forward, yaw, true)
}

fn offset_scaled([x, y]: Stick, [fx, fy]: Stick, yaw: f32, linear: bool) -> Option<Stick> {
    let magnitude = x.hypot(y);
    let length = fx.hypot(fy);
    if !(0.2..=1.5).contains(&magnitude) || !(0.5..=1.5).contains(&length) || !yaw.is_finite() {
        return None;
    }
    let (s, c) = yaw.sin_cos();
    let right = x * c - y * s;
    let forward = x * s + y * c;
    // Full analog travel for walking. Preserve the shorter, finer curve
    // for deliberate vaults and water so existing controls don't change.
    let travel = if linear {
        ((magnitude - 0.25) / 0.75).clamp(0., 1.)
    } else {
        ((magnitude - 0.25) / 0.70).clamp(0., 1.).powi(2)
    };
    let scale = (0.4 + 4.6 * travel) / (length * magnitude);
    Some([(fy * right + fx * forward) * scale, (fy * forward - fx * right) * scale])
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Hide,
    Preview(Stick),
    Keep,
    CloseEyes,
    Commit,
}

/// The player must not have been pushed away and the destination floor
/// must still agree with the one shown before release.
pub fn same_landing(start: [f32; 3], from: [f32; 3], preview: [f32; 3], target: [f32; 3]) -> bool {
    let near = |a: [f32; 3], b: [f32; 3], tolerance: f32| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>() <= tolerance * tolerance;
    near(start, from, 0.25) && near(preview, target, 0.08)
}

#[derive(Default)]
enum Phase {
    #[default]
    Blocked,
    Idle,
    Aiming {
        start: u64,
        preview: u64,
        previous: Stick,
        kind: Kind,
        released: Option<u64>,
    },
    Closing(u64),
}

#[derive(Default)]
pub struct Gesture {
    phase: Phase,
    last: u64,
    epoch: u64,
    swim_press: Option<u64>,
    last_press: u64,
}

impl Gesture {
    /// A short but deliberate swim may fit entirely between two game frames.
    /// Recover only a fresh press after an observed neutral, and only once.
    /// It must still preview, close, check live tracking, and revalidate in
    /// the world like a normal stroke. Never synthesize a neutral release.
    pub fn for_preview(&self, now: u64, input: Input) -> Input {
        if let Some(SwimStroke { start, end: Some(end), axis, kind }) = input.swim {
            if matches!(self.phase, Phase::Idle)
                && self.epoch == input.epoch
                && self.last_press.wrapping_add(1) == input.press
                && start >= self.last
                && end.saturating_sub(start) >= 80
                && now.saturating_sub(end) <= 120
                && input.stick.is_some_and(|[x, y]| x.hypot(y) < 0.15)
            {
                return Input { stick: Some(axis), kind, ..input };
            }
        }
        input
    }

    pub fn advance(&mut self, now: u64, input: Input, covered: bool) -> Action {
        use Phase::*;
        // World streaming can delay a game tick while XInput and XR keep
        // sampling. A fresh, held swim can compute a new preview after a
        // hitch. A released one still has the 220 ms confirmation deadline.
        // A 150 ms gap in actual input always invalidates the epoch.
        let swimming = matches!(input.kind, Kind::Swim { .. }) && input.at > self.last;
        let in_progress = matches!(self.phase, Aiming { .. } | Closing(_));
        let same_press = self.swim_press == Some(input.press);
        let held = input.stick.is_some_and(|[x, y]| x.hypot(y) >= 0.25);
        let max_gap = match self.phase {
            Idle if swimming && held => 400,
            Aiming { .. } if swimming && held && same_press => 400,
            Aiming { .. } | Closing(_) if swimming && same_press => 219,
            _ => 150,
        };
        if self.epoch != input.epoch || now.saturating_sub(self.last) > max_gap || (in_progress && self.swim_press.is_some() && !same_press)
        {
            self.phase = Blocked;
        }
        self.epoch = input.epoch;
        self.last_press = input.press;
        self.last = now;
        let Some(stick) = input.stick.filter(|[x, y]| x.is_finite() && y.is_finite()) else {
            self.phase = Blocked;
            return Action::Hide;
        };
        let mag = stick[0].hypot(stick[1]);
        let neutral = mag < 0.15;
        let pointing = matches!(input.kind, Kind::Point { .. });
        match &mut self.phase {
            Blocked => {
                if neutral {
                    self.phase = Idle;
                }
            }
            Idle => {
                let start_aim = if pointing { stick[1] >= 0.65 && stick[0].abs() <= 0.6 } else { mag >= 0.25 };
                if start_aim {
                    self.swim_press = matches!(input.kind, Kind::Swim { .. }).then_some(input.press);
                    self.phase = Aiming {
                        start: input.swim.map_or(now, |s| s.start.min(now)),
                        preview: now,
                        previous: stick,
                        kind: input.kind,
                        released: None,
                    };
                    return Action::Preview(stick);
                }
            }
            Aiming {
                start,
                preview,
                previous,
                kind,
                released,
            } => {
                if neutral {
                    let since = *released.get_or_insert(input.swim.and_then(|s| s.end).unwrap_or(now).min(now));
                    // A quick deliberate point needs two samples. A lone
                    // sample still has the longer accidental-tap guard.
                    let (minimum, release) =
                        if matches!(kind, Kind::Point { .. }) { (if *preview > *start { 65 } else { 100 }, 32) } else { (80, 45) };
                    if since.saturating_sub(*start) < minimum {
                        self.phase = Blocked;
                    } else if now - since >= release {
                        self.phase = Closing(now);
                        return Action::CloseEyes;
                    } else {
                        return Action::Keep;
                    }
                } else {
                    *released = None;
                    // Ignore the spring's fast return through shorter distances.
                    // A deliberate reduction settles and gets a new preview.
                    // In hand mode the thumbstick only arms the gesture. Its
                    // spring cannot shorten the ray or invalidate a second pose.
                    let settling = !pointing && previous[0].hypot(previous[1]) - mag > 0.09;
                    let switched = std::mem::discriminant(kind) != std::mem::discriminant(&input.kind);
                    *previous = stick;
                    let interval = if pointing { 33 } else { 55 };
                    if mag >= 0.2 && (switched || (!settling && now - *preview >= interval)) {
                        *kind = input.kind;
                        *preview = now;
                        return Action::Preview(stick);
                    }
                    if now - *preview < 140 {
                        return Action::Keep;
                    }
                    self.phase = Blocked;
                }
            }
            Closing(start) => {
                let age = now - *start;
                if neutral && age < 220 {
                    if !covered {
                        return Action::Keep;
                    }
                    self.phase = Blocked;
                    return Action::Commit;
                }
                self.phase = Blocked;
            }
        }
        Action::Hide
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;
    #[test]
    fn a_jump_lasts_until_neutral_but_not_across_modes() {
        use crate::comfort::Route::*;
        let mut c = Combo::default();
        let forward = [0., 0.8];
        assert_eq!(c.sample(Foot, forward, 0., true).1, Kind::Jump);
        assert_eq!(c.sample(Foot, forward, 0., false).1, Kind::Jump);
        c.sample(Foot, [0., 0.], 0., false);
        assert_eq!(c.sample(Foot, forward, 0., false).1, Kind::Walk);
        assert_eq!(c.sample(Foot, forward, 1., false).1, Kind::Evade);
        assert!(matches!(c.sample(Diving, forward, 0., false).1, Kind::Swim { dive: true, .. }));
        c.sample(Diving, forward, 1., false);
        assert!(matches!(
            c.sample(Surface, forward, 0., false).1,
            Kind::Swim {
                dive: false,
                vertical: 0.,
                ..
            }
        ));
    }
    #[test]
    fn mixed_sticks_keep_direction_until_both_return() {
        use crate::comfort::Route::*;
        for (left, right) in [([0., 0.], 1.), ([-1., 0.], 0.)] {
            let mut c = Combo::default();
            for mode in [Foot, Diving] {
                let aim = c.sample(mode, [-1., 0.], 1., false);
                assert_eq!(c.sample(mode, left, right, false), aim);
                assert_eq!(c.sample(mode, [0., 0.], 0., false).0, [0., 0.]);
            }
        }
    }
    #[test]
    fn jump_evade_and_depth_controls_cannot_be_confused() {
        use crate::comfort::Route::*;
        let jump = controls(Foot, [-1., 0.], 0., true);
        assert_eq!(jump.1, Kind::Jump);
        let dash = controls(Foot, [0., 0.], 1., false);
        assert_eq!(dash.1, Kind::Evade);
        assert_eq!(dash.1.delta(dash.0, [0., 1.], 0.), Some([0., 1.5]));
        for wet in [Surface, Diving] {
            for y in [-1., 1.] {
                let (s, k) = controls(wet, [0., 0.], y, false);
                assert_eq!(s, [0., y]);
                assert_eq!(k.delta(s, [0., 1.], 0.), Some([0., 0.]));
                assert_eq!(
                    k,
                    Kind::Swim {
                        vertical: y,
                        vertical_only: true,
                        dive: wet == Diving
                    }
                );
            }
        }
    }
    #[test]
    fn blink_requires_own_ack_and_two_new_frames_after_the_move() {
        let mut b = Blink::default();
        b.close(10);
        let old = b.token(15).unwrap();
        b.cancel();
        b.close(60);
        let token = b.token(70).unwrap();
        b.submitted(old, 3);
        b.submitted(token, 0);
        assert!(!b.covered(75));
        b.submitted(token, 5);
        assert!(b.covered(80));
        b.moved(85);
        b.cancel();
        b.submitted(token, 5);
        b.submitted(token, 6);
        b.submitted(token, 6);
        b.submitted(token, 4);
        b.submitted(token, 6);
        assert_eq!(b.token(190), Some(token));
        b.submitted(token, 7);
        assert_eq!(b.token(200), None);
        b.close(500);
        assert!(b.token(800).is_none());
    }
    fn sample(axis: f32) -> Input {
        Input {
            stick: Some([0., axis]),
            ..Input::default()
        }
    }
    #[test]
    fn a_push_or_a_new_floor_invalidates_a_green_preview() {
        let here = [0.; 3];
        let goal = [2., 0., 0.];
        assert!(same_landing(here, here, goal, goal));
        assert!(!same_landing(here, [0., 0.3, 0.], goal, goal));
        assert!(!same_landing(here, here, goal, [2., 0., 0.2]));
        assert!(!same_landing(here, here, goal, [2., 0., f32::NAN]));
    }
    fn armed() -> Gesture {
        let mut g = Gesture::default();
        assert_eq!(g.advance(0, sample(0.), false), Hide);
        assert_eq!(g.advance(20, sample(1.), false), Preview([0., 1.]));
        assert_eq!(g.advance(110, sample(1.), false), Preview([0., 1.]));
        g
    }
    #[test]
    fn moves_only_once_and_only_after_a_covered_frame() {
        let mut g = armed();
        assert_eq!(g.advance(120, sample(0.), false), Keep);
        assert_eq!(g.advance(170, sample(0.), false), CloseEyes);
        assert_eq!(g.advance(190, sample(0.), false), Keep);
        assert_eq!(g.advance(210, sample(0.), true), Commit);
        assert_eq!(g.advance(220, sample(0.), true), Hide);
        assert_eq!(g.advance(240, sample(0.), true), Hide);
    }
    #[test]
    fn menu_tracking_loss_and_cancel_require_recentering() {
        for lost in [Input::default(), sample(f32::NAN)] {
            let mut g = armed();
            assert_eq!(g.advance(125, lost, false), Hide);
            assert_eq!(g.advance(160, sample(1.), true), Hide);
            assert_eq!(g.advance(220, sample(0.), true), Hide);
        }
        let mut g = armed();
        assert_eq!(g.advance(120, Input { epoch: 2, ..sample(0.) }, true), Hide);
        assert_eq!(armed().advance(275, sample(0.), true), Hide);
    }
    #[test]
    fn crossing_centre_does_not_commit_and_spring_does_not_shorten_jump() {
        let mut g = armed();
        assert_eq!(g.advance(170, sample(0.45), false), Keep);
        assert_eq!(g.advance(180, sample(0.), false), Keep);
        assert_eq!(g.advance(201, sample(-1.), false), Preview([0., -1.]));
        assert_eq!(g.advance(260, sample(-0.5), false), Keep);
        assert_eq!(g.advance(280, sample(-0.5), false), Preview([0., -0.5]));
    }
    fn swim(at: u64, axis: f32) -> Input {
        Input { kind: Kind::Swim { vertical: axis, dive: true, vertical_only: true }, at, press: 1, ..sample(axis) }
    }

    fn swim_aim() -> Gesture {
        let mut g = Gesture::default();
        assert_eq!(g.advance(0, swim(0, 0.), false), Hide);
        assert_eq!(g.advance(20, swim(20, 1.), false), Preview([0., 1.]));
        assert_eq!(g.advance(110, swim(110, 1.), false), Preview([0., 1.]));
        g
    }

    #[test]
    fn swim_survives_a_slow_game_frame_with_continuous_controller_updates() {
        let mut g = swim_aim();
        assert_eq!(g.advance(300, swim(296, 0.), false), Keep);
        assert_eq!(g.advance(350, swim(349, 0.), false), CloseEyes);
        assert_eq!(g.advance(540, swim(538, 0.), true), Commit);
        assert_eq!(g.advance(550, swim(548, 0.), true), Hide);
    }

    fn stroke(times: &[u64]) -> (Gesture, Input) {
        let mut g = Gesture::default();
        let mut input = Input::default();
        for (index, &at) in times.iter().enumerate() {
            let y = if index % 2 == 1 { 1. } else { 0. };
            input.record(at, Some(([0., y], swim(at, y).kind)));
            if index == 0 {
                assert_eq!(g.advance(at, input, false), Hide);
            }
        }
        (g, input)
    }

    #[test]
    fn a_swim_completed_between_game_frames_previews_then_commits_once() {
        let (mut g, i) = stroke(&[0, 35, 169]);
        let saved = g.for_preview(219, i);
        assert_eq!(g.advance(219, saved, false), Preview([0., 1.]));
        let latest = g.for_preview(245, i);
        assert_eq!(latest.stick, Some([0., 0.]));
        assert_eq!(g.advance(245, latest, false), CloseEyes);
        assert_eq!(g.advance(275, latest, true), Commit);
        assert_eq!(g.advance(298, latest, true), Hide);
        assert_eq!(g.for_preview(300, i).stick, Some([0., 0.]));
    }

    #[test]
    fn do_not_replay_accidental_expired_doubled_or_interrupted_swims() {
        for times in [&[0, 125, 183][..], &[0, 10, 91], &[0, 10, 100, 114, 204], &[0, 15, 189]] {
            let (g, i) = stroke(times);
            assert_eq!(g.for_preview(219, i).stick, Some([0., 0.]));
        }
        let (g, mut i) = stroke(&[0, 35, 169]);
        i.record(180, None);
        i.record(190, Some(([0., 0.], swim(190, 0.).kind)));
        assert_eq!(g.for_preview(219, i).stick, Some([0., 0.]));
    }

    #[test]
    fn an_intervening_press_cancels_final_validation() {
        let (_, i) = stroke(&[0, 35, 169]);
        assert!(i.still_released(i));
        assert!(!Input { epoch: i.epoch + 1, ..i }.still_released(i));
        assert!(!Input { press: i.press + 1, ..i }.still_released(i));
        assert!(!Input { stick: Some([f32::NAN, 0.]), ..i }.still_released(i));
    }

    #[test]
    fn a_new_held_swim_rebuilds_its_preview_after_a_game_hitch() {
        let mut g = Gesture::default();
        assert_eq!(g.advance(0, swim(0, 0.), false), Hide);
        assert_eq!(g.advance(238, swim(230, 1.), false), Preview([0., 1.]));
        assert_eq!(g.advance(520, swim(516, 1.), false), Preview([0., 1.]));
        assert_eq!(g.advance(571, swim(566, 0.), false), Keep);
        assert_eq!(g.advance(622, swim(615, 0.), false), CloseEyes);
        assert_eq!(g.advance(655, swim(651, 0.), true), Commit);
    }

    #[test]
    fn swim_never_replays_a_stale_cancelled_or_second_flick() {
        for lost in [swim(168, 0.), Input { epoch: 1, ..swim(355, 0.) }, Input { press: 2, ..swim(355, 0.) }, swim(355, 1.), sample(0.)] {
            let mut g = swim_aim();
            assert_eq!(g.advance(120, swim(119, 0.), false), Keep);
            assert_eq!(g.advance(170, swim(169, 0.), false), CloseEyes);
            assert_eq!(g.advance(360, lost, true), Hide);
            assert_eq!(g.advance(375, swim(374, 0.), true), Hide);
        }
        assert_eq!(swim_aim().advance(330, swim(329, 0.), true), Hide);
    }

    #[test]
    fn cancel_on_stale_renderer_or_new_push() {
        for push in [0., 1.] {
            let mut g = armed();
            g.advance(120, sample(0.), false);
            g.advance(180, sample(0.), false);
            g.advance(310, sample(push), false);
            assert_eq!(g.advance(405, sample(0.), true), Hide);
        }
    }
    #[test]
    fn hand_aim_requires_forward_intent_and_honours_pullback() {
        let mut g = Gesture::default();
        let hand = |axis| {
            let (stick, kind) = aim_controls((axis, Kind::Walk), Some(0))?;
            Some(Input { stick: Some(stick), kind, ..Input::default() })
        };
        let neutral = hand([0., 0.]).unwrap();
        let forward = hand([0., 1.]).unwrap();
        assert_eq!(g.advance(0, forward, false), Hide);
        assert_eq!(g.advance(10, neutral, false), Hide);
        assert_eq!(g.advance(30, hand([-1., 0.]).unwrap(), false), Hide);
        assert_eq!(g.advance(50, hand([0., 0.6]).unwrap(), false), Hide);
        assert_eq!(g.advance(70, forward, false), Preview([0., 1.]));
        assert_eq!(g.advance(110, forward, false), Preview([0., 1.]));
        assert!(hand([0., -0.6]).is_none());
        assert_eq!(g.advance(180, Input { epoch: 1, ..neutral }, false), Hide);
        assert_eq!(g.advance(240, Input { epoch: 1, ..neutral }, true), Hide);
        assert_eq!(forward.kind.delta([0., 1.], [0., 1.], 0.), None);
        let mut tap = Gesture::default();
        tap.advance(10, neutral, false);
        tap.advance(20, forward, false);
        assert_eq!(tap.advance(110, neutral, false), Hide);
    }

    #[test]
    fn partial_spring_return_still_samples_the_controller() {
        let mut g = Gesture::default();
        let point = |axis| Input { kind: Kind::Point { side: 0 }, ..sample(axis) };
        g.advance(0, point(0.), false);
        assert_eq!(g.advance(10, point(1.), false), Preview([0., 1.]));
        assert_eq!(g.advance(50, point(0.78), false), Preview([0., 0.78]));
        assert_eq!(g.advance(90, point(0.), false), Keep);
        assert_eq!(g.advance(122, point(0.), false), CloseEyes);
        assert_eq!(g.advance(150, point(0.), true), Commit);
    }

    #[test]
    fn a_quick_point_needs_a_second_preview_before_release() {
        let mut g = Gesture::default();
        let point = |axis| Input { kind: Kind::Point { side: 0 }, ..sample(axis) };
        assert_eq!(g.advance(0, point(0.), false), Hide);
        assert_eq!(g.advance(10, point(1.), false), Preview([0., 1.]));
        assert_eq!(g.advance(45, point(1.), false), Preview([0., 1.]));
        assert_eq!(g.advance(77, point(0.), false), Keep);
        assert_eq!(g.advance(108, point(0.), false), Keep);
        assert_eq!(g.advance(109, point(0.), false), CloseEyes);
        assert_eq!(g.advance(120, point(0.), true), Commit);
        assert_eq!(g.advance(140, point(0.), true), Hide);
    }

    #[test]
    fn pointer_selection_does_not_remap_water_vaults_or_evades() {
        use crate::comfort::Route::*;
        let back = [0., -1.];
        for input in [controls(Foot, back, 0., true), controls(Foot, back, 1., false), controls(Diving, back, -1., false)] {
            assert_eq!(aim_controls(input, Some(0)), Some(input));
        }
        assert_eq!(aim_controls((back, Kind::Walk), None), Some((back, Kind::Walk)));
        assert_eq!(aim_controls(([0., 1.], Kind::Walk), Some(1)).unwrap().1, Kind::Point { side: 1 });
    }

    #[test]
    fn full_circle_head_relative_distance() {
        let mid = Kind::Walk.delta([0., 0.625], [0., 1.], 0.).unwrap();
        assert!((mid[1] - 2.7).abs() < 0.001);
        for angle in 0..360 {
            let a = (angle as f32).to_radians();
            let (x, y) = a.sin_cos();
            let [dx, dy] = offset([x, y], [0., 1.], 0.0).unwrap();
            assert!((dx - 5. * x).abs() < 1e-5 && (dy - 5. * y).abs() < 1e-5);
            let [dx, dy] = offset([0., 1.], [0., 1.], a).unwrap();
            assert!((dx + 5. * x).abs() < 1e-5 && (dy - 5. * y).abs() < 1e-5);
        }
        assert_eq!(offset([0., -0.25], [1., 0.], 0.), Some([-0.4, 0.]));
        assert!(offset([1., 0.], [0., 0.], 0.).is_none());
    }
}
