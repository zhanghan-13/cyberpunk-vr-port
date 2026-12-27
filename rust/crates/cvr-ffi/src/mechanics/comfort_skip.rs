//! Opt-in, one request at a time. No input injection, vehicle exits, quest
//! writes, time scaling, camera masks or changes to the world's XR layer.
use super::{
    belt::{h, m},
    boards, comfort_ride, comfort_travel, game_system,
    lobby_rtti::{self as rt, A},
    menu_rt, vr_perks,
};
use crate::script_call::Value;
use cvr_body::comfort::{Motion, Route};
use cvr_body::comfort_skip::{self as input, Segment};
use cvr_render::cpp_services as live;
use cvr_settings::live_controls::{MOTION_WARNINGS, SKIP_HOLD};
use red4ext_abi::handle::Handle;
use std::sync::atomic::Ordering::Relaxed;

#[derive(Default)]
pub(super) struct State {
    pub(super) dialogue: bool,
    next_choice_hint: u64,
    next_permission_check: u64,
    native_skip: bool,
    token: u64,
    since: u64,
    announced: bool,
    next_warning: u64,
    fast_forward: Option<(u64, u64)>,
    trip: Option<(u64, comfort_travel::Destination)>,
    last_request: Option<u64>,
}

fn say(zh: &str, en: &str) {
    let lang = super::menu_data::language();
    let message = if lang.starts_with("zh") { zh } else { en };
    super::scanner_hud::say(message);
    cvr_host::log!("[comfort] {en}\n");
}

fn warning() {
    say(
        "这段暂时无法跳过，连续移动可能会晕。",
        "Cannot skip this section now. Continuous motion may cause discomfort.",
    );
}

fn ride_hint() {
    say(
        "请选择游戏里的「跳过行驶阶段」。乘车可能会晕。",
        "Choose Skip Ride in the game. The ride may cause discomfort.",
    );
}

fn choice_hint() {
    say(
        "移动杆上下选择，松开回中后按 A 或 X 确认。",
        "Move stick up or down to select. Centre it, then press A or X to confirm.",
    );
}

fn interface() -> Handle {
    h(&game_system("GetSceneSystem"), "GetScriptInterface", &[])
}

fn active(si: &Handle, mode: i32) -> Option<bool> {
    m::<bool>(si, "IsFastForwardingActive", &[Value::Int32(mode)]).ok()
}

// These are the actual interaction and dialogue choice lists. Do not send
// any generic confirm/exit action, even when only one choice is visible.
fn choices_clear(player: &Handle) -> bool {
    if !matches!(boards::hub_choices_cached(player), Ok(Ok(None | Some(0)))) {
        return false;
    }
    let checked = || -> Option<bool> {
        let defs = boards::defs().ok()?;
        let def = boards::definition(&defs, "UIInteractions").ok()?;
        let bb = boards::system_board(def).ok()?;
        if bb.is_null() {
            return None;
        }
        let f = boards::field(def, "DialogChoiceHubs").ok()?;
        let v = rt::call(&bb, "GetVariant", &[A::P(f.cast_const())])?;
        let Some(inner) = menu_rt::variant_inner(&v) else {
            return Some(true);
        };
        let list = inner.f("choiceHubs")?;
        for i in 0..list.len() {
            if list.at(i)?.f("choices")?.len() != 0 {
                return Some(false);
            }
        }
        Some(true)
    };
    checked() == Some(true)
}

