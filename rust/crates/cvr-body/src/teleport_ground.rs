//! Walking and deliberate short vaults. Metres, world Z up. Sampled rays approximate the
//! sweep of the game's character controller and may miss thin obstacles.

type Point = [f32; 3];
const CAPSULE: f32 = 0.25; // Standing radius in native_tweaks.rs.
const RADIUS: f32 = CAPSULE + 0.07; // Include the contact offset.
const CORNER: f32 = (std::f32::consts::SQRT_2 - 1.0) * RADIUS;
const HEAD: f32 = 1.85;
const STEP: f32 = 0.27;
const SPACING: f32 = 0.22; // Less than the run of a typical stair tread.
const WALK_LIMIT: f32 = 12.05; // 12 m plus allowance for sway on release.
const PREVIEW_BUDGET: usize = 300;
const JUMP_RISE: f32 = 1.0;
const MAX_GAP: f32 = 1.25;

/// A failed preview is distinct from a physics query which could not be trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LandingFailure {
    Range,
    Ground,
    Slope,
    Blocked,
    Clearance,
    Query,
    Budget,
}

#[derive(Clone, Copy)]
enum Reject {
    Abort(LandingFailure),
    Blocked(f32, f32, LandingFailure), // Distance to discontinuity and preceding floor height.
    Rim(f32, usize),                   // Height and index of unsupported perimeter sample.
    Contact(Point, LandingFailure),
}
use Reject::{Abort, Blocked, Contact, Rim};

impl Reject {
    fn failure(self) -> LandingFailure {
        match self {
            Abort(reason) | Blocked(_, _, reason) | Contact(_, reason) => reason,
            Rim(..) => LandingFailure::Ground,
        }
    }
}

/// `origin` is the player's feet. `ray` probes static ground when the flag is
/// true and blockers otherwise. A missing floor or failed query always cancels.
/// Repeat this check on release, even if the preview was valid.
pub fn landing(origin: Point, delta: [f32; 2], ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>) -> Option<Point> {
    probe(origin, delta, false, ray).ok()
}

/// Walking preview only. Fit a grazed doorway or stop short of the obstruction.
/// Every candidate needs a complete check. Never retry a failed physics query
/// or shorten a previously displayed target when the stick is released.
pub fn assisted_landing(origin: Point, delta: [f32; 2], ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>) -> Option<Point> {
    assisted_landing_result(origin, delta, ray).ok()
}

pub fn assisted_landing_result(
    origin: Point,
    delta: [f32; 2],
    mut ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>,
) -> Result<Point, LandingFailure> {
    let mut calls = 0;
    let result = preview(origin, delta, |a, b, floor| {
        calls += 1;
        if calls > PREVIEW_BUDGET {
            return Err(());
        }
        ray(a, b, floor)
    });
    if calls > PREVIEW_BUDGET {
        Err(LandingFailure::Budget)
    } else {
        result
    }
}

fn preview(
    origin: Point,
    mut delta: [f32; 2],
    mut limited: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>,
) -> Result<Point, LandingFailure> {
    let mut failure = None;
    for attempt in 0..3 {
        let obstruction = match probe(origin, delta, false, &mut limited) {
            Ok(point) => return Ok(point),
            Err(Abort(reason)) => return Err(reason),
            Err(reason) => reason,
        };
        failure.get_or_insert(obstruction.failure());
        if attempt == 2 {
            break;
        }
        let (stop, offset) = fit(origin, delta, obstruction, attempt == 0, &mut limited).map_err(|_| LandingFailure::Query)?;
        if let Some(candidate) = offset {
            match probe(origin, candidate, false, &mut limited) {
                Ok(point) => return Ok(point),
                Err(Abort(reason)) => return Err(reason),
                Err(_) => {}
            }
        }
        // The last safe few decimetres before a rim can be shorter than the
        // conservative setback. A short candidate still needs all five supports.
        let stop = if matches!(obstruction, Rim(_, 0)) && delta[0].hypot(delta[1]) > 0.23 {
            stop.max(0.22)
        } else {
            stop
        };
        if stop < 0.20 {
            break;
        }
        let scale = stop / delta[0].hypot(delta[1]);
        delta = delta.map(|v| v * scale);
    }
    Err(failure.unwrap_or(LandingFailure::Blocked))
}

