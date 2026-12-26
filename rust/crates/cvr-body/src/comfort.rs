//! Comfort routing is decided by the game thread. Input, rig and XR read
//! the same route. No game handles or locks cross these boundaries.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering::*};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Route {
    #[default]
    Off,
    Foot,
    Surface,
    Diving,
    Screen,
    Ladder,
    /// Hold the last screen while the player settles, without re-enabling walking.
    Settling,
}

impl Route {
    pub fn screen(self) -> bool {
        matches!(self, Self::Screen | Self::Ladder | Self::Settling)
    }
    pub fn water(self) -> bool {
        matches!(self, Self::Surface | Self::Diving)
    }
}

#[derive(Default, Clone, Copy)]
pub struct Motion {
    pub enabled: bool,
    pub forced: bool,
    pub vehicle: bool,
    pub scene: bool,
    pub elevator: bool,
    pub ladder: bool,
    pub traversal: bool,
    pub pushed: bool,
    pub loco: i32,
    pub detailed: i32,
    pub water: i32,
    pub in_water: bool,
    pub water_known: bool,
}

pub fn forced_motion(dt_ms: u64, a: [f32; 3], b: [f32; 3], h: [f32; 2], k: [f32; 2]) -> bool {
    if !(2..=120).contains(&dt_ms) {
        return false;
    }
    let horizontal = (a[0] - b[0]).hypot(a[1] - b[1]);
    let room = (h[0] - k[0]).hypot(h[1] - k[1]);
    let time = dt_ms as f32 * 0.001;
    horizontal > 0.007 + 0.75 * time + 1.4 * room || (a[2] - b[2]).abs() > 0.06 + time
}

impl Motion {
    pub fn route(self) -> Route {
        use Route::*;
        if !self.enabled {
            return Off;
        }
        if self.forced || self.vehicle || self.scene || self.elevator || self.traversal || self.loco == 9 {
            return Screen;
        }
        if self.ladder || matches!(self.detailed, 10..=12) {
            return Ladder;
        }
        // Water transitions may briefly say Default even while submerged.
        if self.in_water || self.water != 0 {
            return match (self.water_known, self.water) {
                (true, 1) => Surface,
                (true, 2) => Diving,
                _ => Screen,
            };
        }
        // PSM detailed states include slide, vault, fall, dodge and knockdown.
        if self.pushed || matches!(self.loco, 2..=13) || matches!(self.detailed, 4..=31) {
            return Settling;
        }
        Foot
    }
}

#[derive(Default)]
pub struct Router {
    resume_after: u64,
    last: Route,
}
impl Router {
    pub fn update(&mut self, now: u64, motion: Motion) -> Route {
        let mut next = motion.route();
        if next == Route::Off {
            self.resume_after = 0;
        } else if next.screen() {
            self.resume_after = now + 280;
        } else if now < self.resume_after {
            next = Route::Settling;
        } else if self.last.water() && self.last != next {
            // Do not carry a dive or a held stick onto land.
            self.resume_after = now + 280;
            next = Route::Settling;
        }
        self.last = next;
        next
    }
}

static ROUTE: AtomicU8 = AtomicU8::new(0);
static EPOCH: AtomicU64 = AtomicU64::new(0);
static WIDTH_CM: AtomicU32 = AtomicU32::new(220);
pub static ALWAYS_SCREEN: AtomicBool = AtomicBool::new(false);

pub fn route() -> Route {
    match ROUTE.load(Acquire) {
        1 => Route::Foot,
        2 => Route::Surface,
        3 => Route::Diving,
        4 => Route::Screen,
        5 => Route::Ladder,
        6 => Route::Settling,
        _ => Route::Off,
    }
}

pub fn set_route(next: Route) {
    let previous = route();
    if previous != next {
        crate::teleport::publish(None);
        crate::teleport::blink().cancel();
        if !previous.screen() && next.screen() {
            recenter_screen();
        }
        ROUTE.store(next as u8, Release);
    }
}

pub fn screen_epoch() -> u64 {
    EPOCH.load(Acquire)
}
pub fn recenter_screen() {
    EPOCH.fetch_add(1, AcqRel);
}
pub fn screen_active() -> bool {
    route().screen()
}
pub fn screen_width_m() -> f32 {
    WIDTH_CM.load(Relaxed) as f32 * 0.01
}
pub fn set_screen_width(cm: u32) {
    WIDTH_CM.store(cm.clamp(140, 320), Relaxed);
}