fn can_forward(player: &Handle, segment: Segment, tier: i32) -> bool {
    if !matches!(segment, Segment::Scene | Segment::Passenger)
        || !cvr_engine::game_build::supported()
        || super::teleport::external_camera()
        || live::cvr_cpp_is_driving()
        || live::cvr_cpp_ui_popup_open() != 0
        || m::<bool>(player, "IsInCombat", &[]) != Ok(false)
        || !choices_clear(player)
    {
        return false;
    }
    // A staged on-foot scene can allow fast-forward before its HUD prompt.
    // In a vehicle require the game's actual permission hint as well.
    let hint = vr_perks::has_status_effect(player, "GameplayRestriction.FastForwardHintActive");
    if !hint && !(segment == Segment::Scene && matches!(tier, 2..=4)) {
        return false;
    }
    let si = interface();
    active(&si, 1) == Some(false)
        && active(&si, 0) == Some(false)
        && m::<bool>(&si, "IsFastForwardingAllowed", &[Value::Int32(0)]) == Ok(true)
}

fn category(motion: Motion, route: Route, tier: i32, driving: bool, prompt: bool) -> Segment {
    if motion.native_only || route == Route::Off {
        return Segment::None;
    }
    if motion.vehicle {
        return if driving { Segment::Driver } else { Segment::Passenger };
    }
    if motion.elevator {
        return Segment::Elevator;
    }
    if motion.ladder || route == Route::Ladder {
        return Segment::Ladder;
    }
    if motion.traversal {
        return Segment::Traversal;
    }
    if motion.in_water {
        return if route.water() { Segment::None } else { Segment::Swim };
    }
    if motion.scene || motion.loco == 9 || tier >= 2 || prompt {
        return Segment::Scene;
    }
    if motion.pushed || route == Route::Scripted {
        return Segment::Traversal;
    }
    if route == Route::Foot {
        Segment::Travel
    } else {
        Segment::None
    }
}

impl State {
    pub(super) fn stop(&mut self) {
        super::dialogue_input::reset();
        self.dialogue = false;
        self.native_skip = false;
        self.next_permission_check = 0;
        self.stop_request();
    }

    fn stop_request(&mut self) {
        self.trip = None;
        if self.fast_forward.take().is_some() {
            let si = interface();
            if active(&si, 0) == Some(true) && active(&si, 1) == Some(false) {
                let _ = m::<()>(&si, "FastForwardingDeactivate", &[]);
            }
        }
    }

    fn confirm_trip(&mut self, player: &Handle, now: u64) {
        if let Some((_, target)) = self.trip.take().filter(|(until, _)| now < *until) {
            match comfort_travel::travel(player, &target) {
                Ok(()) => say("已请求快速旅行，请等待游戏确认。", "Fast travel requested. Waiting for the game."),
                Err(reason) => {
                    cvr_host::log!("[comfort] travel declined: {reason}\n");
                    say(
                        "目的地或状态已变化，已取消快速旅行。",
                        "Destination or conditions changed. Travel cancelled.",
                    );
                }
            }
            return;
        }
        match comfort_travel::find(player) {
            Ok(target) => {
                let (name, distance) = (&target.name, target.distance);
                say(
                    &format!("{name} · 距标记 {distance:.0} 米。8 秒内再次请求确认快旅。"),
                    &format!("{name} · {distance:.0} m from pin. Request again within 8 s to confirm."),
                );
                self.trip = Some((now + 8000, target));
            }
            Err(reason) => {
                cvr_host::log!("[comfort] travel unavailable: {reason}\n");
                let message = match reason {
                    "Exit the vehicle and stand on the ground" => "请先下车，在平地上站稳后再请求快旅。",
                    "Set a custom waypoint on the world map" => "请先在地图上放置自定义标记，再回到游戏中请求快旅。",
                    "No unlocked fast travel point near the waypoint" => "标记周围 500 米内没有找到可用的已解锁快旅站。",
                    _ => "当前不能快速旅行。如需自行驾驶，请留意可能出现的眩晕。",
                };
                say(message, reason);
            }
        }
    }