// A centre hit alone understates the clearance needed at an oblique wall.
// Measure the four front vertices of the same octagon used by the exact sweep.
// These rays only nominate candidates. Even a perfect fit must pass probe().
fn fit(
    [x, y, feet]: Point,
    [dx, dy]: [f32; 2],
    reason: Reject,
    allow_offset: bool,
    mut ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>,
) -> Result<(f32, Option<[f32; 2]>), ()> {
    let length = dx.hypot(dy);
    let dir = [dx / length, dy / length];
    let depth = |p: Point| (p[0] - x) * dir[0] + (p[1] - y) * dir[1];
    let (z, fallback, mut center) = match reason {
        Abort(_) => return Err(()),
        Blocked(at, ground, _) => (ground + 0.7, at - RADIUS, true),
        Rim(ground, _) => (ground + 0.7, length - RADIUS, false),
        Contact(p, _) => {
            let side = ((p[1] - y) * dir[0] - (p[0] - x) * dir[1]).abs();
            let nose = (RADIUS + CORNER - side).clamp(CORNER, RADIUS);
            (p[2], depth(p) - nose, side < 0.02)
        }
    };
    let point = |[fx, fy]: [f32; 2], forward: f32, side: f32| [x + fx * forward - fy * side, y + fy * forward + fx * side, z];
    let mut stop = length;
    let mut nearest = length + RADIUS;
    let mut left = false;
    let mut right = false;
    for side in [0.0, -CORNER, CORNER, -RADIUS, RADIUS] {
        let nose = if side.abs() <= CORNER { RADIUS } else { CORNER };
        let a = point(dir, 0., side);
        let b = point(dir, length + nose, side);
        if let Some(p) = blocker(a, b, &mut ray)? {
            nearest = nearest.min(depth(p));
            stop = stop.min(depth(p) - nose);
            center |= side == 0.;
            left |= side > 0.;
            right |= side < 0.;
        }
    }
    // Never extend past a known hole or a hit between the sampled lanes.
    if !matches!(reason, Rim(..)) || !(left || right || center) {
        stop = stop.min(fallback);
    }
    // When aiming just short of an angled wall, only a corner may touch.
    // A continuation of that wall ahead is not an open doorway.
    if !center && left != right {
        center = blocker(point(dir, 0., 0.), point(dir, length + 1.25, 0.), &mut ray)?.is_some();
    }
    // A jamb can end anywhere along the angled face between vertices.
    // If the gap is too narrow, keep the entire nose in front of it.
    if !center {
        stop = stop.min(nearest - RADIUS);
    }
    stop -= 0.02;
    // A walkway edge can lack support without returning a horizontal hit.
    // Use the failed rim sample to move *away* from that edge.
    let side = match reason {
        Rim(_, 2) if !right => Some(1.0),
        Rim(_, 3) if !left => Some(-1.0),
        Contact(p, _) if !left && !right => {
            let across = (p[1] - y) * dir[0] - (p[0] - x) * dir[1];
            (across.abs() >= 0.15).then_some(across.signum())
        }
        _ if left != right && nearest <= length => Some(if left { 1.0 } else { -1.0 }),
        _ => None,
    };
    if let Some(side) = side.filter(|_| allow_offset && !center) {
        // A rim or headroom failure can precede the longitudinal sweep.
        // Never steer around a barrier in the original line of travel.
        for h in [0.30, 1., HEAD] {
            if blocker([x, y, feet + h], [x + dx, y + dy, feet + h], &mut ray)?.is_some() {
                return Ok((stop, None));
            }
        }
        // Only a shoulder clipped the jamb. Keep the range, steer away from
        // that side, and cheaply discard offsets which still clip the jamb.
        for shift in [0.10, 0.15, 0.20, 0.25, 0.30, 0.36] {
            if shift > length * 0.35 {
                break;
            }
            let along = (length * length - shift * shift).sqrt();
            let delta = [dir[0] * along + dir[1] * shift * side, dir[1] * along - dir[0] * shift * side];
            let heading = delta.map(|v| v / length);
            if let Rim(ground, _) = reason {
                let [px, py, _] = point(heading, length, side * RADIUS);
                if floor_hit(px, py, ground, 0.45, &mut ray)?.is_none() {
                    continue;
                }
            }
            let shoulder = point(heading, length + CORNER, side * RADIUS);
            let corner = point(heading, length + RADIUS, side * CORNER);
            let start = point(heading, 0., side * RADIUS);
            let inner = point(heading, 0., side * CAPSULE);
            if shoulder_hit(start, shoulder, Some(inner), &mut ray)?.is_none() && blocker(shoulder, corner, &mut ray)?.is_none() {
                return Ok((stop, Some(delta)));
            }
        }
    }
    Ok((stop, None))
}

