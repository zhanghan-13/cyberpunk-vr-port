//! Short, grounded blinks. Metres, world Z up. Sampled rays approximate the
//! sweep of the game's character controller and may miss thin obstacles.

type Point = [f32; 3];
const RADIUS: f32 = 0.32; // native_tweaks.rs: standing capsule (0.25) and contact offset (0.07).
const HEAD: f32 = 1.85;

/// `origin` is the player's feet. `ray` probes static ground when the flag is
/// true and blockers otherwise. A missing floor or failed query always cancels.
/// Repeat this check on release, even if the preview was valid.
pub fn landing(
    origin: Point,
    delta: [f32; 2],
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

    // Follow the ground locally. Starting high above the destination would
    // accept a different storey or let a gap disappear between the endpoints.
    let mut floor = |px, py, base: f32| {
        let hit = ray([px, py, base + 0.4], [px, py, base - 0.4], true).ok()??;
        (hit.iter().all(|v| v.is_finite()) && (hit[0] - px).abs() < 0.02 && (hit[1] - py).abs() < 0.02)
            .then_some(hit[2])
    };
    let count = (distance / 0.4).ceil() as usize;
    let step = distance / count as f32;
    let mut ground = z;
    for n in 1..=count {
        let t = n as f32 / count as f32;
        let next = floor(x + dx * t, y + dy * t, ground)?;
        if (next - ground).abs() > 0.05 + 0.5 * step || (next - z).abs() > 0.7 {
            return None;
        }
        ground = next;
    }

    // Require support at the rim too. Do not land astride a ledge.
    let rim = [(fx, fy), (-fx, -fy), (-fy, fx), (fy, -fx)];
    for (u, v) in rim {
        if (floor(tx + u, ty + v, ground)? - ground).abs() > 0.12 {
            return None;
        }
    }
    for (u, v) in rim.into_iter().chain([(0.0, 0.0)]) {
        let at = |h| [tx + u, ty + v, ground + h];
        if ray(at(0.14), at(HEAD), false).ok()?.is_some() {
            return None;
        }
    }

    // Three longitudinal lanes keep the shoulders clear of door frames.
    // Extend past the destination centre so the body cannot clip into a wall.
    for side in [0.0, -1.0, 1.0] {
        let (u, v) = (-fy * side, fx * side);
        for h in [0.25, 1.0, HEAD] {
            let a = [x + u, y + v, z + h];
            let b = [tx + u + fx, ty + v + fy, ground + h];
            if ray(a, b, false).ok()?.is_some() {
                return None;
            }
        }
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

    #[test]
    fn accepts_small_steps_and_walkable_grades() {
        assert_eq!(terrain(|x, _| Some(if x > 1.0 { 0.18 } else { 0.0 })), Some([2.0, 0.0, 0.18 + 0.04]));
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
            assert!(queries <= 31);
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
                Ok(if floor { Some([a[0], a[1], 0.0]) } else { blocked(a, b).then_some(a) })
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
            if floor { Ok(Some([x, y, 0.0])) } else { Err(()) }
        }).is_none());
    }
}
