//! The quest owns progression, boarding, and dismounts. The VR controls only
//! signal an audited scene branch. They never select a reply or send Exit.
use super::{
    belt::m,
    game_system,
    lobby_rtti::{self as rt, A},
    menu_rt::{jm, Arg},
};
use red4ext_abi::handle::Handle;
use std::sync::OnceLock;

const FLAG: &str = "cvr_skip_padre_ride";
const BOARD: &str = "07_get_inside_the_car";
const ALLEY: &str = "05a_get_to_the_street";
const TTL: u64 = 30_000;

fn installed() -> bool {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    *INSTALLED.get_or_init(|| {
        cvr_engine::game_build::supported()
            && cvr_host::paths::game_root().is_some_and(|p| p.join("archive/pc/mod/cvr_padre_ride.archive").is_file())
    })
}

fn active(step: &str) -> bool {
    let manager = jm();
    if manager.is_null() {
        return false;
    }
    let path = Arg::new(&format!("quests/main_quest/prologue/q000_street_kid/01_new_job/{step}"));
    let class = Arg::new("gameJournalQuestObjective");
    let obj = rt::obj(&manager, "GetEntryByString", &[path.a(), class.a()]);
    !obj.is_null()
        && rt::num(&manager, "GetEntryState", &[A::H(&obj)])
            .is_some_and(|v| v == rt::enum_value("gameJournalEntryState", "Active"))
}

fn read_int(name: &str) -> Option<i32> {
    let qs = game_system("GetQuestsSystem");
    if qs.is_null() {
        return None;
    }
    rt::num(&qs, "GetFactStr", &[Arg::new(name).a()]).map(|v| v as i32)
}

fn read(name: &str) -> Option<bool> {
    read_int(name).map(|v| v == 1)
}
fn write(name: &str, value: bool) -> bool {
    write_int(name, i32::from(value))
}

fn write_int(name: &str, value: i32) -> bool {
    let qs = game_system("GetQuestsSystem");
    if qs.is_null() {
        return false;
    }
    rt::call(&qs, "SetFactStr", &[Arg::new(name).a(), A::N(value.into())]);
    let ok = read_int(name) == Some(value);
    cvr_host::vlog!("[comfort] quest signal {name}={value} confirmed={ok}\n");
    ok
}

fn flag() -> Option<bool> {
    read(FLAG)
}
fn set_flag(value: bool) -> bool {
    write(FLAG, value)
}

// The Padre branch has a specific checkpoint. Other scenes have their
// own skip conditions, unrelated to the many other uses of the Exit key.
const IN_CAR: &str = "cvr_padre_in_car";
const SKIP_NOW: &str = "cvr_padre_skip_now";
const CHANNEL: &str = "cvr_ride_channel";
const DRIVE: &str = "08_drive_downtown";
const EXIT: &str = "09_get_out";
const GATE_COUNT: i32 = 31;
const REQUEST_BASE: i32 = 1000;

