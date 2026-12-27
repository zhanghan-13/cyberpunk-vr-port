//! World-space controller arc. The first obstruction determines the requested
//! distance, not permission to move. Walking still needs a supported route.
type Point = [f32; 3];
const SPEED: f32 = 10.0;
const HALF_GRAVITY: f32 = 4.905;
const STEP: f32 = 0.075;

/// Stabilise the *request*, never a cached permission to teleport. Even when a
/// wrist tremor is filtered, ground and obstruction queries still run each time.
#[derive(Default)]
pub struct AimFilter {
    last: Option<(u64, Point, Point)>,
    target: Option<[f32; 2]>,
    extension: Option<u64>,
}

impl AimFilter {
    /// The small dead zone only belongs to requests that succeeded. A tiny
    /// correction from red to green has to reach the geometry check immediately.
    pub fn rejected(&mut self) {
        self.target = None;
        self.extension = None;
    }

    pub fn ray(&mut self, now: u64, hand: Point, direction: Point) -> (Point, Point) {
        let mut ray = (hand, direction);
        if let Some((at, p, d)) = self.last {
            let displacement = |a: Point, b: Point| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt();
            let dt = now.saturating_sub(at);
            let change = displacement(direction, d);
            if dt <= 110 && displacement(hand, p) < 0.08 && change < 0.065 {
                // Small movements near a surface get damping. A large sweep
                // or snap turn immediately follows the new hand pose.
                let weight = (dt as f32 / 110. + change * 10.).clamp(0.28, 1.);
                let blend = |a: Point, b: Point| core::array::from_fn(|i| a[i] + weight * (b[i] - a[i]));
                let dir: Point = blend(d, direction);
                let norm = dir.iter().map(|v| v * v).sum::<f32>().sqrt();
                ray = (blend(p, hand), dir.map(|v| v / norm));
            } else {
                self.target = None;
                self.extension = None;
            }
        }
        self.last = Some((now, ray.0, ray.1));
        ray
    }

    pub fn request(&mut self, now: u64, delta: [f32; 2]) -> [f32; 2] {
        if let Some([x, y]) = self.target {
            let [u, v] = delta;
            let before = x.hypot(y);
            let after = u.hypot(v);
            let along = x * u + y * v;
            // Sliding past a wall edge can expose a distant floor for one
            // sample. Only debounce an extension, never a nearer obstruction.
            if after > before + 0.7 && along > before * after * 0.998 {
                let first = *self.extension.get_or_insert(now);
                if now.saturating_sub(first) < 60 {
                    return [x, y];
                }
            } else if (x - u).hypot(y - v) < 0.026 {
                self.extension = None;
                return [x, y];
            }
        }
        self.extension = None;
        self.target = Some(delta);
        delta
    }
}

pub struct Arc {
    pub hand: Point,
    pub target: Point,
    seconds: f32,
}

impl Arc {
    /// Keep the curve attached to the ring when the walking check moves it closer.
    pub fn lift(&self, dest: Point) -> f32 {
        let distance = |p: Point| (p[0] - self.hand[0]).hypot(p[1] - self.hand[1]);
        let fraction = (distance(dest) / distance(self.target).max(0.01)).min(1.);
        HALF_GRAVITY * (self.seconds * fraction).powi(2)
    }
}

pub fn trace(
    feet: Point,
    hand: Point,
    dir: Point,
    limit: f32,
    mut cast: impl FnMut(Point, Point) -> Result<Option<Point>, ()>,
) -> Option<Arc> {
    let radius = |p: Point| (p[0] - feet[0]).hypot(p[1] - feet[1]);
    if !feet.iter().chain(&hand).all(|v| v.is_finite())
        || !(0.99..=1.01).contains(&dir.iter().map(|v| v * v).sum::<f32>())
        || !(2.0..=12.0).contains(&limit)
        || radius(hand) > 1.8
        || !(-0.25..=3.0).contains(&(hand[2] - feet[2]))
        || dir[2] > 0.75
    {
        return None;
    }
    let mut a = hand;
    for step in 1..=32 {
        let time = step as f32 * STEP;
        let mut b: Point = core::array::from_fn(|i| hand[i] + SPEED * time * dir[i]);
        b[2] -= HALF_GRAVITY * time * time;
        let mut fraction = 1.0;
        let at_limit = radius(b) >= limit;
        // Clip to the player's range circle, not a circle around the hand.
        let v: Point = core::array::from_fn(|i| b[i] - a[i]);
        let point = |t: f32| core::array::from_fn(|i| a[i] + v[i] * t);
        if at_limit {
            let (mut lo, mut hi) = (0., 1.);
            for _ in 0..12 {
                let mid = (lo + hi) * 0.5;
                if radius(point(mid)) <= limit {
                    lo = mid
                } else {
                    hi = mid
                }
            }
            fraction = lo;
            b = point(lo);
        }
        let hit = if fraction > 0.001 { cast(a, b).ok()? } else { None };
        if let Some(p) = hit {
            // Corrupt queries must not turn into a long blind teleport.
            let len2 = v.iter().map(|x| x * x).sum::<f32>();
            let t = (0..3).map(|i| (p[i] - a[i]) * v[i]).sum::<f32>() / len2;
            if !(-0.02..=fraction + 0.02).contains(&t) || !(0..3).all(|i| (p[i] - point(t)[i]).abs() <= 0.02) {
                return None;
            }
            fraction = t.clamp(0., fraction);
            b = point(fraction);
        }
        if hit.is_some() || at_limit || b[2] < feet[2] - 8. {
            return Some(Arc {
                hand,
                target: b,
                seconds: time - STEP * (1. - fraction),
            });
        }
        a = b;
    }
    None
}

