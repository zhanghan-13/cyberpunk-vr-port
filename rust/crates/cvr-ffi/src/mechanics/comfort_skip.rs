//! Opt-in, one request at a time. No input injection, vehicle exits, quest
//! state overrides, time scaling, camera masks or changes to the world's XR layer.
//! An optional street kid route uses one dedicated, user-controlled flag.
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
    padre: super::comfort_padre::Control,
    next_choice_hint: u64,
    next_permission_check: u64,
    native_skip: bool,
    ride: comfort_ride::Offer,
    next_ride_check: u64,
    token: u64,
    since: u64,
    announced: bool,
    next_warning: u64,
    fast_forward: Option<(u64, u64)>,
    ride_vehicle: usize,
    banner: Option<(&'static str, &'static str)>,
    trip: Option<(u64, comfort_travel::Destination)>,
    last_request: Option<u64>,
}

/// Keep the skip affordance in the headset even when the base game has no
/// Skip Ride widget. Distinguish a route skip from advancing a scene beat.
fn ride_banner(segment: Segment, seated: bool, status: input::RideStatus, advancing: bool, hold: bool)
    -> Option<(&'static str, &'static str)>
{
    use input::RideStatus::*;
    Some(match segment {
        Segment::Driver => ("驾驶中 · 车程跳过仅限乘客", "Driving · Skip Ride is for passengers"),
        Segment::Passenger if !seated => ("正在上车 · 就座后查看车程跳过", "Boarding · Check Skip Ride once seated"),
        Segment::Passenger if advancing && hold => ("正在请求剧情快进 · 再长按菜单键停止", "Advancing · Hold Menu again to stop"),
        Segment::Passenger if advancing => ("正在请求剧情快进", "Requesting scene advance"),
        Segment::Passenger => match status {
            Ready if hold => ("跳过车程 · 长按菜单键 0.6 秒", "Skip Ride · Hold Menu for 0.6 s"),
            Ready => ("跳过车程 · 长按双杆打开设置", "Skip Ride · Hold both sticks for settings"),
            Manual => ("跳过车程 · 请在选项中手动确认", "Skip Ride · Select and confirm in game"),
            Reply => ("跳过车程 · 请先选择回答", "Skip Ride · Choose a reply first"),
            Dialogue if hold => ("长按菜单键尝试快进本段 · B 跳一句", "Hold Menu to advance · B skips one line"),
            Dialogue => ("按 B 跳一句 · 长按双杆查看车程选项", "B skips a line · Hold sticks for settings"),
            Waiting if hold => ("长按菜单键尝试跳过车程 · 短按暂停", "Hold Menu to try Skip Ride · Tap to pause"),
            Waiting => ("跳过车程 · 长按双杆查看是否可用", "Hold both sticks to check Skip Ride"),
        },
        _ => return None,
    })
}

fn same_passenger(owned: usize, current: usize, riding: bool) -> bool {
    owned != 0 && owned == current && riding
}

fn say(zh: &str, en: &str) {
    let lang = super::menu_data::language();
    let message = if lang.starts_with("zh") { zh } else { en };
    let mut lines = super::menu_ink::wrap_text(message, 42, true);
    if lines.len() > 2 {
        // Keep the destination and time limit intact for long station names.
        lines = vec![lines[0].clone(), lines[1..].join(" ")];
    }
    let columns = lines.iter().map(|s| super::menu_ink::display_units(s)).max().unwrap_or(0);
    if !cvr_gpu::caption::notice::show(lines.join("\n"), columns) {
        super::scanner_hud::say(message);
    }
    cvr_host::log!("[comfort] {en}\n");
}

fn warning() {
    say(
        "这段暂时无法跳过，连续移动可能会晕。",
        "Cannot skip this section now. Continuous motion may cause discomfort.",
    );
}

fn ride_hint(offer: comfort_ride::Offer) {
    if offer.direct() {
        say(
            "可跳过行驶。长按双杆半秒打开设置\n点「请求跳过乘车」",
            "Skip Ride available. Hold both sticks\nfor 0.5 s and select Request ride skip.",
        );
    } else {
        say(
            "请在游戏中选中「跳过行驶阶段」并按提示确认。不会自动下车。",
            "Select Skip Ride and use the game's confirmation prompt. No automatic exit.",
        );
    }
}