fn floor_hit(
    x: f32,
    y: f32,
    base: f32,
    reach: f32,
    mut ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>,
) -> Result<Option<f32>, ()> {
    let Some(hit) = ray([x, y, base + reach], [x, y, base - reach], true)? else {
        return Ok(None);
    };
    if !hit.iter().all(|v| v.is_finite()) || (hit[0] - x).abs() > 0.02 || (hit[1] - y).abs() > 0.02 || (hit[2] - base).abs() > reach + 0.01
    {
        return Err(());
    }
    Ok(Some(hit[2]))
}

fn blocker(a: Point, b: Point, mut ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>) -> Result<Option<Point>, ()> {
    let hit = ray(a, b, false)?;
    if hit.is_some_and(|p| (0..3).any(|i| !(a[i].min(b[i]) - 0.02..=a[i].max(b[i]) + 0.02).contains(&p[i]))) {
        return Err(());
    }
    Ok(hit)
}

// A grounded player can already touch a wall with the *contact margin*.
// An outside shoulder ray then hits the wall on its way out. Only when the
// initial 7 cm strip really intersects a surface, recheck from the physical
// capsule and restore the full margin within the first metre.
fn shoulder_hit(
    a: Point,
    b: Point,
    inner: Option<Point>,
    mut ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>,
) -> Result<Option<Point>, ()> {
    let hit = blocker(a, b, &mut ray)?;
    if let (Some(p), Some(inner)) = (hit, inner) {
        if (p[0] - a[0]).hypot(p[1] - a[1]) <= 1.0 && blocker(inner, a, &mut ray)?.is_some() {
            let distance = (b[0] - a[0]).hypot(b[1] - a[1]);
            if distance <= 1.0 {
                return blocker(inner, b, ray);
            }
            let mid = core::array::from_fn(|i| a[i] + (b[i] - a[i]) / distance);
            if blocker(inner, mid, &mut ray)?.is_none() {
                return blocker(mid, b, ray);
            }
        }
    }
    Ok(hit)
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
        return Err(Abort(LandingFailure::Range));
    }
    let [x, y, z] = origin;
    let (tx, ty) = (x + dx, y + dy);
    let (fx, fy) = (RADIUS * dx / distance, RADIUS * dy / distance);

    // A clear scan can be part of a jump gap. Failed or corrupt queries
    // must cancel the entire request, even in mid-air.
    let mut floor = |px, py, base, reach| floor_hit(px, py, base, reach, &mut ray).map_err(|_| Abort(LandingFailure::Query));
    // Previous teleports leave a little clearance above the ground. Use
    // the actual tread so a first step down doesn't inherit that height.
    // Allow extra clearance *below* a grounded player on a ramp or curb.
    let z = if jump {
        floor(x, y, z, 0.15)?
    } else {
        floor(x, y, z - 0.08, 0.23)?
    }
    .ok_or(Abort(LandingFailure::Ground))?;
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
                _ => return Err(Abort(LandingFailure::Ground)),
            }
        } else {
            let prev = heights[n - 1];
            let at = step * n as f32;
            heights[n] = floor(px, py, prev, 0.4)?.ok_or(Blocked(at, prev, LandingFailure::Ground))?;
            let dz = heights[n] - prev;
            // Bound the grade over every sub-run, allowing one riser of
            // quantisation. A level approach can't buy extra climbing height.
            rise = (rise + dz - 0.70 * step).max(0.0);
            fall = (fall - dz - 0.70 * step).max(0.0);
            if dz.abs() > STEP {
                return Err(Blocked(at, prev, LandingFailure::Slope));
            }
            if rise.max(fall) > 0.19 {
                // A short flight of steep *steps* can exceed the ramp limit.
                // Verify a flat tread between samples before resetting the grade.
                let reject = Blocked(at, prev, LandingFailure::Slope);
                if !(0.10..=0.22).contains(&dz.abs()) || dz.abs() > step * 1.1 {
                    return Err(reject);
                }
                let mid = floor(px - dx * 0.5 / count as f32, py - dy * 0.5 / count as f32, prev, 0.3)?.ok_or(reject)?;
                if (mid - prev).abs().min((mid - heights[n]).abs()) > 0.015 {
                    return Err(reject);
                }
                rise = 0.;
                fall = 0.;
            }
        }
    }
    let ground = heights[count];

    // The capsule can span two stair risers. Verify a real tread between
    // them rather than treating a single high ledge as two small steps.
    let rim = [(fx, fy), (-fx, -fy), (-fy, fx), (fy, -fx), (0.0, 0.0)];
    let mut support = [ground; 5];
    for (i, (u, v)) in rim[..4].iter().copied().enumerate() {
        let h = floor(tx + u, ty + v, ground, 0.45)?.ok_or(Rim(ground, i))?;
        if (h - ground).abs() > STEP {
            let mid = floor(tx + u * 0.5, ty + v * 0.5, ground, 0.3)?.ok_or(Rim(ground, i))?;
            if (mid - ground).abs() > STEP || (mid - h).abs() > STEP {
                return Err(Rim(ground, i));
            }
        }
        support[i] = h;
    }

    let mut clear = |a: Point, b: Point, inner: Option<Point>, tread_side: f32| {
        if let Some(hit) = shoulder_hit(a, b, inner, &mut ray).map_err(|_| Abort(LandingFailure::Query))? {
            // On diagonal stairs the uphill knee can meet the *next* riser
            // before the centre of the body does. Require a real static tread
            // no higher than one step above the centre, then repeat that lane
            // at its local height. Chest, head, and centre never get this pass.
            if tread_side != 0. && (a[2] - b[2]).abs() > 0.05 {
                let ahead = (b[2] - a[2]).signum() * 0.015 / distance;
                let (px, py) = (hit[0] + dx * ahead, hit[1] + dy * ahead);
                let outer = floor_hit(px, py, hit[2], STEP, &mut ray).map_err(|_| Abort(LandingFailure::Query))?;
                let center = floor_hit(px + fy * tread_side, py - fx * tread_side, hit[2] - 0.20, 0.35, &mut ray)
                    .map_err(|_| Abort(LandingFailure::Query))?;
                if let (Some(top), Some(base)) = (outer, center) {
                    let offset = top - base;
                    if top >= hit[2] - 0.02 && (0.04..=STEP).contains(&offset) {
                        let lift = |[x, y, z]: Point| [x, y, z + offset];
                        if shoulder_hit(lift(a), lift(b), inner.map(lift), &mut ray)
                            .map_err(|_| Abort(LandingFailure::Query))?
                            .is_none()
                        {
                            return Ok(());
                        }
                    }
                }
            }
            let reason = if a[0] == b[0] && a[1] == b[1] {
                LandingFailure::Clearance
            } else {
                LandingFailure::Blocked
            };
            return Err(Contact(hit, reason));
        }
        Ok(())
    };
    let apex = z + JUMP_RISE + 0.08;
    // Overhangs and low beams can lie between the longitudinal rays.
    for i in (1..count).step_by(2) {
        let t = i as f32 / count as f32;
        let base = if jump { apex } else { heights[i] };
        let at = |h| [x + dx * t, y + dy * t, base + h];
        clear(at(0.10), at(HEAD), None, 0.)?;
    }
    for ((u, v), h) in rim.into_iter().zip(support) {
        let top = if jump { apex } else { ground.max(h) };
        let at = |height| [tx + u, ty + v, height];
        clear(at(h + 0.10), at(top + HEAD), None, 0.)?;
        if jump {
            clear([x + u, y + v, z + 0.10], [x + u, y + v, apex + HEAD], None, 0.)?;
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
                let tread_side = if !jump && h == 0.30 { side } else { 0. };
                let inner = (!jump && i == 0 && side != 0.0).then(|| {
                    let scale = side * CAPSULE / RADIUS;
                    [x - fy * scale, y + fx * scale, z + h]
                });
                if n != count {
                    clear(lane(a), lane(b), inner, tread_side)?;
                    continue;
                }
                // A circumscribed octagon keeps the shoulder clearance but
                // doesn't clip distant door jambs with rectangular corners.
                let inset = CORNER / RADIUS;
                let tip = [tx + fx, ty + fy, b[2].max(support[0]) + h];
                let corner = |s: f32| [tip[0] - fy * inset * s, tip[1] + fx * inset * s, tip[2]];
                if side == 0.0 {
                    clear(lane(a), tip, None, 0.)?;
                    clear(corner(-1.0), corner(1.0), None, 0.)?;
                } else {
                    let edge = lane([tx + inset * fx, ty + inset * fy, b[2]]);
                    clear(lane(a), edge, inner, tread_side)?;
                    clear(edge, corner(side), None, 0.)?;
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
        let point = assisted_landing_result([0.; 3], [12., 0.], |a, b, floor| {
            queries += 1;
            if floor {
                return Ok(Some([a[0], a[1], 0.]));
            }
            Ok((b[0] - a[0] > 10. && a[1] > 0.30 && a[2] > 1.8).then_some(b))
        });
        assert_eq!(point, Err(LandingFailure::Budget));
        assert_eq!(queries, PREVIEW_BUDGET);
    }

    fn panel(x: f32, solid: impl Fn(f32) -> bool) -> impl Fn(Point, Point, bool) -> Result<Option<Point>, ()> {
        move |a, b, floor| {
            if floor {
                return Ok(Some([a[0], a[1], 0.]));
            }
            let t = (x - a[0]) / (b[0] - a[0]);
            let p = std::array::from_fn(|i| a[i] + t * (b[i] - a[i]));
            Ok(((0.0..=1.0).contains(&t) && solid(p[1])).then_some(p))
        }
    }

    #[test]
    fn diagonal_and_close_wall_sweeps_keep_a_consistent_clearance() {
        for x in [0.7, 2.8] {
            let mut previous: Option<f32> = None;
            for i in -100..=100 {
                let delta = [x, x * i as f32 * 0.024];
                let wall = panel(x, |_| true);
                let [px, py, z] = assisted_landing([0.; 3], delta, &wall).unwrap();
                assert!((RADIUS..0.37).contains(&(x - px)), "aim {delta:?} landed at {px} {py}");
                assert!((py * x - px * delta[1]).abs() < 0.002);
                if let Some(prev) = previous {
                    assert!((prev - px).abs() < 0.01);
                }
                previous = Some(px);
                assert_eq!(landing([0.; 3], [px, py], wall), Some([px, py, z]));
            }
        }
    }

    #[test]
    fn door_assist_gently_offsets_either_shoulder_but_never_retargets_on_release() {
        for side in [-1., 1.] {
            let door = panel(2., |y| !(-0.72..0.20).contains(&(y * side)));
            assert!(landing([0.; 3], [2.5, 0.], &door).is_none());
            let [x, y, z] = assisted_landing([0.; 3], [2.5, 0.], &door).unwrap();
            assert!((0.10..=0.30).contains(&(-y * side)));
            assert!((x.hypot(y) - 2.5).abs() < 0.001);
            assert_eq!(landing([0.; 3], [x, y], door), Some([x, y, z]));
            assert!(landing([0.; 3], [x, y], panel(2., |_| true)).is_none());
        }
    }

    #[test]
    fn brushing_a_jamb_does_not_snap_the_destination_back_to_the_door() {
        let door = panel(2., |y| !(-0.72..0.20).contains(&y));
        let mut previous = [2.5, -0.36];
        for i in -36..=6 {
            let delta = [2.5, i as f32 * 0.01];
            let [x, y, _] = assisted_landing([0.; 3], delta, &door).unwrap();
            assert!((x.hypot(y) - delta[0].hypot(delta[1])).abs() < 0.001);
            assert!((x - previous[0]).hypot(y - previous[1]) < 0.11);
            previous = [x, y];
        }
    }

    #[test]
    fn a_close_wall_allows_departures_and_shallow_aim_sweeps_but_never_crossing() {
        for side in [-1., 1.] {
            let wall = panel(side * 0.28, |_| true);
            for i in -15..=10 {
                let delta = [side * i as f32 * 0.01, 2.5];
                let [x, y, z] = assisted_landing_result([0.; 3], delta, &wall).unwrap();
                assert!(y > 2.4 && x * side < -0.04, "aim {delta:?} -> {x}, {y}");
                assert_eq!(landing([0.; 3], [x, y], &wall), Some([x, y, z]));
            }
            assert!(assisted_landing([0.; 3], [2. * side, 0.], &wall).is_none());
            assert!(landing([0.; 3], [1. * side, 0.25], &wall).is_none());
        }
    }

    #[test]
    fn an_unsupported_shoulder_can_move_inland_but_never_land_over_a_void() {
        for side in [-1., 1.] {
            let cliff = |a: Point, _, floor: bool| Ok((floor && side * a[1] < 0.22).then_some([a[0], a[1], 0.]));
            for i in -5..=12 {
                let delta = [2.0, side * i as f32 * 0.01];
                let [x, y, z] = assisted_landing_result([0.; 3], delta, cliff).unwrap();
                assert!(x > 1.9 && y * side < -0.095);
                assert_eq!(landing([0.; 3], [x, y], cliff), Some([x, y, z]));
            }
            assert!(assisted_landing([0.; 3], [0., side * 2.], cliff).is_none());
        }
        let lip = |a: Point, _, floor: bool| Ok((floor && a[0] < 0.58).then_some([a[0], a[1], 0.]));
        assert!(assisted_landing([0.; 3], [0.40, 0.], lip).unwrap()[0] <= 0.26);
    }

    #[test]
    fn diagonal_staircases_and_cross_slopes_recheck_at_the_displayed_point() {
        for sign in [-1., 1.] {
            for (run, rise) in [(0.25, 0.20), (0.28, 0.18), (0., 0.65)] {
                let ground = |x: f32| sign * rise * if run > 0. { ((x + 0.08) / run).floor() } else { x };
                let world = |a: Point, b: Point, floor: bool| {
                    if floor {
                        let z = ground(a[0]);
                        return Ok((b[2]..=a[2]).contains(&z).then_some([a[0], a[1], z]));
                    }
                    for i in 0..=200 {
                        let p = std::array::from_fn(|j| a[j] + (b[j] - a[j]) * i as f32 / 200.);
                        if p[2] <= ground(p[0]) {
                            return Ok(Some(p));
                        }
                    }
                    Ok(None)
                };
                for n in 0..=30 {
                    let y = n as f32 * 0.1;
                    let delta = [3., y];
                    let dest = landing([0.; 3], delta, world);
                    assert_eq!(dest, Some([3., y, ground(3.) + 0.04]), "rise {sign} * {rise} run {run} y {y}");
                    assert_eq!(assisted_landing([0.; 3], delta, world), dest);
                }
            }
        }
    }

    #[test]
    fn rejection_diagnostics_distinguish_support_geometry_and_query_errors() {
        use LandingFailure::*;
        let d = [2., 0.];
        let p = [0.; 3];
        assert_eq!(assisted_landing_result(p, [0.1, 0.], |_, _, _| unreachable!()), Err(Range));
        assert_eq!(assisted_landing_result(p, d, |_, _, _| Err(())), Err(Query));
        assert_eq!(assisted_landing_result(p, d, |_, _, _| Ok(None)), Err(Ground));
        assert_eq!(assisted_landing_result(p, d, panel(0.44, |_| true)), Err(Blocked));
        let step = |a: Point, _, floor: bool| Ok(floor.then_some([a[0], a[1], if a[0] > 0.1 { 0.35 } else { 0. }]));
        assert_eq!(assisted_landing_result(p, d, step), Err(Slope));
        let beam = |a: Point, b: Point, floor: bool| {
            Ok(if floor {
                Some([a[0], a[1], 0.])
            } else {
                (a[2] < 1.6 && b[2] >= 1.6).then_some([a[0], a[1], 1.6])
            })
        };
        assert_eq!(assisted_landing_result(p, d, beam), Err(Clearance));
    }

    #[test]
    fn aiming_from_floor_to_wall_does_not_bounce_off_the_inside_corner() {
        let wall = panel(1.0, |_| true);
        let rays = |a: Point, b, floor| {
            if floor && a[0] >= 1.0 {
                Ok(None)
            } else {
                wall(a, b, floor)
            }
        };
        for slope in [0.0, 0.5, 1.0, 1.5] {
            let mut previous: Option<Point> = None;
            for i in 50..=110 {
                let aim = i as f32 * 0.01;
                let p = assisted_landing([0.; 3], [aim, slope * aim], rays).unwrap();
                if let Some(q) = previous {
                    assert!(
                        (p[0] - q[0]).hypot(p[1] - q[1]) < 0.08,
                        "slope {slope} aim {aim}: {p:?} after {q:?}"
                    );
                }
                previous = Some(p);
            }
        }
    }

    #[test]
    fn door_assist_respects_closed_center_narrow_openings_and_missing_floor() {
        for wall in [0., 0.2] {
            let narrow = panel(2., |y| y >= wall || y <= -0.32);
            let [x, y, _] = assisted_landing([0.; 3], [2.5, 0.], narrow).unwrap();
            assert!(x < 2. && y == 0.);
        }
        let door = panel(2., |y| y >= 0.2);
        let ledge = |a: Point, b, floor| {
            if floor && a[0] > 2. && a[1] < -0.1 {
                Ok(None)
            } else {
                door(a, b, floor)
            }
        };
        let [x, y, _] = assisted_landing([0.; 3], [2.5, 0.], ledge).unwrap();
        assert!(x < 2. && y == 0.);
    }

    #[test]
    fn walking_assist_does_not_vault_a_low_crate() {
        let [x, y, _] = assisted_landing([0.; 3], [3., 0.], |a, b, floor| {
            let z = if (1.5..2.0).contains(&a[0]) { 0.65 } else { 0. };
            Ok((floor && (b[2]..=a[2]).contains(&z)).then_some([a[0], a[1], z]))
        })
        .unwrap();
        assert!(x + RADIUS < 1.5 && y == 0.);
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