fn gates_installed() -> bool {
    static GATES: OnceLock<bool> = OnceLock::new();
    *GATES.get_or_init(|| {
        cvr_engine::game_build::supported()
            && cvr_host::paths::game_root().is_some_and(|p| p.join("archive/pc/mod/cvr_ride_controls.archive").is_file())
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Branch {
    Padre,
    Gate(i32),
}

impl Branch {
    fn current() -> Option<Self> {
        if installed() && read(IN_CAR) == Some(true) && (active(DRIVE) || active(EXIT)) {
            return Some(Self::Padre);
        }
        if !gates_installed() {
            return None;
        }
        channel(read_int(CHANNEL)?)
    }

    fn request(self) -> (&'static str, i32) {
        match self {
            Self::Padre => (SKIP_NOW, 1),
            Self::Gate(id) => (CHANNEL, REQUEST_BASE + id),
        }
    }
}

fn channel(value: i32) -> Option<Branch> {
    (1..=GATE_COUNT).contains(&value).then_some(Branch::Gate(value))
}

#[derive(Default)]
pub(super) struct Ride {
    check_at: u64,
    vehicle: usize,
    offer: Option<Branch>,
    pending: Option<(u64, usize, Branch)>,
}

impl Ride {
    pub(super) fn update(
        &mut self,
        now: u64,
        seat: Option<usize>,
        request: bool,
        retry: bool,
        player: &Handle,
    ) -> Option<(&'static str, &'static str)> {
        let vehicle = seat.unwrap_or(0);
        if let Some((until, owner, branch)) = self.pending {
            if now >= until || vehicle != owner {
                // A listener normally consumes the request immediately.
                // Never clear a later offer from another scene.
                let (fact, value) = branch.request();
                if !player.is_null() && read_int(fact).is_some_and(|v| v != value || write_int(fact, 0)) {
                    self.pending = None;
                }
            } else {
                return Some(match branch {
                    Branch::Padre => ("正在跳过车程 · 前往电梯附近", "Skipping ride · Heading to the elevator"),
                    Branch::Gate(_) => ("已请求跳过车程", "Ride skip requested"),
                });
            }
        }
        if vehicle == 0 {
            self.offer = None;
            self.vehicle = 0;
            return None;
        }
        let previous = self.offer;
        let same = self.vehicle == vehicle;
        if !same || now >= self.check_at || request {
            self.vehicle = vehicle;
            self.check_at = now + 125;
            self.offer = Branch::current()
                .filter(|_| m::<bool>(player, "IsDead", &[]) == Ok(false) && m::<bool>(player, "IsInCombat", &[]) == Ok(false));
        }
        let branch = self.offer?;
        if self.pending.is_none() && same && (retry || request && previous == self.offer) {
            let (fact, value) = branch.request();
            let expected = match branch {
                Branch::Padre => 0,
                Branch::Gate(id) => id,
            };
            if read_int(fact) == Some(expected) && write_int(fact, value) {
                self.pending = Some((now + 1500, vehicle, branch));
                cvr_host::log!("[comfort] ride shortcut requested {branch:?}\n");
            }
        }
        Some(match branch {
            Branch::Padre => ("随时跳过车程 · 长按菜单键 0.6 秒", "Skip ride anytime · Hold Menu for 0.6 s"),
            Branch::Gate(_) => ("跳过剩余车程 · 长按菜单键 0.6 秒", "Skip the rest of the ride · Hold Menu 0.6 s"),
        })
    }
}

pub(super) fn diagnostic() -> serde_json::Value {
    let steps = [
        "05_leave_coyote",
        ALLEY,
        "06_talk_with_marcus",
        BOARD,
        "08_drive_downtown",
        "09_get_out",
        "10_go_inside_elevator",
    ];
    serde_json::json!({"active": steps.into_iter().filter(|s| active(s)).collect::<Vec<_>>(),
        "armed":flag(), "installed":installed(), "gate":read_int(CHANNEL), "inCar":read(IN_CAR), "skipNow":read(SKIP_NOW)})
}

fn near([x, y, z]: [f32; 3]) -> bool {
    (x + 1289.).hypot(y + 1011.) < 14. && (z - 12.4).abs() < 2.
}

#[derive(Default)]
pub(super) struct Control {
    check_at: u64,
    at_car: bool,
    until: Option<u64>,
}

impl Control {
    pub(super) fn update(
        &mut self,
        now: u64,
        position: Option<[f32; 3]>,
        live: bool,
        request: bool,
        player: &Handle,
    ) -> Option<(&'static str, &'static str)> {
        if !installed() {
            return None;
        }
        if !live || !position.is_some_and(near) {
            self.check_at = 0;
            self.at_car = false;
            if self.until.is_some() && !player.is_null() && (flag() == Some(false) || set_flag(false)) {
                self.until = None;
            }
            return None;
        }
        if request || now >= self.check_at {
            self.check_at = now + 200;
            self.at_car = active(BOARD)
                && m::<bool>(player, "IsInCombat", &[]) == Ok(false)
                && m::<bool>(player, "IsDead", &[]) == Ok(false);
            // An armed value from another save, a timed-out hold, or an
            // interrupted interaction must not change a future ride.
            if self.at_car || self.until.is_some() {
                let armed = flag()?;
                if !armed {
                    self.until = None;
                } else if !self.at_car || self.until.is_none_or(|end| now >= end) {
                    if set_flag(false) {
                        self.until = None;
                    }
                }
            }
            if request && self.at_car {
                let enable = self.until.is_none();
                if set_flag(enable) {
                    self.until = enable.then_some(now + TTL);
                }
            }
        }
        if !self.at_car {
            return None;
        }
        Some(if self.until.is_some() {
            (
                "已选跳过 · 确认上车到电梯附近 · 再长按取消",
                "Skip armed · Confirm boarding to skip · Hold to cancel",
            )
        } else {
            (
                "神父车程 · 上车前长按菜单键 0.6 秒跳过",
                "Padre · Hold Menu for 0.6 s before boarding to skip",
            )
        })
    }
}

// The alley objective is an Entered event. A long blink can cross the
// entire volume without firing it. Shorten the *preview*, then use the
// usual ground, collision and release checks on the visible endpoint.
fn crossing([x, y, z]: [f32; 3], [dx, dy]: [f32; 2]) -> Option<[f32; 2]> {
    if !(12.20..=15.4).contains(&z) || dx >= 0. {
        return None;
    }
    // Local plane from the scaled, rotated quest volume, in metres.
    let d = x + 1268.943 + (y + 1014.405) * 0.14665;
    let travel = -(dx + dy * 0.14665);
    if d < 1.0 || travel <= d + 0.90 {
        return None;
    }
    let t = d / travel;
    (-1018.1..=-1010.7).contains(&(y + t * dy)).then_some([dx * t, dy * t])
}

pub(super) fn alley(start: [f32; 3], delta: [f32; 2]) -> [f32; 2] {
    crossing(start, delta).filter(|_| active(ALLEY)).unwrap_or(delta)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ride_gates_never_treat_a_request_or_unknown_number_as_an_offer() {
        for i in [0, -1, 32, 999, 1000, i32::MAX] {
            assert_eq!(channel(i), None);
        }
        for i in 1..=31 {
            let (name, request) = channel(i).unwrap().request();
            assert_eq!(name, CHANNEL);
            assert_eq!(request, 1000 + i);
            assert!(channel(request).is_none());
        }
        assert_eq!(Branch::Padre.request(), (SKIP_NOW, 1));
    }

    #[test]
    fn only_a_forward_blink_across_the_alley_is_shortened() {
        let here = [-1265., -1014.15, 12.36];
        let [dx, dy] = crossing(here, [-9., -1.]).unwrap();
        assert!((dx + 3.94).abs() < 0.08 && (dy - dx / 9.).abs() < 0.001);
        assert!(crossing(here, [-4., 0.]).is_none());
        assert!(crossing(here, [6., 1.]).is_none());
        assert!(crossing([-1265., -1014., 18.], [-10., 0.]).is_none());
        assert!(crossing([-1265., -1020., 12.4], [-10., 0.]).is_none());
        assert!(crossing([-1268.9, -1014., 12.4], [-8., 0.]).is_none());
    }
    #[test]
    fn diagonal_steps_hit_the_rotated_volume_on_both_sides() {
        for y in [-1017., -1011.5] {
            let [dx, _] = crossing([-1264., y, 12.35], [-9., 0.]).unwrap();
            assert!((-1264. + dx + 1268.943 + (y + 1014.405) * 0.14665).abs() < 0.001);
        }
    }

    #[test]
    fn the_elevator_is_outside_the_boarding_prompt() {
        assert!(near([-1288., -1013., 12.4]));
        assert!(!near([-1801.76, -576.51, 9.24]));
        assert!(!near([-1288., -1013., 15.4]));
    }
}