/// One deliberate push while on a ladder keeps the game's own climb action
/// active through all rungs and triggers. A click, reversal, timeout or loss of
/// focus stops it. Wait for centre on entry so walk input cannot arm a climb.
#[derive(Default)]
pub struct LadderAssist {
    direction: f32,
    until: u64,
    ready: bool,
}

impl LadderAssist {
    pub fn step(&mut self, now: u64, axis: f32, enabled: bool) -> f32 {
        if !enabled || !axis.is_finite() || (self.direction != 0. && now >= self.until) {
            *self = Self::default();
        } else if axis.abs() < 0.2 {
            self.ready = true;
        } else if axis.abs() >= 0.65 && self.ready {
            self.ready = false;
            self.direction = if self.direction != 0.0 { 0.0 } else { axis.signum() };
            self.until = now + 15_000;
        }
        self.direction
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_scripted_push_is_not_physical_walking() {
        let at = [0.; 3];
        let head = [0.; 2];
        assert!(forced_motion(15, at, [0.1, 0., 0.], head, head));
        assert!(forced_motion(15, at, [0., 0., 0.2], head, head));
        assert!(!forced_motion(15, at, [0.02, 0., 0.], head, [0.02, 0.]));
        assert!(!forced_motion(600, at, [3., 0., 0.], head, head));
    }
    #[test]
    fn scripted_motion_takes_priority_and_releases_after_a_stable_exit() {
        let foot = Motion {
            enabled: true,
            ..Motion::default()
        };
        let mut r = Router::default();
        for m in [
            Motion { vehicle: true, ..foot },
            Motion { scene: true, ..foot },
            Motion { forced: true, ..foot },
            Motion { elevator: true, ..foot },
            Motion { traversal: true, ..foot },
        ] {
            assert_eq!(r.update(100, m), Route::Screen);
            assert_eq!(r.update(360, foot), Route::Settling);
            assert_eq!(r.update(380, foot), Route::Foot);
            assert_eq!(r.update(390, Motion::default()), Route::Off);
        }
        for detailed in 4..=31 {
            assert!(Motion { detailed, ..foot }.route().screen());
        }
    }

    #[test]
    fn water_transitions_never_become_walking_or_carry_input_across_states() {
        let mut r = Router::default();
        let mut m = Motion {
            enabled: true,
            water: 1,
            in_water: true,
            water_known: true,
            ..Motion::default()
        };
        assert_eq!(r.update(0, m), Route::Surface);
        m.water = 0;
        assert_eq!(r.update(50, m), Route::Screen);
        m.water = 2;
        assert_eq!(r.update(350, m), Route::Diving);
        assert_eq!(
            Motion {
                water: 3,
                in_water: false,
                ..m
            }
            .route(),
            Route::Screen
        );
        assert_eq!(
            r.update(
                360,
                Motion {
                    enabled: true,
                    ..Motion::default()
                }
            ),
            Route::Settling
        );
        assert_eq!(Motion { water_known: false, ..m }.route(), Route::Screen);
        assert_eq!(Motion { scene: true, ..m }.route(), Route::Screen);
    }

    #[test]
    fn pushing_on_a_ladder_cannot_cancel_the_climb_or_leak_into_walking() {
        let mut r = Router::default();
        let mut m = Motion {
            enabled: true,
            ladder: true,
            pushed: true,
            ..Motion::default()
        };
        assert_eq!(r.update(2, m), Route::Ladder);
        m.ladder = false;
        assert_eq!(r.update(22, m), Route::Settling);
        m.pushed = false;
        assert_eq!(r.update(301, m), Route::Settling);
        assert_eq!(r.update(302, m), Route::Foot);
        assert_eq!(Motion { loco: 4, ..m }.route(), Route::Settling);
    }

    #[test]
    fn ladder_requires_a_new_press_and_has_a_watchdog() {
        let mut l = LadderAssist::default();
        assert_eq!(l.step(1, 1., true), 0.);
        l.step(2, 0., true);
        assert_eq!(l.step(3, -1., true), -1.);
        assert_eq!(l.step(4, 0., true), -1.);
        assert_eq!(l.step(5, 1., true), 0.);
        l.step(6, 0., true);
        assert_eq!(l.step(7, 1., true), 1.);
        assert_eq!(l.step(15_007, 0., true), 0.);
        assert_eq!(l.step(15_008, 1., true), 0.);
        assert_eq!(l.step(15_009, 1., false), 0.);
    }
}
