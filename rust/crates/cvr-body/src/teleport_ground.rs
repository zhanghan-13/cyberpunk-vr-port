//! Walking and deliberate short vaults. Metres, world Z up. Sampled rays approximate the
//! sweep of the game's character controller and may miss thin obstacles.

type Point = [f32; 3];
const RADIUS: f32 = 0.32; // native_tweaks.rs: standing capsule (0.25) and contact offset (0.07).
const HEAD: f32 = 1.85;
const STEP: f32 = 0.23;
const SPACING: f32 = 0.22; // Less than the run of a typical stair tread.
const JUMP_RISE: f32 = 1.0;
const MAX_GAP: f32 = 1.25;

/// `origin` is the player's feet. `ray` probes static ground when the flag is
/// true and blockers otherwise. A missing floor or failed query always cancels.
/// Repeat this check on release, even if the preview was valid.
pub fn landing(origin: Point, delta: [f32; 2], ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>) -> Option<Point> {
    probe(origin, delta, false, ray)
}

/// Only for an explicit jump request. Test room to rise, clear the obstacle
/// and descend. The path is a clearance envelope, never a camera animation.
pub fn jump_landing(origin: Point, delta: [f32; 2], ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>) -> Option<Point> {
    probe(origin, delta, true, ray)
}

fn probe(
    origin: Point,
    delta: [f32; 2],
    jump: bool,
    mut ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>,
) -> Option<Point> {
    let [dx, dy] = delta;
    let distance = (dx * dx + dy * dy).sqrt();
    // The preview is 0.4–5 m. On release the feet can shift a few cm,
    // and subtracting world coordinates several km from zero loses precision.
    if !origin.iter().all(|v| v.is_finite()) || !(0.35..=5.05).contains(&distance) {
        return None;
    }
    let [x, y, z] = origin;
    let (tx, ty) = (x + dx, y + dy);
    let (fx, fy) = (RADIUS * dx / distance, RADIUS * dy / distance);

    // A clear scan can be part of a jump gap. Failed or corrupt queries
    // must cancel the entire request, even in mid-air.
    let mut floor = |px, py, base: f32, reach: f32| {
        let Some(hit) = ray([px, py, base + reach], [px, py, base - reach], true)? else {
            return Ok(None);
        };
        if !hit.iter().all(|v| v.is_finite())
            || (hit[0] - px).abs() > 0.02
            || (hit[1] - py).abs() > 0.02
            || (hit[2] - base).abs() > reach + 0.01
        {
            return Err(());
        }
        Ok(Some(hit[2]))
    };
    // Previous teleports leave a little clearance above the ground. Use
    // the actual tread so a first step down doesn't inherit that height.
    let z = floor(x, y, z, 0.15).ok()??;
    let count = (distance / SPACING).ceil() as usize;
    let step = distance / count as f32;
    let mut heights = [z; 24]; // ceil(5.05 / SPACING) plus the origin
    let (mut rise, mut fall, mut gap) = (0.0f32, 0.0f32, 0.0);
    for n in 1..=count {
        let t = n as f32 / count as f32;
        let (px, py) = (x + dx * t, y + dy * t);
        if jump {
            match floor(px, py, z, JUMP_RISE + 0.08).ok()? {
                Some(h) if (h - z).abs() <= JUMP_RISE => heights[n] = h,
                // Count the interval to the far edge too.
                None if n < count && gap + 2.0 * step <= MAX_GAP => gap += step,
                _ => return None,
            }
        } else {
            let prev = heights[n - 1];
            heights[n] = floor(px, py, prev, 0.4).ok()??;
            let dz = heights[n] - prev;
            // Bound the grade over every sub-run, allowing one riser of
            // quantisation. A level approach can't buy extra climbing height.
            rise = (rise + dz - 0.70 * step).max(0.0);
            fall = (fall - dz - 0.70 * step).max(0.0);
            if dz.abs() > STEP || rise.max(fall) > 0.19 {
                return None;
            }
        }
    }
    let ground = heights[count];

    // The capsule can span two stair risers. Verify a real tread between
    // them rather than treating a single high ledge as two small steps.
    let rim = [(fx, fy), (-fx, -fy), (-fy, fx), (fy, -fx), (0.0, 0.0)];
    let mut support = [ground; 5];
    for (i, (u, v)) in rim[..4].iter().copied().enumerate() {
        let h = floor(tx + u, ty + v, ground, 0.45).ok()??;
        if (h - ground).abs() > STEP {
            let mid = floor(tx + u * 0.5, ty + v * 0.5, ground, 0.3).ok()??;
            if (mid - ground).abs() > STEP || (mid - h).abs() > STEP {
                return None;
            }
        }
        support[i] = h;
    }

    let apex = z + JUMP_RISE + 0.08;
    // Overhangs and low beams can lie between the longitudinal rays.
    for i in (1..count).step_by(2) {
        let t = i as f32 / count as f32;
        let base = if jump { apex } else { heights[i] };
        let at = |h| [x + dx * t, y + dy * t, base + h];
        if ray(at(0.10), at(HEAD), false).ok()?.is_some() {
            return None;
        }
    }
    for ((u, v), h) in rim.into_iter().zip(support) {
        let top = if jump { apex } else { ground.max(h) };
        let at = |height| [tx + u, ty + v, height];
        if ray(at(h + 0.10), at(top + HEAD), false).ok()?.is_some() {
            return None;
        }
        if jump && ray([x + u, y + v, z + 0.10], [x + u, y + v, apex + HEAD], false).ok()?.is_some() {
            return None;
        }
    }

    // Trace three lanes along the ground profile. Subdivide irregular
    // flights at most every four samples so a landing between ramps can't
    // hide a wall below a single straight origin-to-destination ray.
    let straight = jump
        || (1..count).all(|i| {
            let expected = z + (ground - z) * i as f32 / count as f32;
            (heights[i] - expected).abs() < 0.12
        });
    let stride = if straight { count } else { 4 };
    let mut a = [x, y, if jump { apex } else { z }];
    for i in (0..count).step_by(stride) {
        let n = (i + stride).min(count);
        let t = n as f32 / count as f32;
        let mut b = [x + dx * t, y + dy * t, if jump { apex } else { heights[n] }];
        if n == count {
            b = [tx + fx, ty + fy, b[2].max(support[0])];
        }
        for side in [0.0, -1.0, 1.0] {
            for h in [if jump { 0.0 } else { 0.30 }, 1.0, HEAD] {
                let lane = |p: Point| [p[0] - fy * side, p[1] + fx * side, p[2] + h];
                if ray(lane(a), lane(b), false).ok()?.is_some() {
                    return None;
                }
            }
        }
        a = b;
    }
    Some([tx, ty, ground + 0.04])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terrain(height: impl Fn(f32, f32) -> Option<f32>) -> Option<Point> {
        landing([0.0; 3], [2.0, 0.0], |[x, y, _], _, floor| {
            Ok(if floor { height(x, y).map(|z| [x, y, z]) } else { None })
        })
    }

    // A vertical terrain profile solid below its surface. A high wall must
    // block a traversal ray even when its top is above the floor scan.
    fn traverse(jump: bool, length: f32, height: impl Fn(f32) -> Option<f32>) -> Option<Point> {
        let mut queries = 0;
        let result = probe([0.0, 0.0, 0.04], [length, 0.0], jump, |a, b, floor| {
            queries += 1;
            if floor {
                return Ok(height(a[0]).filter(|z| (b[2]..=a[2]).contains(z)).map(|z| [a[0], a[1], z]));
            }
            for j in 0..=500 {
                let t = j as f32 / 500.0;
                let x = a[0] + (b[0] - a[0]) * t;
                let z = a[2] + (b[2] - a[2]) * t;
                if height(x).is_some_and(|ground| z <= ground) {
                    return Ok(Some([x, a[1], z]));
                }
            }
            Ok(None)
        });
        assert!(queries <= 102);
        result
    }

    #[test]
    fn ascends_and_descends_full_staircases_and_sloped_landings() {
        for sign in [-1.0, 1.0] {
            for meters in [2.0, 3.5, 5.0] {
                for (run, rise) in [(0.26, 0.18), (0.28, 0.18), (0.30, 0.20)] {
                    for offset in [0.0, 0.1, 0.2] {
                        let stairs = |x: f32| sign * ((x + offset) / run).floor() * rise;
                        let target = traverse(false, meters, |x| Some(stairs(x))).unwrap();
                        assert_eq!(target[2], stairs(meters) + 0.04);
                    }
                }
                let ramp = |x: f32| Some(sign * (x - 0.8).clamp(0.0, 3.0) * 0.55);
                assert!(traverse(false, meters, ramp).is_some());
            }
        }
    }

    #[test]
    fn explicit_jump_clears_a_low_wall_or_short_gap_and_can_land_on_a_ledge() {
        let wall = |x: f32| Some(if (0.9..1.3).contains(&x) { 0.85 } else { 0.0 });
        let gap = |x: f32| (!(0.9..1.8).contains(&x)).then_some(0.0);
        assert!(traverse(false, 3.0, wall).is_none());
        assert!(traverse(false, 3.0, gap).is_none());
        assert!(traverse(true, 3.0, wall).is_some());
        assert!(traverse(true, 3.0, gap).is_some());
        for dz in [-0.9, 0.9] {
            let ledge = |x| Some(if x > 0.8 { dz } else { 0.0 });
            assert!(traverse(false, 2.0, ledge).is_none());
            assert_eq!(traverse(true, 2.0, ledge).unwrap()[2], dz + 0.04);
        }
    }

    #[test]
    fn jump_refuses_high_walls_long_gaps_missing_lips_and_excess_drop() {
        assert!(traverse(true, 3.0, |x| Some(if (1.0..1.2).contains(&x) { 3.0 } else { 0.0 })).is_none());
        assert!(traverse(true, 4.0, |x| (!(1.0..2.5).contains(&x)).then_some(0.0)).is_none());
        assert!(traverse(true, 3.0, |x| (x < 3.1).then_some(0.0)).is_none());
        assert!(traverse(true, 3.0, |x| Some(if x > 2.5 { -1.5 } else { 0.0 })).is_none());
    }

    #[test]
    fn jump_checks_takeoff_apex_shoulders_and_descent() {
        for (x, y, z) in [(0.0, 0.0, 2.2), (1.5, 0.0, 2.4), (1.5, RADIUS, 1.08), (3.0, 0.0, 2.1)] {
            let dest = jump_landing([0.0; 3], [3.0, 0.0], |a, b, floor| {
                if floor {
                    return Ok(Some([a[0], a[1], 0.0]));
                }
                let hit = a[0] <= x + 0.24 && b[0] >= x - 0.24 && (a[1] - y).abs() < 0.03 && a[2] <= z + 0.01 && b[2] >= z - 0.01;
                Ok(hit.then_some([x, y, z]))
            });
            assert!(dest.is_none(), "obstacle at {x} {y} {z}");
        }
    }

    #[test]
    fn broken_jump_probe_is_never_interpreted_as_a_clear_gap() {
        for failure in [Err(()), Ok(Some([f32::NAN; 3])), Ok(Some([1.0, 0.0, 5.0]))] {
            let dest = jump_landing([0.0; 3], [2.0, 0.0], |a, _, floor| {
                if floor && (a[0] - 1.0).abs() < 0.01 {
                    return failure;
                }
                Ok(floor.then_some([a[0], a[1], 0.0]))
            });
            assert!(dest.is_none());
        }
    }

    #[test]
    fn accepts_small_steps_and_walkable_grades() {
        assert_eq!(
            terrain(|x, _| Some(if x > 1.0 { 0.18 } else { 0.0 })),
            Some([2.0, 0.0, 0.18 + 0.04])
        );
        assert!(terrain(|x, _| Some(-0.25 * x)).is_some());
    }

    #[test]
    fn supports_backsteps_and_diagonals_with_bounded_cost() {
        for delta in [[0.0, -0.4], [-3.0, 4.0]] {
            let mut queries = 0;
            let dest = landing([5.0, 6.0, 7.0], delta, |[x, y, _], _, floor| {
                queries += 1;
                Ok(floor.then_some([x, y, 7.0]))
            });
            assert_eq!(dest, Some([5.0 + delta[0], 6.0 + delta[1], 7.04]));
            assert!(queries <= 53);
        }
    }

    #[test]
    fn rejects_gaps_steep_grades_and_unsupported_edges() {
        assert!(terrain(|x, _| (!(0.6..1.3).contains(&x)).then_some(0.0)).is_none());
        assert!(terrain(|x, _| Some(if x > 1.0 { -0.35 } else { 0.0 })).is_none());
        assert!(terrain(|x, _| Some(0.8 * x)).is_none());
        assert!(terrain(|_, y| (y < 0.2).then_some(0.0)).is_none());
    }

    #[test]
    fn rejects_low_ceiling_and_door_frames_including_a_door_closing_after_preview() {
        let check = |blocked: fn(Point, Point) -> bool| {
            landing([0.0; 3], [2.0, 0.0], |a, b, floor| {
                Ok(if floor {
                    Some([a[0], a[1], 0.0])
                } else {
                    blocked(a, b).then_some(a)
                })
            })
        };
        assert!(check(|_, _| false).is_some());
        assert!(check(|a, b| a[0] < 1.0 && b[0] > 1.0).is_none());
        assert!(check(|a, b| a[0] < 1.0 && b[0] > 1.0 && a[1] > 0.30).is_none());
        assert!(check(|a, b| a[0] == 2.0 && a[2] < 1.7 && b[2] > 1.7).is_none());
        assert!(check(|a, b| a[0] < 2.1 && b[0] > 2.1).is_none());
    }

    #[test]
    fn endpoint_recheck_survives_world_coordinate_rounding_and_head_sway() {
        for degrees in 0..360 {
            for range in [0.4, 5.0] {
                let (x, y) = (degrees as f32).to_radians().sin_cos();
                let start = [-2253., 752., 117.];
                let floor = |a: Point, _, ground: bool| Ok(ground.then_some([a[0], a[1], 117.]));
                let goal = landing(start, [x * range, y * range], floor).unwrap();
                let from = [start[0] + 0.01, start[1], start[2]];
                let checked = landing(from, [goal[0] - from[0], goal[1] - from[1]], floor).unwrap();
                assert!(crate::teleport::same_landing(start, from, goal, checked));
            }
        }
    }

    #[test]
    fn rejects_bad_inputs_and_failed_probes() {
        for delta in [[0.0; 2], [0.3, 0.0], [5.0, 1.0], [f32::NAN, 0.0], [0.0, f32::INFINITY]] {
            assert!(landing([0.0; 3], delta, |_, _, _| unreachable!()).is_none());
        }
        assert!(landing([f32::NAN; 3], [1.0; 2], |_, _, _| unreachable!()).is_none());
        assert!(terrain(|_, _| Some(f32::NAN)).is_none());
        assert!(landing([0.0; 3], [1.0; 2], |_, _, _| Err(())).is_none());
        assert!(landing([0.0; 3], [1.0; 2], |[x, y, _], _, floor| {
            if floor {
                Ok(Some([x, y, 0.0]))
            } else {
                Err(())
            }
        })
        .is_none());
    }
}
