//! Walking and deliberate short vaults. Metres, world Z up. Sampled rays approximate the
//! sweep of the game's character controller and may miss thin obstacles.

type Point = [f32; 3];
const RADIUS: f32 = 0.32; // native_tweaks.rs: standing capsule (0.25) and contact offset (0.07).
const HEAD: f32 = 1.85;
const STEP: f32 = 0.27;
const SPACING: f32 = 0.22; // Less than the run of a typical stair tread.
const WALK_LIMIT: f32 = 12.05; // 12 m plus allowance for sway on release.
const PREVIEW_BUDGET: usize = 300;
const JUMP_RISE: f32 = 1.0;
const MAX_GAP: f32 = 1.25;

enum Reject {
    Invalid,
    Blocked(f32), // Distance along the requested direction.
}
use Reject::{Blocked, Invalid};

/// `origin` is the player's feet. `ray` probes static ground when the flag is
/// true and blockers otherwise. A missing floor or failed query always cancels.
/// Repeat this check on release, even if the preview was valid.
pub fn landing(origin: Point, delta: [f32; 2], ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>) -> Option<Point> {
    probe(origin, delta, false, ray).ok()
}

/// Walking preview only. Back up along the same line at the first obstruction.
/// Every candidate needs a complete check. Never retry a failed physics query
/// or shorten a previously displayed target when the stick is released.
pub fn assisted_landing(
    origin: Point,
    mut delta: [f32; 2],
    mut ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>,
) -> Option<Point> {
    let mut budget = PREVIEW_BUDGET;
    let mut limited = |a, b, floor| {
        budget = budget.checked_sub(1).ok_or(())?;
        ray(a, b, floor)
    };
    for _ in 0..4 {
        match probe(origin, delta, false, &mut limited) {
            Ok(point) => return Some(point),
            Err(Invalid) => return None,
            Err(Blocked(at)) => {
                let length = delta[0].hypot(delta[1]);
                let next = (at - RADIUS).min(length) - 0.02;
                if next < 0.20 {
                    return None;
                }
                delta = delta.map(|v| v * (next / length));
            }
        }
    }
    None
}

/// Only for an explicit jump request. Test room to rise, clear the obstacle
/// and descend. The path is a clearance envelope, never a camera animation.
pub fn jump_landing(origin: Point, delta: [f32; 2], ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>) -> Option<Point> {
    probe(origin, delta, true, ray).ok()
}

