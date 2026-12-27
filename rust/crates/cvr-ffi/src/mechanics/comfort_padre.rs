//! Optional street kid car branch. Only the scene itself changes objectives.
//! A hold arms one boarding action, never selects a reply or moves V.
use super::{
    belt::m,
    game_system,
    lobby_rtti::{self as rt, A},
    menu_rt::{Arg, jm},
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

fn flag() -> Option<bool> {
    let qs = game_system("GetQuestsSystem");
    if qs.is_null() {
        return None;
    }
    rt::num(&qs, "GetFactStr", &[Arg::new(FLAG).a()]).map(|v| v == 1.)
}

fn set_flag(value: bool) -> bool {
    let qs = game_system("GetQuestsSystem");
    if qs.is_null() {
        return false;
    }
    rt::call(&qs, "SetFactStr", &[Arg::new(FLAG).a(), A::N(if value { 1. } else { 0. })]);
    let ok = flag() == Some(value);
    cvr_host::vlog!("[comfort] Padre shortcut armed={value} confirmed={ok}\n");
    ok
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
        "armed":flag(), "installed":installed()})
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
