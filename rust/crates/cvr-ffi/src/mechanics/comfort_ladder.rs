//! Offer a one-step transfer at a measured ladder or while attached to it.
//! The targeting system can see the same mesh from behind a wall. Never
//! infer a destination from the mesh alone.
use super::{
    belt, game_system, ladder,
    lobby_rtti::{self as rt, A},
    teleport,
};
use red4ext_abi::handle::Handle;

type Point = [f32; 3];
type Dir = [f32; 2];
type Ray = dyn FnMut(Point, Point, bool) -> Result<Option<Point>, ()>;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rail {
    base: Point,
    normal: Dir,
    height: f32,
}

fn looked_at(player: &Handle) -> Option<Rail> {
    let targeting = game_system("GetTargetingSystem");
    let object = rt::obj(&targeting, "GetLookAtObject", &[A::H(player), A::B(false), A::B(false)]);
    if object.is_null() || belt::class_name(&object) != "Ladder" {
        return None;
    }
    let p = belt::m::<[f32; 4]>(&object, "GetWorldPosition", &[]).ok()?;
    let [x, y, z, _] = belt::m::<[f32; 4]>(&object, "GetWorldForward", &[]).ok()?;
    if z.abs() > 0.035 || !(0.99..=1.01).contains(&x.hypot(y)) {
        return None;
    }
    let height = ladder::measure_modules(object.instance as usize, p, [0., 0., 1., 0.])? as f32;
    Some(Rail { base: [p[0], p[1], p[2]], normal: [x, y], height })
}

impl Rail {
    fn at(self, forward: f32, side: f32, up: f32) -> Point {
        let [x, y, z] = self.base;
        let [fx, fy] = self.normal;
        [x + fx * forward - fy * side, y + fy * forward + fx * side, z + up]
    }

    fn ascending(self, from: Point, aim: Dir) -> Option<bool> {
        let [fx, fy] = self.normal;
        let [x, y, z] = std::array::from_fn(|i| from[i] - self.base[i]);
        let along = x * fx + y * fy;
        let facing = aim[0] * fx + aim[1] * fy;
        if !(1.5..=28.).contains(&self.height) || !(0.0..=0.75).contains(&(x * fy - y * fx).abs()) {
            return None;
        }
        if (0.32..=2.1).contains(&along) && (-0.9..=0.45).contains(&z) && facing < -0.65 {
            Some(true)
        } else if (-1.9..=-0.15).contains(&along) && (z - self.height).abs() <= 0.45 && facing > 0.65 {
            Some(false)
        } else {
            None
        }
    }

    fn attached_end(self, from: Point, previous: Option<bool>) -> Option<bool> {
        let [x, y, z] = std::array::from_fn(|i| from[i] - self.base[i]);
        let [fx, fy] = self.normal;
        if !(1.5..=28.).contains(&self.height)
            || !(0.05..=self.height).contains(&z)
            || !(0.20..=0.94).contains(&(x * fx + y * fy))
            || !(0.0..=0.34).contains(&(x * fy - y * fx).abs())
        {
            return None;
        }
        // Keep the endpoint shown on the first rung, even after crossing
        // the midpoint. A Menu hold must not reverse direction half-way.
        Some(previous.unwrap_or(z <= self.height * 0.5))
    }

    fn landing(self, from: Point, up: bool, ray: &mut Ray) -> Option<Point> {
        let rise = self.height;
        // Origin is the ladder base. The climb axis runs on the positive
        // normal and the walk-off deck lies on the negative normal.
        let (forward, elevation) = if up { (-0.64, rise) } else { (1.35, 0.) };
        let mut clear = |a, b| ray(a, b, false).ok()?.is_none().then_some(());
        let mut eye = from;
        eye[2] += 1.25;
        clear(eye, self.at(0.50, 0., if up { 1.25 } else { rise + 1.25 }))?;
        for side in [0., -0.20, 0.20] {
            let high = self.at(0.50, side, rise + 1.70);
            clear(self.at(0.50, side, 0.52), high)?;
            for dz in [0.48, 1.65] {
                clear(self.at(0.50, side, rise + dz), self.at(-0.64, side, rise + dz))?;
                clear(self.at(0.50, side, dz), self.at(1.35, side, dz))?;
            }
        }
        let mut foot = self.at(forward, 0., elevation);
        for (d, s) in [(0., 0.), (0.29, 0.), (-0.29, 0.), (0., 0.29), (0., -0.29)] {
            let start = self.at(forward + d, s, elevation + 0.48);
            let end = self.at(forward + d, s, elevation - if up { 0.48 } else { 0.95 });
            let hit = ray(start, end, true).ok()??;
            if !hit.iter().all(|v| v.is_finite())
                || (hit[0] - start[0]).hypot(hit[1] - start[1]) > 0.02
                || !(end[2]..=start[2]).contains(&hit[2])
            {
                return None;
            }
            if d == 0. && s == 0. {
                foot[2] = hit[2];
            }
            if (hit[2] - foot[2]).abs() > 0.14
                || ray([hit[0], hit[1], hit[2] + 0.06], [hit[0], hit[1], foot[2] + 1.86], false).ok()?.is_some()
            {
                return None;
            }
        }
        foot[2] += 0.04;
        Some(foot)
    }
}