fn probe(
    origin: Point,
    delta: [f32; 2],
    jump: bool,
    mut ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>,
) -> Result<Point, Reject> {
    let [dx, dy] = delta;
    let distance = dx.hypot(dy);
    let range = if jump { 0.35..=5.05 } else { 0.20..=WALK_LIMIT };
    if !origin.iter().all(|v| v.is_finite()) || !range.contains(&distance) {
        return Err(Invalid);
    }
    let [x, y, z] = origin;
    let (tx, ty) = (x + dx, y + dy);
    let (fx, fy) = (RADIUS * dx / distance, RADIUS * dy / distance);

    // A clear scan can be part of a jump gap. Failed or corrupt queries
    // must cancel the entire request, even in mid-air.
    let mut floor = |px, py, base: f32, reach: f32| {
        let Some(hit) = ray([px, py, base + reach], [px, py, base - reach], true).map_err(|_| Invalid)? else {
            return Ok(None);
        };
        if !hit.iter().all(|v| v.is_finite())
            || (hit[0] - px).abs() > 0.02
            || (hit[1] - py).abs() > 0.02
            || (hit[2] - base).abs() > reach + 0.01
        {
            return Err(Invalid);
        }
        Ok(Some(hit[2]))
    };
    // Previous teleports leave a little clearance above the ground. Use
    // the actual tread so a first step down doesn't inherit that height.
    // Allow extra clearance *below* a grounded player on a ramp or curb.
    let z = if jump {
        floor(x, y, z, 0.15)?
    } else {
        floor(x, y, z - 0.08, 0.23)?
    }
    .ok_or(Invalid)?;
    let count = (distance / SPACING).ceil() as usize;
    let step = distance / count as f32;
    let mut heights = [z; (WALK_LIMIT / SPACING) as usize + 2];
    let (mut rise, mut fall, mut gap) = (0.0f32, 0.0f32, 0.0);
    for n in 1..=count {
        let t = n as f32 / count as f32;
        let (px, py) = (x + dx * t, y + dy * t);
        if jump {
            match floor(px, py, z, JUMP_RISE + 0.08)? {
                Some(h) if (h - z).abs() <= JUMP_RISE => heights[n] = h,
                // Count the interval to the far edge too.
                None if n < count && gap + 2.0 * step <= MAX_GAP => gap += step,
                _ => return Err(Invalid),
            }
        } else {
            let prev = heights[n - 1];
            let at = step * n as f32;
            heights[n] = floor(px, py, prev, 0.4)?.ok_or(Blocked(at))?;
            let dz = heights[n] - prev;
            // Bound the grade over every sub-run, allowing one riser of
            // quantisation. A level approach can't buy extra climbing height.
            rise = (rise + dz - 0.70 * step).max(0.0);
            fall = (fall - dz - 0.70 * step).max(0.0);
            if dz.abs() > STEP || rise.max(fall) > 0.19 {
                return Err(Blocked(at));
            }
        }
    }
    let ground = heights[count];

    // The capsule can span two stair risers. Verify a real tread between
    // them rather than treating a single high ledge as two small steps.
    let rim = [(fx, fy), (-fx, -fy), (-fy, fx), (fy, -fx), (0.0, 0.0)];
    let mut support = [ground; 5];
    for (i, (u, v)) in rim[..4].iter().copied().enumerate() {
        let h = floor(tx + u, ty + v, ground, 0.45)?.ok_or(Blocked(distance))?;
        if (h - ground).abs() > STEP {
            let mid = floor(tx + u * 0.5, ty + v * 0.5, ground, 0.3)?.ok_or(Blocked(distance))?;
            if (mid - ground).abs() > STEP || (mid - h).abs() > STEP {
                return Err(Blocked(distance));
            }
        }
        support[i] = h;
    }

    let mut clear = |a: Point, b: Point| {
        if let Some(hit) = ray(a, b, false).map_err(|_| Invalid)? {
            if (0..3).any(|i| !(a[i].min(b[i]) - 0.02..=a[i].max(b[i]) + 0.02).contains(&hit[i])) {
                return Err(Invalid);
            }
            return Err(Blocked(((hit[0] - x) * dx + (hit[1] - y) * dy) / distance));
        }
        Ok(())
    };
    let apex = z + JUMP_RISE + 0.08;
    // Overhangs and low beams can lie between the longitudinal rays.
    for i in (1..count).step_by(2) {
        let t = i as f32 / count as f32;
        let base = if jump { apex } else { heights[i] };
        let at = |h| [x + dx * t, y + dy * t, base + h];
        clear(at(0.10), at(HEAD))?;
    }
    for ((u, v), h) in rim.into_iter().zip(support) {
        let top = if jump { apex } else { ground.max(h) };
        let at = |height| [tx + u, ty + v, height];
        clear(at(h + 0.10), at(top + HEAD))?;
        if jump {
            clear([x + u, y + v, z + 0.10], [x + u, y + v, apex + HEAD])?;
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
        let b = [x + dx * t, y + dy * t, if jump { apex } else { heights[n] }];
        for side in [0.0, -1.0, 1.0] {
            for h in [if jump { 0.0 } else { 0.30 }, 1.0, HEAD] {
                let lane = |p: Point| [p[0] - fy * side, p[1] + fx * side, p[2] + h];
                if n != count {
                    clear(lane(a), lane(b))?;
                    continue;
                }
                // A circumscribed octagon keeps the shoulder clearance but
                // doesn't clip distant door jambs with rectangular corners.
                let inset = std::f32::consts::SQRT_2 - 1.0;
                let tip = [tx + fx, ty + fy, b[2].max(support[0]) + h];
                let corner = |s: f32| [tip[0] - fy * inset * s, tip[1] + fx * inset * s, tip[2]];
                if side == 0.0 {
                    clear(lane(a), tip)?;
                    clear(corner(-1.0), corner(1.0))?;
                } else {
                    let edge = lane([tx + inset * fx, ty + inset * fy, b[2]]);
                    clear(lane(a), edge)?;
                    clear(edge, corner(side))?;
                }
            }
        }
        a = b;
    }
    Ok([tx, ty, ground + 0.04])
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
        assert!(queries <= if length <= 5.0 { 115 } else { 235 });
        result.ok()
    }

    #[test]
    fn ascends_and_descends_full_staircases_and_sloped_landings() {
        for sign in [-1.0, 1.0] {
            for meters in [2.0, 3.5, 5.0, 12.0] {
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
        for curb in [-0.26, 0.26] {
            assert!(traverse(false, 2.0, |x| Some(if x > 1.0 { curb } else { 0.0 })).is_some());
        }
    }

    #[test]
    fn walking_range_and_grounded_foot_clearance_do_not_extend_jump_range() {
        let flat = |a: Point, b: Point, floor: bool| Ok((floor && b[2] <= 0.0 && a[2] >= 0.0).then_some([a[0], a[1], 0.0]));
        for meters in [0.20, 5.1, 12.0, WALK_LIMIT] {
            assert_eq!(assisted_landing([0., 0., 0.25], [meters, 0.], flat), Some([meters, 0., 0.04]));
            assert!(jump_landing([0.; 3], [meters, 0.], flat).is_none());
        }
        assert!(assisted_landing([0.; 3], [12.06, 0.], flat).is_none());
        assert!(assisted_landing([0., 0., 0.40], [3., 0.], flat).is_none());
    }

    #[test]
    fn preview_stops_before_walls_in_every_direction_and_release_never_retargets() {
        for degrees in 0..360 {
            let (x, y) = (degrees as f32).to_radians().sin_cos();
            let along = |a: Point| x * a[0] + y * a[1];
            let wall = |distance: f32| {
                move |a: Point, b: Point, floor: bool| {
                    if floor {
                        return Ok(Some([a[0], a[1], 0.0]));
                    }
                    if along(a) < distance && along(b) >= distance {
                        let t = (distance - along(a)) / (along(b) - along(a));
                        return Ok(Some(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)));
                    }
                    Ok(None)
                }
            };
            let delta = [12.0 * x, 12.0 * y];
            let dest = assisted_landing([0.; 3], delta, wall(3.0)).unwrap();
            assert!((2.60..2.68).contains(&along(dest)));
            assert!((dest[0] * y - dest[1] * x).abs() < 0.001);
            assert!(landing([0.; 3], delta, wall(3.0)).is_none());
            let exact = [dest[0], dest[1]];
            assert_eq!(landing([0.; 3], exact, wall(3.0)), Some(dest));
            assert!(landing([0.; 3], exact, wall(2.0)).is_none());
        }
    }

    #[test]
    fn preview_stops_at_first_drop_even_if_far_side_is_supported() {
        for drop in [None, Some(-0.35), Some(0.35)] {
            let rays = |a: Point, _, floor: bool| {
                let ground = if (4.0..6.0).contains(&a[0]) { drop } else { Some(0.0) };
                Ok(if floor { ground.map(|z| [a[0], a[1], z]) } else { None })
            };
            let [x, y, _] = assisted_landing([0.; 3], [12., 0.], rays).unwrap();
            assert!((3.2..4.0 - RADIUS).contains(&x));
            assert!(landing([0.; 3], [x, y], rays).is_some());
            assert!(landing([0.; 3], [12., 0.], rays).is_none());
        }
    }

    #[test]
    fn malformed_or_failed_query_cancels_preview_even_after_a_shortening() {
        for failure in [Err(()), Ok(Some([f32::NAN; 3])), Ok(Some([500., 0., 0.]))] {
            let mut errors = 0;
            let dest = assisted_landing([0.; 3], [12., 0.], |a, _, floor| {
                assert_eq!(errors, 0, "query after a physics error");
                if floor {
                    return Ok((a[0] < 4.).then_some([a[0], a[1], 0.]));
                }
                errors += 1;
                failure
            });
            assert_eq!(errors, 1);
            assert!(dest.is_none());
        }
    }

    #[test]
    fn preview_caps_cost_even_when_each_new_endpoint_is_blocked() {
        let mut queries = 0;
        let point = assisted_landing([0.; 3], [12., 0.], |a, b, floor| {
            queries += 1;
            if floor {
                return Ok(Some([a[0], a[1], 0.]));
            }
            Ok((b[0] - a[0] > 10.).then_some(b))
        });
        assert!(point.is_none());
        assert_eq!(queries, PREVIEW_BUDGET);
    }

    #[test]
    fn round_front_avoids_false_door_jamb_hits_but_blocks_the_shoulder() {
        let jamb = |at: f32| {
            landing([0.; 3], [2.0, 0.0], |a, b, floor| {
                if floor {
                    return Ok(Some([a[0], a[1], 0.]));
                }
                Ok((a[1] > 0.30 && b[1] > 0.30 && a[0] < at && b[0] >= at).then_some([at, a[1], a[2]]))
            })
        };
        assert!(jamb(2.26).is_some());
        assert!(jamb(1.95).is_none());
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
            assert!(queries <= 62);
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
        for delta in [[0.0; 2], [0.19, 0.0], [12.0, 2.0], [f32::NAN, 0.0], [0.0, f32::INFINITY]] {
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
