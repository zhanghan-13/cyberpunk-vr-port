//! Swimming uses the player root, not the eye height. Preserve the measured
//! immersion on the surface and let the game own buoyancy and swim transitions.
type Point = [f32; 3];
const RADIUS: f32 = 0.32;
const HEAD: f32 = 1.85;
const RIM: [(f32, f32); 5] = [(0., 0.), (RADIUS, 0.), (-RADIUS, 0.), (0., RADIUS), (0., -RADIUS)];

/// A successful dry query is distinct from a failed call. The engine only
/// reports the water level for a probe below that surface.
pub fn immersion(root: Point, level: f32) -> Option<f32> {
    let depth = level - root[2];
    (root.iter().all(|v| v.is_finite()) && (0.01..=150.).contains(&depth)).then_some(depth)
}

/// `water` returns the local surface altitude, `ray` checks solid obstacles
/// or (when true) support at the shore. Recheck with the same original axes.
pub fn landing(
    from: Point,
    [dx, dy]: [f32; 2],
    underwater: bool,
    vertical: f32,
    mut water: impl FnMut(Point) -> Result<Option<f32>, ()>,
    mut ray: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>,
) -> Option<Point> {
    let range = dx.hypot(dy);
    if !from.iter().all(|v| v.is_finite()) || !(0.0..=5.05).contains(&range) || !(-1.0..=1.0).contains(&vertical) {
        return None;
    }
    let level = water(from).ok()??;
    let depth = immersion(from, level)?;
    let distance = range.min(3.);
    let (ux, uy) = if range > 0.001 { (dx / range, dy / range) } else { (0., 0.) };
    let x = from[0] + ux * distance;
    let y = from[1] + uy * distance;
    // On PC 2.51 a surface swimmer floats back up from a 2.6 m
    // target. Take the first dive relative to the local waterline.
    // The same bottom, overhead and path checks apply to this step.
    let dz = if underwater {
        (vertical * 1.5).min((depth - 0.45).max(0.))
    } else if vertical <= -0.6 {
        if depth > 2.85 { return None; } // stale surface state
        depth - 3.10
    } else {
        0.
    };
    if distance.hypot(dz) < 0.2 {
        return None;
    }

    // A water query can succeed under dry ground. Identify a low, supported
    // beach explicitly; do not climb out from below it or onto a high pier.
    let mut beach = |px, py| {
        let top = [px, py, level + 0.55];
        let hit = ray(top, [px, py, level - 0.10], true)?;
        match hit {
            None => Ok(None),
            Some([hx, hy, h]) if (hx - px).abs() < 0.02 && (hy - py).abs() < 0.02 && (-0.10..=0.45).contains(&(h - level)) => Ok(Some(h)),
            _ => Err(()),
        }
    };
    let shore = if !underwater && dz == 0. && distance >= 0.65 {
        beach(x, y).ok()?
    } else {
        None
    };
    let z = if let Some(floor) = shore {
        for (sx, sy) in RIM.into_iter().skip(1) {
            if (beach(x + sx, y + sy).ok()?? - floor).abs() > 0.12 {
                return None;
            }
        }
        floor + 0.04
    } else {
        from[2] + dz
    };
    // Do not cross a dry strip or a step into a different pool. On a beach
    // the last samples may be dry, but must be contiguous and supported.
    let n = (distance / 0.4).ceil().max(1.) as usize;
    let mut dry = false;
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let px = from[0] + (x - from[0]) * t;
        let py = from[1] + (y - from[1]) * t;
        let wet_z = from[2] + dz * t;
        let p = [px, py, wet_z];
        match water(p).ok()? {
            Some(h) if !dry && (h - level).abs() <= 0.2 => {
                immersion(p, h)?;
            }
            None if shore.is_some() => {
                if (beach(px, py).ok()?? - z).abs() > 0.20 {
                    return None;
                }
                dry = true;
            }
            _ => return None,
        }
    }
    let mut clear = |a, b| ray(a, b, false).ok()?.is_none().then_some(());
    for (sx, sy) in RIM {
        let p = [x + sx, y + sy, z];
        if shore.is_none() && (sx != 0. || sy != 0.) {
            let h = water(p).ok()??;
            immersion(p, h)?;
            if (h - level).abs() > 0.2 {
                return None;
            }
        }
        // The lift onto a beach needs clearance above V *before* moving
        // horizontally. The five columns also cover purely vertical swims.
        if shore.is_some() {
            clear([from[0] + sx, from[1] + sy, from[2] + 0.05], [from[0] + sx, from[1] + sy, z + HEAD])?;
        }
        let (lo, hi) = if distance <= 0.001 {
            (z.min(from[2]), z.max(from[2]))
        } else {
            (z, z)
        };
        clear([p[0], p[1], lo + 0.05], [p[0], p[1], hi + HEAD])?;
    }
    if distance > 0.001 {
        let lift = if shore.is_some() { z } else { from[2] };
        for side in [0., -RADIUS, RADIUS] {
            for height in [0.1, 0.95, HEAD] {
                let a = [from[0] - uy * side, from[1] + ux * side, lift + height];
                let b = [x - uy * side + ux * RADIUS, y + ux * side + uy * RADIUS, z + height];
                clear(a, b)?;
            }
        }
    }
    Some([x, y, z])
}

