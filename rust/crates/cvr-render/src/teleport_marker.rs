//! The game thread publishes a foot position. Present samples it once for both eyes.
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_AGE: Duration = Duration::from_millis(200);
const SIDES: usize = 24;
const RING_LINES: usize = SIDES + 2;
pub(crate) const MAX_LINES: usize = RING_LINES + 6;

#[derive(Clone, Copy)]
pub(crate) struct Marker {
    at: [f32; 3],
    direction: [f32; 3],
    pub valid: bool,
    updated: Instant,
}

static TARGET: Mutex<Option<Marker>> = Mutex::new(None);

/// Refresh while aiming. Clear on cancellation, release or a change of control context.
pub fn set_teleport_marker(point: Option<([f32; 3], bool, [f32; 3])>) {
    *TARGET.lock().unwrap_or_else(|e| e.into_inner()) =
        point
            .filter(|(at, _, dir)| at.iter().chain(dir).all(|v| v.is_finite()))
            .map(|(at, valid, direction)| Marker {
                at,
                valid,
                direction,
                updated: Instant::now(),
            });
}

pub(crate) fn current() -> Option<Marker> {
    let marker = *TARGET.try_lock().ok()?;
    marker.filter(|m| m.updated.elapsed() < MAX_AGE)
}

impl Marker {
    /// Keep an aiming cue within view when the ring is behind the player or
    /// directly below them. Camera metres, projected once per eye like the ring.
    pub fn cue(self, mut line: impl FnMut([f32; 3], [f32; 3])) {
        let point = |x, z| [x, 1.65, z - 0.39];
        if !self.valid {
            for d in [-0.04, 0.04] {
                line(point(-d, -0.04), point(d, 0.04));
            }
            return;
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
    pub fn lines(self, mut line: impl FnMut([f32; 3], [f32; 3])) {
        let [x, y, z] = self.at;
        let point = |dx, dy| [x + dx, y + dy, z + 0.02];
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
    fn both_shapes_are_closed_and_only_invalid_is_crossed_out() {
        for valid in [true, false] {
            let marker = Marker {
                at: [-1072.0, 417.0, 7.1],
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
        set_teleport_marker(Some(([1.0; 3], false, [0.; 3])));
        assert!(!current().unwrap().valid);
        set_teleport_marker(None);
        assert!(current().is_none());
        set_teleport_marker(Some(([f32::NAN; 3], true, [0.; 3])));
        assert!(current().is_none());
        set_teleport_marker(Some(([2.0; 3], true, [0.; 3])));
        TARGET.lock().unwrap().as_mut().unwrap().updated -= MAX_AGE;
        assert!(current().is_none());
        set_teleport_marker(None);
    }
}
