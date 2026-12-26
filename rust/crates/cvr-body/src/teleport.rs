//! Opt-in, grounded stick teleport. All times in monotonic milliseconds.
//! Only the game thread makes landing decisions. Input and XR never call the game.
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

pub const MODE: i32 = 2;
pub type Stick = [f32; 2];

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
        *self = Self { token: now + 1, until: now + 240, ..Self::default() };
    }
    pub fn token(&self, now: u64) -> Option<u64> {
        (now < self.until && !(self.frames >= 2 && self.moved.is_some_and(|t| now >= t + 100))).then_some(self.token)
    }
    pub fn submitted(&mut self, token: u64, serial: u64) {
        if self.token == token && self.last != Some(serial) {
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
    at: u64,
}

static INPUT: Mutex<Input> = Mutex::new(Input { stick: None, epoch: 0, at: 0 });

/// None on any lost input, click, or context switch. Even a cancellation between
/// two game frames must invalidate a held aim and any pending release.
pub fn publish(stick: Option<Stick>) {
    let mut i = INPUT.lock().unwrap_or_else(|p| p.into_inner());
    let now = now_ms();
    if stick.is_none() || now.saturating_sub(i.at) > 150 {
        i.epoch = i.epoch.wrapping_add(1);
    }
    i.stick = stick;
    i.at = now;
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
pub fn offset([x, y]: Stick, [fx, fy]: Stick, yaw: f32) -> Option<Stick> {
    let magnitude = x.hypot(y);
    let length = fx.hypot(fy);
    if !(0.2..=1.5).contains(&magnitude) || !(0.5..=1.5).contains(&length) || !yaw.is_finite() {
        return None;
    }
    let (s, c) = yaw.sin_cos();
    let right = x * c - y * s;
    let forward = x * s + y * c;
    let travel = ((magnitude - 0.25) / 0.70).clamp(0.0, 1.0);
    let scale = (0.4 + 4.6 * travel * travel) / (length * magnitude);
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
    let near = |a: [f32; 3], b: [f32; 3], tolerance: f32| {
        (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>() <= tolerance * tolerance
    };
    near(start, from, 0.25) && near(preview, target, 0.08)
}

#[derive(Default)]
enum Phase {
    #[default]
    Blocked,
    Idle,
    Aiming { start: u64, preview: u64, previous: Stick, released: Option<u64> },
    Closing(u64),
}

#[derive(Default)]
pub struct Gesture {
    phase: Phase,
    last: u64,
    epoch: u64,
}

impl Gesture {
    pub fn advance(&mut self, now: u64, input: Input, covered: bool) -> Action {
        use Phase::*;
        if self.epoch != input.epoch || now.saturating_sub(self.last) > 150 {
            self.phase = Blocked;
        }
        self.epoch = input.epoch;
        self.last = now;
        let Some(stick) = input.stick.filter(|[x, y]| x.is_finite() && y.is_finite()) else {
            self.phase = Blocked;
            return Action::Hide;
        };
        let mag = stick[0].hypot(stick[1]);
        let neutral = mag < 0.15;
        match &mut self.phase {
            Blocked => {
                if neutral {
                    self.phase = Idle;
                }
            }
            Idle => {
                if mag >= 0.25 {
                    self.phase = Aiming { start: now, preview: now, previous: stick, released: None };
                    return Action::Preview(stick);
                }
            }
            Aiming { start, preview, previous, released } => {
                if neutral {
                    let since = *released.get_or_insert(now);
                    if since - *start < 80 {
                        self.phase = Blocked;
                    } else if now - since >= 45 {
                        self.phase = Closing(now);
                        return Action::CloseEyes;
                    } else {
                        return Action::Keep;
                    }
                } else {
                    *released = None;
                    // Ignore the spring's fast return through shorter distances.
                    // A deliberate reduction settles and gets a new preview.
                    let settling = previous[0].hypot(previous[1]) - mag > 0.09;
                    *previous = stick;
                    if !settling && mag >= 0.2 && now - *preview >= 55 {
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
    fn blink_requires_own_ack_and_two_new_frames_after_the_move() {
        let mut b = Blink::default();
        b.close(10);
        let old = b.token(15).unwrap();
        b.cancel();
        b.close(60);
        let token = b.token(70).unwrap();
        b.submitted(old, 3);
        assert!(!b.covered(75));
        b.submitted(token, 5);
        assert!(b.covered(80));
        b.moved(85);
        b.cancel();
        b.submitted(token, 5);
        b.submitted(token, 6);
        b.submitted(token, 6);
        assert_eq!(b.token(190), Some(token));
        b.submitted(token, 7);
        assert_eq!(b.token(200), None);
        b.close(500);
        assert!(b.token(800).is_none());
    }
    fn sample(axis: f32) -> Input {
        Input { stick: Some([0., axis]), ..Input::default() }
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
    fn full_circle_head_relative_distance() {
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