/// Direction in the headset's horizontal plane for the off-screen cue.
pub fn cue(delta: [f32; 2], forward: [f32; 2], yaw: f32) -> Point {
    let Some([x, y]) = crate::teleport::offset([0., 1.], forward, yaw) else {
        return [0.; 3];
    };
    let [dx, dy] = delta;
    let k = 1.0 / (x.hypot(y) * dx.hypot(dy).max(0.01));
    [(dx * y - dy * x) * k, (dx * x + dy * y) * k, 0.]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejected_point_never_traps_a_small_valid_correction() {
        let mut f = AimFilter::default();
        let red = [0., 0.199];
        let green = [0., 0.220];
        assert_eq!(f.request(0, red), red);
        f.rejected();
        assert_eq!(f.request(33, green), green);
        assert_eq!(f.request(67, [0., 0.223]), green);
    }

    #[test]
    fn wall_edge_jitter_never_sticks_to_an_unseen_distant_floor() {
        let mut f = AimFilter::default();
        let hand = [-0.2, 0.3, 1.];
        let direction = [0., 1., 0.];
        f.ray(0, hand, direction);
        let (_, damped) = f.ray(33, hand, [0.01, 0.99995, 0.]);
        assert!(damped[0] > 0. && damped[0] < 0.006);
        let near = [0., 1.5];
        let far = [0., 9.0];
        assert_eq!(f.request(33, near), near);
        assert_eq!(f.request(68, [0.01, 1.51]), near);
        assert_eq!(f.request(101, far), near);
        assert_eq!(f.request(135, near), near);
        assert_eq!(f.request(170, far), near);
        assert_eq!(f.request(205, far), near);
        assert_eq!(f.request(240, far), far);
        assert_eq!(f.request(275, near), near);
        f.ray(300, hand, [1., 0., 0.]);
        assert_eq!(f.request(300, far), far);
    }

    fn floor(a: Point, b: Point) -> Result<Option<Point>, ()> {
        Ok((b[2] <= 0.).then(|| core::array::from_fn(|i| a[i] + (b[i] - a[i]) * a[2] / (a[2] - b[2]))))
    }

    #[test]
    fn controller_pitch_moves_the_target_continuously() {
        let mut last = 0.;
        for angle in -80..=40 {
            let (s, c) = (angle as f32).to_radians().sin_cos();
            let arc = trace([0.; 3], [-0.2, 0.3, 1.], [0., c, s], 12., floor).unwrap();
            assert!(arc.target[1] > last);
            assert!((arc.target[0] + 0.2).abs() < 0.001 && arc.target[2].abs() < 0.001);
            assert!(arc.lift([0., 0.6, 0.]) <= arc.lift(arc.target));
            last = arc.target[1];
        }
        assert!(last > 10.);
    }

    #[test]
    fn range_and_obstacles_stop_the_arc_before_landing_checks() {
        let feet = [-2316., 73., 0.];
        let hand = [-2316.3, 73.4, 1.25];
        let d = [0., 1., 0.];
        let capped = trace(feet, hand, d, 2., floor).unwrap();
        let r = (capped.target[0] - feet[0]).hypot(capped.target[1] - feet[1]);
        assert!((1.999..=2.).contains(&r));
        let wall = trace(feet, hand, d, 12., |a, b| {
            Ok((b[1] >= 75.).then(|| core::array::from_fn(|i| a[i] + (b[i] - a[i]) * (75. - a[1]) / (b[1] - a[1]))))
        })
        .unwrap();
        assert!((wall.target[1] - 75.).abs() < 0.01 && wall.target[2] > 0.);
        assert!(trace(feet, hand, d, 12., |_, _| Err(())).is_none());
        assert!(trace(feet, hand, d, 12., |_, _| Ok(Some([32.; 3]))).is_none());
        assert!(trace(feet, [0.; 3], d, 12., floor).is_none());
        assert!(trace(feet, hand, [f32::NAN; 3], 12., floor).is_none());
        assert!(trace(feet, hand, [0., 0., 1.], 12., floor).is_none());
    }

    #[test]
    fn cue_tracks_controller_not_arming_stick() {
        assert_eq!(cue([-2., 0.], [0., 1.], 0.), [-1., 0., 0.]);
        let [x, y, _] = cue([-2., 0.], [0., 1.], std::f32::consts::FRAC_PI_2);
        assert!(x.abs() < 0.001 && y > 0.99);
    }
}