#[derive(Default)]
pub(super) struct Offer {
    next: u64,
    attached: bool,
    climb: Option<(Rail, bool)>,
    seen: Option<(u64, Rail)>,
    offered: Option<(bool, Point, Point)>,
}

impl Offer {
    pub(super) fn poll(&mut self, now: u64, player: &Handle, enabled: bool, attached: bool) -> bool {
        if !enabled {
            *self = Self::default();
        } else if now >= self.next || attached != self.attached {
            if attached != self.attached {
                self.climb = None;
                self.attached = attached;
            }
            self.next = now + 150;
            self.offered = self.check(now, player);
        }
        self.offered.is_some()
    }

    fn check(&mut self, now: u64, player: &Handle) -> Option<(bool, Point, Point)> {
        if let Some(rail) = looked_at(player) {
            self.seen = Some((now, rail));
        }
        let (_, rail) = self.seen.filter(|(at, _)| now < at + 1800)?;
        let (from, facing) = teleport::ladder_origin(player, self.attached)?;
        let up = if self.attached {
            let old = self.climb.filter(|(r, _)| *r == rail).map(|(_, up)| up);
            let up = rail.attached_end(from, old)?;
            self.climb = Some((rail, up));
            up
        } else {
            rail.ascending(from, facing)?
        };
        let to = rail.landing(from, up, &mut teleport::scene_rays()?)?;
        Some((up, from, to))
    }

    pub(super) fn prompt(&mut self, now: u64, player: &Handle, request: bool) -> Option<(&'static str, &'static str)> {
        let (up, start, goal) = self.offered?;
        if request {
            cvr_body::teleport::publish(None);
            cvr_body::teleport::blink().cancel();
            let valid = self
                .check(now, player)
                .is_some_and(|(direction, from, to)| up == direction && cvr_body::teleport::same_landing(start, from, goal, to));
            let attached = self.attached;
            *self = Self::default();
            self.attached = attached;
            self.next = now + 1200;
            if valid && teleport::cross_ladder(player, goal, attached).is_some() {
                cvr_host::log!("[comfort] ladder transfer {start:?} -> {goal:?}\n");
            } else {
                super::comfort_skip::say("梯子落点已变化，已取消瞬移。", "Ladder landing changed. Transfer cancelled.");
            }
        }
        Some(if up {
            ("长按菜单键 0.6 秒 · 瞬移到梯顶", "Hold Menu 0.6 s · Go to ladder top")
        } else {
            ("长按菜单键 0.6 秒 · 瞬移到梯脚", "Hold Menu 0.6 s · Go to ladder bottom")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const RAIL: Rail = Rail { base: [0., 0., 0.], normal: [1., 0.], height: 4. };
    fn deck(a: Point, _: Point, floor: bool) -> Result<Option<Point>, ()> {
        Ok(floor.then_some([a[0], a[1], if a[0] < 0. { 4. } else { -0.6 }]))
    }
    #[test]
    fn reject_the_back_of_the_ladder_side_approach_and_wrong_floor() {
        assert_eq!(RAIL.ascending([1., 0., -0.5], [-1., 0.]), Some(true));
        assert_eq!(RAIL.ascending([-0.55, 0., 4.], [1., 0.]), Some(false));
        for p in [[-0.5, 0., -0.6], [0.9, 0.85, 0.], [1., 0., 2.], [4., 0., 0.], [1., f32::NAN, 0.]] {
            assert_eq!(RAIL.ascending(p, [-1., 0.]), None);
        }
        assert_eq!(RAIL.ascending([1., 0., 0.], [1., 0.]), None);
    }
    #[test]
    fn the_selected_end_does_not_flip_when_already_climbing() {
        assert_eq!(RAIL.attached_end([0.53, 0., 0.4], None), Some(true));
        assert_eq!(RAIL.attached_end([0.53, 0., 3.5], None), Some(false));
        assert_eq!(RAIL.attached_end([0.53, 0., 3.5], Some(true)), Some(true));
        assert_eq!(RAIL.attached_end([0.53, 0., 0.4], Some(false)), Some(false));
        assert_eq!(RAIL.attached_end([-0.53, 0., 0.4], None), None);
        assert_eq!(RAIL.attached_end([0.53, 0., 5.], None), None);
    }

    #[test]
    fn climb_and_descend_only_on_supported_decks_with_an_open_shaft() {
        let feet = [1., 0., -0.5];
        let top = RAIL.landing(feet, true, &mut deck).unwrap();
        assert!((top[2] - 4.04).abs() < 0.01);
        assert!((RAIL.landing(top, false, &mut deck).unwrap()[2] + 0.56).abs() < 0.01);
        assert!(RAIL.landing(feet, true, &mut |_, _, _| Ok(None)).is_none());
        assert!(RAIL.landing(feet, true, &mut |_, _, _| Err(())).is_none());
        assert!(RAIL.landing(feet, true, &mut |a, b, f| if !f && b[2] - a[2] > 3. { Ok(Some(a)) } else { deck(a, b, f) }).is_none());
        assert!(RAIL.landing(top, false, &mut |a, b, f| if f && a[1] > 0.2 { Ok(None) } else { deck(a, b, f) }).is_none());
    }
}