    fn announce(&mut self, player: &Handle, segment: Segment, tier: i32) {
        if segment == Segment::Passenger && comfort_ride::has_ride_prompt(player) {
            ride_hint();
        } else if segment == Segment::Driver {
            say(
                "驾驶可能会晕。可先停车下车，标点后用快旅代替驾驶。",
                "Driving may cause discomfort. Park and exit to use fast travel near your map pin.",
            );
        } else if self.native_skip || can_forward(player, segment, tier) {
            if SKIP_HOLD.load(Relaxed) {
                say(
                    "这段可能会晕。按 B 请求跳过，或长按手柄菜单键 0.6 秒。",
                    "Motion may cause discomfort. Press B to skip or hold Menu for 0.6 s.",
                );
            } else {
                say(
                    "这段可能会晕。按 B 或在移动与舒适度中请求跳过。",
                    "Motion may cause discomfort. Press B or request a skip under Movement & Comfort.",
                );
            }
        } else {
            warning();
        }
    }

    pub(super) fn update(&mut self, player: &Handle, motion: Motion, route: Route, tier: i32, now: u64) {
        let focused = cvr_xr::events::cvr_xr_session_shared_ref().focused.load(Relaxed);
        let ready = focused
            && live::cvr_cpp_menu_mode() == 0
            && !super::menu_main::is_open()
            && !live::cvr_cpp_lobby_world_shown()
            && !player.is_null();
        let prompt = ready && !motion.native_only && vr_perks::has_status_effect(player, "GameplayRestriction.FastForwardHintActive");
        let segment = if ready {
            category(motion, route, tier, live::cvr_cpp_is_driving(), prompt)
        } else {
            Segment::None
        };
        // The native skip button only sends a player press. A Menu
        // fast-forward request still needs a fresh, stricter check below.
        let live_input = ready
            && !motion.native_only
            && live::cvr_cpp_ui_popup_open() == 0
            && boards::in_menu_cached(player).ok() == Some(Some(false))
            && super::game_paused() == Ok(false);
        if !live_input || !matches!(segment, Segment::Scene | Segment::Passenger) || self.fast_forward.is_some() {
            self.native_skip = false;
            self.next_permission_check = 0;
        } else if now >= self.next_permission_check || Segment::from_token(self.token) != segment {
            self.next_permission_check = now + 100;
            self.native_skip = !super::teleport::external_camera()
                && !live::cvr_cpp_is_driving()
                && m::<bool>(player, "IsInCombat", &[]) == Ok(false)
                && (prompt || (self.native_skip && active(&interface(), 0) == Some(true)) || can_forward(player, segment, tier));
        }
        let choosing = super::dialogue_input::update(player, live_input, self.native_skip);
        if self.dialogue != choosing {
            cvr_host::log!("[comfort] dialogue choices={choosing} tier={tier}\n");
        }
        // A reply can appear on foot at tier 1. It always takes precedence
        // over teleport, map travel and any outstanding skip request.
        let token = input::publish(if choosing { Segment::Scene } else { segment });
        if token != self.token {
            self.stop_request();
            self.token = token;
            self.since = now;
            self.announced = false;
        }
        let request = input::take(token, now);
        if choosing {
            if !self.dialogue || self.fast_forward.is_some() || self.trip.is_some() {
                self.stop_request();
                cvr_body::teleport::publish(None);
                cvr_body::teleport::blink().cancel();
            }
            if request || (!self.dialogue && now >= self.next_choice_hint) {
                choice_hint();
                self.next_choice_hint = now + 6000;
            }
            self.dialogue = true;
            return;
        }
        if self.dialogue {
            self.dialogue = false;
            self.since = now;
            self.announced = false;
            self.next_permission_check = 0;
            // A held Menu gesture from the choice must not skip the reply.
            input::publish(Segment::None);
            return;
        }
        if request {
            // A movement preview must never survive a skip or a fast trip request.
            cvr_body::teleport::publish(None);
            cvr_body::teleport::blink().cancel();
        }
        if let Some((start, deadline)) = self.fast_forward {
            // Stop only the one bounded request initiated by this mod.
            if request
                || now >= deadline
                || !ready
                || !choices_clear(player)
                || super::game_paused() != Ok(false)
                || live::cvr_cpp_ui_popup_open() != 0
                || m::<bool>(player, "IsInCombat", &[]) != Ok(false)
            {
                self.stop();
            } else if now >= start + 150 && active(&interface(), 0) != Some(true) {
                self.fast_forward = None;
            }
            return;
        }
        if !ready || segment == Segment::None {
            return;
        }
        if !request {
            if !self.announced
                && segment != Segment::Travel
                && now
                    >= self.since
                        + if matches!(segment, Segment::Driver | Segment::Passenger | Segment::Elevator) {
                            80
                        } else {
                            350
                        }
                && now >= self.next_warning
                && MOTION_WARNINGS.load(Relaxed)
                && super::game_paused() == Ok(false)
                && boards::in_menu_cached(player).ok() == Some(Some(false))
            {
                self.announced = true;
                self.next_warning = now + 5000;
                self.announce(player, segment, tier);
            }
            return;
        }
        if self.last_request.is_some_and(|t| now < t + 400) {
            return;
        }
        self.last_request = Some(now);
        self.announced = true;
        self.next_warning = now + 3000;
        if super::game_paused() != Ok(false)
            || boards::in_menu_cached(player).ok() != Some(Some(false))
            || m::<bool>(player, "IsDead", &[]) != Ok(false)
            || m::<bool>(player, "IsInCombat", &[]) != Ok(false)
            || live::cvr_cpp_ui_popup_open() != 0
        {
            self.trip = None;
            warning();
            return;
        }
        match segment {
            Segment::Travel => self.confirm_trip(player, now),
            Segment::Driver => self.announce(player, segment, tier),
            Segment::Passenger if comfort_ride::has_ride_prompt(player) => ride_hint(),
            _ if can_forward(player, segment, tier) => {
                let si = interface();
                if m::<()>(&si, "FastForwardingActivate", &[Value::Int32(0)]).is_ok() {
                    self.fast_forward = Some((now, now + 1600));
                    cvr_host::log!("[comfort] requested one scene fast forward\n");
                } else {
                    warning();
                }
            }
            _ => warning(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ride_or_controlled_scene_never_offers_blind_fast_travel() {
        let foot = Motion {
            enabled: true,
            ..Motion::default()
        };
        assert_eq!(category(foot, Route::Foot, 1, false, false), Segment::Travel);
        assert_eq!(category(foot, Route::Foot, 1, false, true), Segment::Scene);
        assert_eq!(category(foot, Route::Foot, 2, false, false), Segment::Scene);
        let car = Motion {
            vehicle: true,
            scene: true,
            ..foot
        };
        assert_eq!(category(car, car.route(), 3, false, true), Segment::Passenger);
        assert_eq!(category(car, car.route(), 1, true, false), Segment::Driver);
        assert_eq!(category(foot, Route::Off, 1, false, false), Segment::None);
        assert_eq!(
            category(Motion { native_only: true, ..car }, Route::Native, 1, false, true),
            Segment::None
        );
    }

    #[test]
    fn unsupported_movement_gets_a_warning_instead_of_a_ride_or_scene_request() {
        let foot = Motion {
            enabled: true,
            ..Motion::default()
        };
        for (motion, expected) in [
            (Motion { elevator: true, ..foot }, Segment::Elevator),
            (Motion { ladder: true, ..foot }, Segment::Ladder),
            (Motion { traversal: true, ..foot }, Segment::Traversal),
            (Motion { in_water: true, ..foot }, Segment::Swim),
        ] {
            assert_eq!(category(motion, motion.route(), 1, false, false), expected);
        }
        let sea = Motion {
            in_water: true,
            water: 1,
            water_known: true,
            ..foot
        };
        assert_eq!(category(sea, sea.route(), 1, false, false), Segment::None);
    }
}