#[cfg(test)]
mod tests {
    use super::*;
    const SURFACE: Point = [0., 0., -1.2];
    const DIVE: Point = [0., 0., -4.];
    fn sea(p: Point) -> Result<Option<f32>, ()> {
        Ok((p[2] < 0.).then_some(0.))
    }
    fn open(_: Point, _: Point, _: bool) -> Result<Option<Point>, ()> {
        Ok(None)
    }
    fn sand([x, y, _]: Point, _: Point, floor: bool) -> Result<Option<Point>, ()> {
        Ok((floor && x > 1.0).then_some([x, y, 0.1]))
    }

    #[test]
    fn horizontal_swim_preserves_immersion_and_limits_range() {
        assert_eq!(landing(SURFACE, [-5., 0.], false, 0., sea, open), Some([-3., 0., -1.2]));
        assert_eq!(landing(DIVE, [0., -1.], true, 0., sea, open), Some([0., -1., -4.]));
        assert_eq!(landing(DIVE, [0., 1.], true, -0.5, sea, open), Some([0., 1., -4.75]));
    }

    #[test]
    fn dive_and_surface_in_place_without_launching_out_of_water() {
        let target = landing(SURFACE, [0.; 2], false, -1., sea, open).unwrap();
        assert!((target[2] + 3.10).abs() < 0.001);
        assert_eq!(landing(DIVE, [0.; 2], true, 1., sea, open), Some([0., 0., -2.5]));
        let p = landing([0., 0., -1.9], [0.; 2], true, 1., sea, open).unwrap();
        assert!((p[2] + 0.45).abs() < 0.001);
        assert!(landing(SURFACE, [0.; 2], false, 1., sea, open).is_none());
        assert!(landing(DIVE, [0.; 2], true, 0., sea, open).is_none());
    }

    #[test]
    fn fresh_dive_tracks_the_waterline_and_rejects_a_shallow_floor() {
        let lake = |p: Point| Ok((p[2] < 16.).then_some(16.));
        for root in [14.9, 15.1, 15.4] {
            let from = [0., 0., root];
            let to = landing(from, [0.; 2], false, -1., lake, open).unwrap();
            assert!((to[2] - 12.9).abs() < 0.001);
            assert!(landing(from, [0.; 2], false, -0.4, lake, open).is_none());
            assert!(landing(from, [0.; 2], false, -1., lake, |a, b, _| {
                Ok((a[2] < 13.35 && b[2] > 13.35).then_some(a))
            }).is_none());
        }
        let outward = landing([0., 0., -0.81], [0.; 2], true, 1., sea, open).unwrap();
        assert!((outward[2] + 0.45).abs() < 0.001);
    }

    #[test]
    fn shoreline_needs_support_under_the_entire_footprint() {
        let coast = |p: Point| Ok((p[0] <= 1.).then_some(0.));
        let b = landing(SURFACE, [2., 0.], false, 0., coast, sand).unwrap();
        assert!((b[2] - 0.14).abs() < 0.001);
        assert!(landing(SURFACE, [1.1, 0.], false, 0., coast, sand).is_none());
        assert!(landing(SURFACE, [2., 0.], false, 0., coast, open).is_none());
        assert!(landing(DIVE, [2., 0.], true, 1., coast, sand).is_none());
        assert!(landing(SURFACE, [2., 0.], false, 0., coast, |a, b, floor| {
            if floor && a[1] > 0.3 {
                Ok(Some([a[0], a[1], 0.35]))
            } else {
                sand(a, b, floor)
            }
        })
        .is_none());
    }

    #[test]
    fn blocked_lift_and_submerged_walls_cancel_the_move() {
        assert!(landing(SURFACE, [2., 0.], false, 0., sea, |a, b, floor| {
            if !floor && a[0] < 0.5 && b[2] > 1. {
                Ok(Some(a))
            } else {
                sand(a, b, floor)
            }
        })
        .is_none());
        assert!(landing(DIVE, [2., 0.], true, 0., sea, |a, b, _| {
            Ok((a[0] < 1. && b[0] > 1. && a[1] > 0.3).then_some(a))
        })
        .is_none());
        assert!(landing(DIVE, [0.; 2], true, -1., sea, |a, b, _| {
            Ok((a[2] < -5. && b[2] > -5.).then_some(a))
        })
        .is_none());
    }

    #[test]
    fn discontinuities_in_water_or_a_dry_edge_are_rejected() {
        for gap in [None, Some(2.), Some(f32::NAN)] {
            assert!(landing(
                DIVE,
                [2., 0.],
                true,
                0.,
                |p| {
                    if (0.6..1.3).contains(&p[0]) {
                        Ok(gap)
                    } else {
                        sea(p)
                    }
                },
                open
            )
            .is_none());
        }
        assert!(landing(DIVE, [2., 0.], true, 0., |p| Ok((p[1] < 0.25).then_some(0.)), open).is_none());
    }

    #[test]
    fn missing_queries_or_invalid_aim_never_authorize_a_swim() {
        assert!(landing(DIVE, [1., 0.], true, 0., |_| Err(()), open).is_none());
        assert!(landing(SURFACE, [1., 0.], false, 0., sea, |_, _, _| Err(())).is_none());
        assert!(landing(DIVE, [1., 0.], true, 0., sea, |_, _, _| Err(())).is_none());
        for v in [f32::NAN, f32::INFINITY, -2.] {
            assert!(landing(DIVE, [1., 0.], true, v, sea, open).is_none());
        }
        assert!(landing(DIVE, [f32::NAN, 1.], true, 0., sea, open).is_none());
        assert!(landing([0., 0., 1.], [1., 0.], false, 0., sea, open).is_none());
    }
}
