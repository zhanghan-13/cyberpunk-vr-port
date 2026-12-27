//! Publish the whole preview at once so both eyes see the same path and landing.
use std::ffi::CStr;
use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_AGE: Duration = Duration::from_millis(200);
const SIDES: usize = 24;
const RING_LINES: usize = SIDES + 2;
const ARC_STEPS: usize = 32;
// Outline of one shoe in the landing plane, heel to toe. Mirror for the other foot.
const SOLE: [[f32; 2]; 10] = [
    [-0.027, -0.105],
    [0.027, -0.105],
    [0.035, -0.06],
    [0.026, -0.02],
    [0.043, 0.045],
    [0.035, 0.097],
    [0., 0.12],
    [-0.038, 0.105],
    [-0.045, 0.042],
    [-0.029, -0.04],
];
pub(crate) const MAX_LINES: usize = ARC_STEPS + RING_LINES + 6 + 2 * SOLE.len();
pub(crate) const CUE_DEPTH: f32 = 1.65;

#[derive(Clone, Copy)]
struct Path {
    start: [f32; 3],
    lift: f32,
    forward: [f32; 2],
    distance: [u8; 16],
}

impl Path {
    fn new(start: [f32; 3], lift: f32, meters: f32, forward: [f32; 2]) -> Option<Self> {
        if !start.iter().all(|p| p.is_finite()) || !lift.is_finite() || !meters.is_finite() || meters < 0.0 {
            return None;
        }
        // Format the feet-to-landing distance once, not the distance from
        // the launch point or the length of the parabolic path.
        let mut distance = [0; 16];
        write!(&mut distance[..15], "{meters:.1} m").ok()?;
        let length = forward[0].hypot(forward[1]);
        if !(0.5..=1.5).contains(&length) {
            return None;
        }
        Some(Self {
            start,
            lift,
            distance,
            forward: forward.map(|v| v / length),
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Marker {
    at: [f32; 3],
    direction: [f32; 3],
    path: Option<Path>,
    pub valid: bool,
    updated: Instant,
}

static TARGET: Mutex<Option<Marker>> = Mutex::new(None);

/// Refresh while aiming. Clear on cancellation, release or a change of control context.
pub fn set_teleport_marker(point: Option<([f32; 3], bool, [f32; 3])>) {
    let marker = point.and_then(|(at, valid, dir)| Marker::new(at, valid, dir, None));
    *TARGET.lock().unwrap_or_else(|e| e.into_inner()) = marker;
}

/// World-space launch and landing. The supplied lift multiplies t * (1 - t).
pub fn set_teleport_arc(start: [f32; 3], dest: [f32; 3], lift: f32, meters: f32, valid: bool, cue: [f32; 3], forward: [f32; 2]) {
    let marker = Path::new(start, lift, meters, forward).and_then(|path| Marker::new(dest, valid, cue, Some(path)));
    *TARGET.lock().unwrap_or_else(|e| e.into_inner()) = marker;
}

pub(crate) fn current() -> Option<Marker> {
    let marker = *TARGET.try_lock().ok()?;
    marker.filter(|m| m.updated.elapsed() < MAX_AGE)
}

impl Marker {
    fn new(at: [f32; 3], valid: bool, direction: [f32; 3], path: Option<Path>) -> Option<Self> {
        at.iter().chain(&direction).all(|v| v.is_finite()).then(|| Self {
            at,
            direction,
            path,
            valid,
            updated: Instant::now(),
        })
    }

    pub fn label_point(&self) -> [f32; 3] {
        [self.at[0], self.at[1], self.at[2] + 0.30]
    }

    pub fn distance(&self) -> Option<&CStr> {
        if !self.valid {
            return None;
        }
        CStr::from_bytes_until_nul(&self.path.as_ref()?.distance).ok()
    }

    /// The projection can clip each short segment at the camera plane.
    /// A broken path for rejected targets remains distinct without colour.
    pub fn arc(&self, mut line: impl FnMut([f32; 3], [f32; 3])) {
        let Some(path) = &self.path else { return };
        let mut prev = path.start;
        for i in 1..=ARC_STEPS {
            let t = i as f32 / ARC_STEPS as f32;
            let mut next = self.at;
            if i != ARC_STEPS {
                for (p, a) in next.iter_mut().zip(path.start) {
                    *p = a + (*p - a) * t;
                }
                next[2] += path.lift * t * (1.0 - t);
            }
            if self.valid || i % 3 != 0 {
                line(prev, next);
            }
            prev = next;
        }
    }

    /// Keep an aiming cue within view when the ring is behind the player or
    /// directly below them. Camera metres, projected once per eye like the ring.
    pub fn cue(&self, mut line: impl FnMut([f32; 3], [f32; 3])) {
        let point = |x, z| [x, CUE_DEPTH, z - 0.39];
        if !self.valid {
            for d in [-0.04, 0.04] {
                line(point(-d, -0.04), point(d, 0.04));
            }
            return;
        }
        if self.path.is_some() {
            return; // The arc and shoes are the guide, without a second HUD arrow.
        }
        let mut arrow = |start: f32, x: f32, z: f32| {
            let length = x.hypot(z);
            if length < 0.01 {
                return;
            }
            let (dx, dz) = (x / length, z / length);
            let reach = 0.055 + length.min(1.) * 0.06;
            let tip = point(start + reach * dx, reach * dz);
            line(point(start, 0.), tip);
            for d in [-0.020, 0.020] {
                line(tip, point(tip[0] - 0.03 * dx + d * dz, (reach - 0.03) * dz - d * dx));
            }
        };
        let [x, y, depth] = self.direction;
        arrow(0., x, y);
        // The separate arrow on the right always means depth, even for
        // a purely vertical swim.
        arrow(0.18, 0., depth);
    }

    /// A 36 cm ring in the horizontal plane. Cross it out on rejection, so colour is optional.
    pub fn lines(&self, mut line: impl FnMut([f32; 3], [f32; 3])) {
        let [x, y, z] = self.at;
        let point = |dx, dy| [x + dx, y + dy, z + 0.02];
        if let Some(path) = self.path.filter(|_| self.valid) {
            let [fx, fy] = path.forward;
            for side in [-1., 1.] {
                let shoe = |[x, y]: [f32; 2]| {
                    let x = side * (0.068 + x);
                    point(fy * x + fx * y, fy * y - fx * x)
                };
                let mut previous = shoe(SOLE[SOLE.len() - 1]);
                for sample in SOLE {
                    let next = shoe(sample);
                    line(previous, next);
                    previous = next;
                }
            }
        }
        let start = point(0.18, 0.0);
        let mut prev = start;
        for i in 1..SIDES {
            let (s, c) = (std::f32::consts::TAU * i as f32 / SIDES as f32).sin_cos();
            let next = point(0.18 * c, 0.18 * s);
            line(prev, next);
            prev = next;
        }
        line(prev, start);
        if !self.valid {
            for d in [-0.1, 0.1] {
                line(point(-0.1, d), point(0.1, -d));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_matches_the_requested_lift_landing_and_independent_player_distance() {
        let start = [0., 0., 3.];
        let dest = [4., 2., 1.];
        let marker = Marker::new(dest, true, [1., 0., -1.], Path::new(start, 4.0, 2.56, [0., 1.])).unwrap();
        assert_eq!(marker.distance().unwrap().to_bytes(), b"2.6 m");
        assert_eq!(marker.label_point(), [4., 2., 1.3]);
        let mut lines = Vec::new();
        marker.arc(|a, b| lines.push((a, b)));
        assert_eq!(lines.len(), ARC_STEPS);
        assert_eq!(lines[0].0, start);
        assert_eq!(lines[ARC_STEPS / 2].0, [2., 1., 3.]);
        assert_eq!(lines.last().unwrap().1, dest);
        assert!(lines.windows(2).all(|w| w[0].1 == w[1].0));
        marker.lines(|a, b| lines.push((a, b)));
        assert_eq!(lines.len(), ARC_STEPS + SIDES + 2 * SOLE.len());
        marker.cue(|a, b| lines.push((a, b)));
        assert!(lines.len() <= MAX_LINES);
    }

    #[test]
    fn rejected_arc_is_dashed_all_the_way_to_the_crossed_landing() {
        let dest = [0., -4., 0.];
        let marker = Marker::new(dest, false, [0.; 3], Path::new([0.; 3], 1.0, 4.0, [0., 1.])).unwrap();
        let mut lines = Vec::new();
        marker.arc(|a, b| lines.push((a, b)));
        assert!(marker.distance().is_none());
        assert_eq!(lines.len(), ARC_STEPS - ARC_STEPS / 3);
        assert_eq!(lines.last().unwrap().1, dest);
        assert_eq!(lines.windows(2).filter(|w| w[0].1 != w[1].0).count(), ARC_STEPS / 3);
    }

    #[test]
    fn both_shapes_are_closed_and_only_invalid_is_crossed_out() {
        for valid in [true, false] {
            let marker = Marker {
                at: [-1072.0, 417.0, 7.1],
                path: None,
                valid,
                direction: [0., 1., 0.],
                updated: Instant::now(),
            };
            let mut lines = Vec::new();
            marker.lines(|a, b| lines.push((a, b)));
            assert_eq!(lines.len(), if valid { SIDES } else { RING_LINES });
            for i in 0..SIDES {
                let [x, y, z] = lines[i].0;
                assert_eq!(lines[i].1, lines[(i + 1) % SIDES].0);
                assert!(((x + 1072.0).hypot(y - 417.0) - 0.18).abs() < 0.0002);
                assert!((z - 7.12).abs() < 0.0001);
            }
        }
    }

    #[test]
    fn offscreen_and_vertical_destinations_have_distinct_binocular_cues() {
        for (direction, valid, count) in [([0., 0., -1.], true, 3), ([-1., 0., 1.], true, 6), ([0., -1., 0.], false, 2)] {
            let m = Marker {
                at: [0.; 3],
                path: None,
                valid,
                direction,
                updated: Instant::now(),
            };
            let mut lines = Vec::new();
            m.cue(|a, b| lines.push((a, b)));
            assert_eq!(lines.len(), count);
            assert!(lines.iter().all(|(a, b)| a[1] == 1.65 && b[1] == 1.65));
            if valid {
                let (a, b) = lines[count - 3];
                assert!(a[0] > 0.15 && (b[2] - a[2]).signum() == direction[2]);
            }
            m.lines(|a, b| lines.push((a, b)));
            assert!(lines.len() <= MAX_LINES);
        }
    }

    #[test]
    fn cancelled_invalid_and_stale_publications_disappear() {
        set_teleport_arc([0.; 3], [1.; 3], 1., 1.7, true, [0.; 3], [0., 1.]);
        assert!(current().unwrap().path.is_some());
        set_teleport_marker(Some(([1.0; 3], false, [0.; 3])));
        assert!(!current().unwrap().valid);
        assert!(current().unwrap().distance().is_none());
        set_teleport_arc([0.; 3], [1.; 3], 1., 1.7, true, [0.; 3], [0., 1.]);
        set_teleport_marker(None);
        assert!(current().is_none());
        for (start, lift, meters) in [([f32::NAN; 3], 1., 2.), ([1.; 3], f32::INFINITY, 2.), ([1.; 3], 1., -1.)] {
            set_teleport_arc(start, [2.; 3], lift, meters, true, [0.; 3], [0., 1.]);
            assert!(current().is_none());
        }
        set_teleport_marker(Some(([f32::NAN; 3], true, [0.; 3])));
        assert!(current().is_none());
        set_teleport_marker(Some(([2.0; 3], true, [0.; 3])));
        TARGET.lock().unwrap().as_mut().unwrap().updated -= MAX_AGE;
        assert!(current().is_none());
        set_teleport_marker(None);
    }
}