fn no_ride_skip() {
    say(
        "当前未检测到可跳过的行驶阶段。可短按菜单键暂停。",
        "No ride skip detected yet. Tap Menu to pause.",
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
    let checked = || -> Option<bool> {
        let bb = boards::ui_interactions_board(player).ok()?;
        if bb.is_null() {
            return None;
        }
        let read = |name| {
            let field = boards::cached_field("UIInteractions", name).ok()?;
            rt::call(&bb, "GetVariant", &[A::P(field.cast_const())])
        };
        // The UI keeps old arrays after dismissing a prompt. Only live
        // items can block skipping. Fail closed on unknown fields.
        let interaction = read("InteractionChoiceHub")?;
        if let Some(hub) = menu_rt::variant_inner(&interaction) {
            if hub.f("active")?.bool() && hub.f("choices")?.len() != 0 {
                return Some(false);
            }
        }
        let v = read("DialogChoiceHubs")?;
        let Some(inner) = menu_rt::variant_inner(&v) else {
            return Some(true);
        };
        let list = inner.f("choiceHubs")?;
        for i in 0..list.len() {
            let hub = list.at(i)?;
            if hub.f("activityState")?.num()? != 0. && hub.f("choices")?.len() != 0 {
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
    // The on-screen hint can disappear in a scripted car even while the
    // engine allows skipping a line. Never substitute this for a ride choice.
    let hint = vr_perks::has_status_effect(player, "GameplayRestriction.FastForwardHintActive");
    if !hint && !matches!(tier, 2..=4) {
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
        self.padre = Default::default();
        self.banner = None;
        cvr_gpu::caption::notice::clear();
        super::dialogue_input::reset();
        self.dialogue = false;
        self.native_skip = false;
        self.ride = comfort_ride::Offer::Absent;
        self.next_ride_check = 0;
        self.next_permission_check = 0;
        self.stop_request();
    }

    fn stop_request(&mut self) {
        self.trip = None;
        self.ride_vehicle = 0;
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
        if segment == Segment::Passenger {
            // Keep the live ride status in view, including the door-to-seat
            // transition. It already explains the currently available action.
            return;
        } else if segment == Segment::Driver {
            say(
                "驾驶可能会晕。可先停车下车，标点后用快旅代替驾驶。",
                "Driving may cause discomfort. Park and exit to use fast travel near your map pin.",
            );
        } else if self.native_skip || can_forward(player, segment, tier) {
            say(
                "这段可能会晕。按 B 快进当前台词\n或按住左摇杆，右杆向左拨到底",
                "Motion warning. B skips the current line.\nOr hold L3 and push right stick left.",
            );
        } else {
            warning();
        }
    }

    pub(super) fn update(&mut self, player: &Handle, motion: Motion, route: Route, tier: i32, now: u64, position: Option<[f32; 3]>) {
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
        let passenger = if live_input {
            crate::player_camera_state::passenger_seat(player)
        } else {
            crate::player_camera_state::clear_passenger_seat();
            false
        };
        let riding = passenger && segment == Segment::Passenger;
        let previous_ride = self.ride;
        if !riding {
            self.ride = comfort_ride::Offer::Absent;
            self.next_ride_check = 0;
        } else if now >= self.next_ride_check {
            self.ride = comfort_ride::observe(player);
            self.next_ride_check = now + 100;
        }
        let new_offer = self.ride != previous_ride && self.ride != comfort_ride::Offer::Absent;
        if !live_input
            || !matches!(segment, Segment::Scene | Segment::Passenger)
            || (segment == Segment::Passenger && (!riding || self.ride != comfort_ride::Offer::Absent))
            || self.fast_forward.is_some()
        {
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
        let crouch = live_input
            && !choosing
            && route == Route::Foot
            && !motion.vehicle
            && !motion.scene
            && !motion.traversal
            && !motion.elevator
            && tier < 3
            && matches!(motion.loco, 0 | 1)
            && matches!(motion.detailed, 0..=3)
            && !super::reload::owns_stick_click()
            && !super::reload_frame::game_reloading();
        cvr_input::dialogue::publish_crouch(crouch, now);
        if self.dialogue != choosing {
            cvr_host::log!("[comfort] dialogue choices={choosing} tier={tier}\n");
        }
        // A reply can appear on foot at tier 1. It always takes precedence
        // over teleport, map travel and any outstanding skip request.
        let token = input::publish(if choosing && segment != Segment::Passenger {
            Segment::Scene
        } else {
            segment
        });
        if token != self.token {
            self.stop_request();
            self.token = token;
            self.since = now;
            self.announced = false;
        }
        if segment == Segment::Passenger {
            use input::RideStatus;
            let status = if self.ride.direct() {
                RideStatus::Ready
            } else if self.ride == comfort_ride::Offer::Manual {
                RideStatus::Manual
            } else if choosing {
                RideStatus::Reply
            } else if self.native_skip {
                RideStatus::Dialogue
            } else {
                RideStatus::Waiting
            };
            input::publish_ride(token, status);
        }
        let vehicle = crate::player_camera_state::cvr_mounted_vehicle_identity();
        let request = input::take(token, now);
        let at_car = live_input && !motion.vehicle && !motion.in_water
            && !super::teleport::external_camera() && SKIP_HOLD.load(Relaxed);
        let shortcut = self.padre.update(now, position, at_car, request, player);
        let banner = shortcut.or_else(|| ride_banner(segment, riding, input::ride_status(token),
            self.fast_forward.is_some(), SKIP_HOLD.load(Relaxed)));
        if self.banner != banner {
            self.banner = banner;
            cvr_host::vlog!("[comfort] ride banner: {segment:?} seated={riding} status={:?}\n", input::ride_status(token));
            cvr_gpu::caption::notice::pinned(banner.map(|(zh, en)| {
                let text = if super::menu_data::language().starts_with("zh") { zh } else { en };
                (text, super::menu_ink::display_units(text))
            }));
        }
        if shortcut.is_some() {
            self.stop_request();
            self.dialogue = choosing;
            self.announced = true;
            return;
        }
        // A ride choice may itself be displayed as a dialogue. Give an
        // explicit passenger request a chance before the generic choice guard.
        if riding && (new_offer || request) {
            let offer = if request { comfort_ride::observe(player) } else { self.ride };
            if offer != comfort_ride::Offer::Absent {
                self.stop_request();
                if request && self.last_request.is_none_or(|at| now >= at + 400) {
                    self.last_request = Some(now);
                    let accepted = offer == previous_ride
                        && offer.direct()
                        && !live::cvr_cpp_is_driving()
                        && !super::teleport::external_camera()
                        && m::<bool>(player, "IsInCombat", &[]) == Ok(false)
                        && m::<bool>(player, "IsDead", &[]) == Ok(false)
                        && comfort_ride::request(player, offer);
                    if accepted {
                        say("已向游戏提交跳过行驶请求。", "Ride skip requested.");
                    } else {
                        ride_hint(comfort_ride::Offer::Manual);
                    }
                } else if new_offer {
                    ride_hint(offer);
                }
                self.ride = offer;
                self.dialogue = choosing;
                self.announced = true;
                return;
            }
        }
        if choosing {
            if !self.dialogue || self.fast_forward.is_some() || self.trip.is_some() {
                self.stop_request();
                cvr_body::teleport::publish(None);
                cvr_body::teleport::blink().cancel();
            }
            if request || (!self.dialogue && now >= self.next_choice_hint) {
                if request && segment == Segment::Passenger {
                    say(
                        "请先用左杆选择回答，回中按 A 或 X 确认。需要休息可短按菜单键暂停。",
                        "Choose a reply before trying to skip the ride. Tap Menu to pause.",
                    );
                } else {
                    choice_hint();
                }
                self.next_choice_hint = now + 45000;
            }
            self.dialogue = true;
            return;
        }
        if self.dialogue {
            self.dialogue = false;
            self.since = now;
            // Don't interrupt each answer with a new travel warning.
            self.announced = segment == Segment::Passenger;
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
                || (self.ride_vehicle != 0 && (!same_passenger(self.ride_vehicle, vehicle, riding)
                    || super::teleport::external_camera() || live::cvr_cpp_is_driving()))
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
                self.ride_vehicle = 0;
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
                self.next_warning = now + 20000;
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
            Segment::Passenger if !riding || vehicle == 0 => no_ride_skip(),
            _ if can_forward(player, segment, tier) => {
                // With no named Skip Ride choice, request the scene system's
                // regular fast-forward. Never force a quest flag or choose a
                // line. Stop at the next decision, transfer or locked beat.
                let ride = segment == Segment::Passenger;
                let si = interface();
                if ride && (!same_passenger(vehicle, crate::player_camera_state::cvr_mounted_vehicle_identity(),
                        crate::player_camera_state::passenger_seat(player))
                    || comfort_ride::observe(player) != comfort_ride::Offer::Absent)
                {
                    no_ride_skip();
                } else if m::<()>(&si, "FastForwardingActivate", &[Value::Int32(0)]).is_ok() {
                    self.ride_vehicle = if ride { vehicle } else { 0 };
                    self.fast_forward = Some((now, now + if ride { 8000 } else { 1600 }));
                    cvr_host::log!("[comfort] requested one scene fast forward in {segment:?}\n");
                    if ride {
                        say("已请求快进本段，遇到选择会停止", "Scene advance requested. Stops at choices.");
                    }
                } else {
                    warning();
                }
            }
            Segment::Passenger if self.native_skip => say(
                "当前车程不能整段跳过 · B 可跳一句",
                "No ride skip here. B skips a line.",
            ),
            Segment::Passenger => no_ride_skip(),
            _ => warning(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ride_hints_follow_availability_and_leave_with_the_vehicle() {
        use input::RideStatus::*;
        let text = |s, status, hold| ride_banner(s, true, status, false, hold);
        assert!(text(Segment::Travel, Ready, true).is_none());
        assert!(text(Segment::Scene, Dialogue, true).is_none());
        assert!(text(Segment::Passenger, Ready, true).unwrap().0.contains("0.6"));
        assert!(!text(Segment::Passenger, Ready, false).unwrap().0.contains("菜单键"));
        assert!(text(Segment::Passenger, Reply, true).unwrap().0.contains("回答"));
        assert!(text(Segment::Passenger, Waiting, true).unwrap().0.contains("尝试"));
        assert!(text(Segment::Passenger, Dialogue, true).unwrap().0.contains("本段"));
        assert!(text(Segment::Driver, Ready, true).unwrap().0.contains("仅限乘客"));
        assert!(ride_banner(Segment::Passenger, false, Ready, false, true).unwrap().0.contains("上车"));
    }

    #[test]
    fn advancing_a_ride_requires_the_same_live_passenger_seat() {
        assert!(same_passenger(42, 42, true));
        assert!(!same_passenger(0, 0, true));
        assert!(!same_passenger(42, 43, true));
        assert!(!same_passenger(42, 42, false));
    }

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
