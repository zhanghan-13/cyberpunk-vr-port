//! Single-player comfort locomotion. Sample the world on the game thread, never
//! inside XInput or on the compositor thread. A preview is not a permission
//! to move: check the same destination again under the submitted blackout.
use super::{belt, boards, game_system, view};
use crate::script_call::Value;
use cvr_body::comfort::{self, Motion, Route, Router};
use cvr_body::teleport::{self, blink, Action, Gesture, Kind, Stick};
use cvr_body::teleport_aim;
use cvr_body::teleport_ground::{assisted_landing_result, jump_landing, landing, LandingFailure};
use cvr_render::cpp_services as live;
use cvr_render::teleport_marker::{set_teleport_arc, set_teleport_marker};
use cvr_rig::teleport_pointer::current as teleport_pointer;
use cvr_rig::vrik::{body_heading, climb_traversal, nightcoop, physhands, swimming_input, workspot_camera};
use red4ext_abi::handle::Handle;
use std::sync::{LazyLock, Mutex};

type Point = [f32; 3];
#[derive(Clone, Copy)]
struct Preview {
    start: Point,
    dest: Point,
    delta: Stick,
    kind: Kind,
}
#[derive(Default)]
struct State {
    skip: super::comfort_skip::State,
    gesture: Gesture,
    player: usize,
    preview: Option<Preview>,
    aim: teleport_aim::AimFilter,
    rejected: Option<(LandingFailure, u64)>,
    next_rejection_log: u64,
    router: Router,
    water_check: Option<(u64, bool)>,
    workspot: Option<bool>,
    last_position: Option<(u64, Point, [f32; 2])>,
    ignore_motion_until: u64,
    accepted: u32,
    requested: Option<Point>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);

pub(super) fn reset() {
    crate::player_camera_state::clear_passenger_seat();
    workspot_camera::publish(None);
    super::dialogue_input::reset();
    cvr_body::comfort_skip::publish(cvr_body::comfort_skip::Segment::None);
    comfort::set_route(Route::Off);
    teleport::publish(None);
    *STATE.lock().unwrap_or_else(|p| p.into_inner()) = State::default();
    set_teleport_marker(None);
    blink().cancel();
}

fn position(player: &Handle) -> Option<Point> {
    let [x, y, z, _] = belt::m::<[f32; 4]>(player, "GetWorldPosition", &[]).ok()?;
    [x, y, z].iter().all(|v| v.is_finite()).then_some([x, y, z])
}

/// The port uses one camera path for both standalone story shots and
/// braindances. Only an explicitly confirmed story shot may use the seat hold.
pub(super) fn external_camera() -> bool {
    live::cvr_cpp_remote_cam_on()
        || live::cvr_cpp_in_braindance()
        || ((live::cvr_cpp_braindance_active() || live::cvr_cpp_device_cam_active()) && !workspot_camera::story_camera())
}

fn camera_context(player: &Handle, motion: Motion) -> Option<(bool, i32)> {
    use std::sync::atomic::Ordering::Relaxed;
    if !cvr_settings::live_controls::WORKSPOT_SNAP.load(Relaxed)
        || motion.native_only
        || motion.traversal
        || motion.in_water
        || motion.ladder
        || motion.elevator
        || !cvr_xr::events::cvr_xr_session_shared_ref().focused.load(Relaxed)
        || live::cvr_cpp_menu_mode() != 0
        || super::menu_main::is_open()
        || external_camera()
        || super::vr_perks::finisher_action_active()
        || super::game_paused().ok()?
        || boards::in_menu_cached(player).ok()??
        || belt::m::<bool>(player, "IsInCombat", &[]).ok()?
        || belt::m::<bool>(player, "IsDead", &[]).ok()?
    {
        return None;
    }
    let board = boards::psm_board(player).ok()?;
    if board.is_null() {
        return None;
    }
    let read = |field| boards::get::<i32>(&board, "GetInt", boards::cached_field("PlayerStateMachine", field).ok()?).ok();
    if read("Takedown")? != 0 {
        return None;
    }
    let vehicle = read("Vehicle")?;
    if motion.vehicle || vehicle != 0 {
        // The mount, PSM transition and script handoff need not arrive
        // together. Exclude combat, turret and unknown camera states.
        let vehicle = if vehicle == 0 { live::cvr_cpp_pose_vehicle_state() } else { vehicle };
        return matches!(vehicle, 0 | 1 | 3 | 4 | 7).then_some((false, vehicle));
    }
    if read("IsInWorkspot") == Some(1) || motion.loco == 9 {
        return Some((true, 0));
    }
    let system = game_system("GetWorkspotSystem");
    if system.is_null() {
        return None;
    }
    belt::m::<bool>(&system, "IsActorInWorkspot", &[Value::Handle(player)]).ok().map(|inside| (inside, 0))
}

fn route(state: &mut State, player: &Handle, now: u64) -> Route {
    if player.is_null() || live::cvr_cpp_lobby_world_shown() {
        crate::player_camera_state::clear_passenger_seat();
        workspot_camera::publish(None);
        state.workspot = None;
        super::dialogue_input::reset();
        cvr_body::comfort_skip::publish(cvr_body::comfort_skip::Segment::None);
        cvr_gpu::caption::notice::clear();
        state.skip = Default::default();
        return Route::Off;
    }
    let (loco, detailed, _) = super::vrik::locomotion_snapshot();
    let water = cvr_rig::vrik::swimming_input::comfort_state();
    let wet = water != 0 || swimming_input::cvr_swimming_active();
    let p = position(player);
    let water_known = if wet {
        if !state.water_check.is_some_and(|(at, _)| now < at + 250) {
            state.water_check = Some((now, p.is_some_and(|p| super::teleport_water::supported(player, p))));
        }
        state.water_check.is_some_and(|(_, known)| known)
    } else {
        state.water_check = None;
        false
    };
    // Catch an unannounced shove, platform or scripted walk even before a
    // locomotion transition. Do not count room-scale walking or our own step.
    let sample = cvr_xr::tracking::roomscale_sample();
    let movement = p.filter(|_| sample.valid).map(|p| (now, p, [sample.head.x, sample.head.y]));
    let pushed = !wet
        && now >= state.ignore_motion_until
        && state
            .last_position
            .zip(movement)
            .is_some_and(|((at, a, h), (_, b, k))| comfort::forced_motion(now.saturating_sub(at), a, b, h, k));
    state.last_position = movement;
    let tier = live::cvr_cpp_pose_scene_tier();
    let motion = Motion {
        enabled: true,
        native_only: nightcoop::loaded(),
        pushed,
        vehicle: crate::player_camera_state::cvr_mounted_vehicle_identity() != 0 || live::cvr_cpp_pose_vehicle_state() > 0,
        scene: comfort::cinematic(tier)
            || live::cvr_cpp_braindance_active()
            || live::cvr_cpp_in_braindance()
            || live::cvr_cpp_device_cam_active()
            || super::vr_perks::finisher_action_active(),
        elevator: lift_moving(player),
        ladder: live::cvr_cpp_ladder_active(),
        traversal: cvr_rig::vrik::roomscale_move::blade_traversal_active() || super::vrik::body_carrying_state() != 0,
        loco,
        detailed,
        water,
        in_water: wet,
        water_known,
    };
    let next = state.router.update(now, motion);
    let camera = camera_context(player, motion);
    let workspot = camera.map(|(inside, _)| inside);
    if state.workspot != workspot && (state.workspot == Some(true) || workspot == Some(true)) {
        cvr_host::log!("[comfort] workspot={workspot:?} tier={tier} loco={loco}\n");
    }
    state.workspot = workspot;
    if let Some((_, vehicle)) = camera.filter(|&(_, v)| motion.vehicle || v != 0) {
        let id = crate::player_camera_state::cvr_mounted_vehicle_identity();
        let car = if id != 0 && workspot_camera::boarding() {
            let mounted = super::menu_data::mounted();
            (mounted.instance as usize == id).then(|| position(&mounted)).flatten().map(|p| (id, p))
        } else {
            None
        };
        workspot_camera::publish_mount(id == 0 || matches!(vehicle, 0 | 4), car);
    } else {
        workspot_camera::publish(workspot);
    }
    state.skip.update(player, motion, next, tier, now, p);
    if next != comfort::route() {
        cvr_host::log!(
            "[comfort] route={next:?} tier={tier} scene={} vehicle={} loco={loco}/{detailed} water={water} pushed={pushed}\n",
            motion.scene,
            motion.vehicle
        );
    }
    next
}

// PhysHands also disables arm physics in a parked cab. A parked cab must
// allow teleporting through an open door. Recheck at release as well as
// in the router and fail closed during an unavailable blackboard read.
fn lift_moving(player: &Handle) -> bool {
    if !physhands::in_moving_elevator() { return false; }
    let moving = || {
        let bb = boards::psm_board(player).ok()?;
        if bb.is_null() { return None; }
        let field = boards::cached_field("PlayerStateMachine", "IsPlayerInsideMovingElevator").ok()?;
        boards::get::<bool>(&bb, "GetBool", field).ok()
    };
    moving().unwrap_or(true)
}

fn origin(player: &Handle, kind: Kind) -> Option<(Point, Stick)> {
    checked_origin(player, kind, false)
}

fn checked_origin(player: &Handle, kind: Kind, attached: bool) -> Option<(Point, Stick)> {
    if player.is_null()
        || super::game_paused().ok()?
        || nightcoop::loaded()
        || lift_moving(player)
        || climb_traversal::is_cct_owned()
        || super::vrik::body_carrying_state() != 0
        || !belt::m::<bool>(player, "IsAttached", &[]).ok()?
        || belt::m::<bool>(player, "IsDead", &[]).ok()?
    {
        return None;
    }
    let bb = boards::psm_board(player).ok()?;
    if bb.is_null() {
        return None;
    }
    let field = |name| boards::cached_field("PlayerStateMachine", name).ok();
    let int = |name| boards::get::<i32>(&bb, "GetInt", field(name)?).ok();
    // Staged and limited gameplay can still be player-driven. Recheck actual
    // camera/animation ownership both when previewing and under the blink.
    let tier = int("SceneTier")?;
    if !(0..=3).contains(&tier)
        || live::cvr_cpp_braindance_active()
        || live::cvr_cpp_in_braindance()
        || live::cvr_cpp_device_cam_active()
        || int("Vehicle")? != 0
        || int("Takedown")? != 0
        || int("IsInWorkspot")? != 0
        || super::blade::psm_bool(player, "IsInLoreAnimationScene")
        || boards::in_menu_cached(player).ok()? != Some(false)
    {
        return None;
    }
    if attached {
        if comfort::route() != Route::Ladder
            || !live::cvr_cpp_ladder_active()
            || !matches!(int("LocomotionDetailed")?, 10..=12)
            || int("Swimming")? != 0
        {
            return None;
        }
    } else if let Kind::Swim { dive, .. } = kind {
        let wanted = if dive { Route::Diving } else { Route::Surface };
        if comfort::route() != wanted || int("Swimming")? != if dive { 2 } else { 1 } {
            return None;
        }
    } else if comfort::route() != Route::Foot
        || !boards::get::<bool>(&bb, "GetBool", field("IsOnGround")?).ok()?
        || !matches!(int("Locomotion")?, 0 | 1)
        || int("Swimming")? != 0
        || int("HighLevel")? == 6
    {
        return None;
    }
    let p = position(player)?;
    let f = belt::m::<[f32; 4]>(player, "GetWorldForward", &[]).ok()?;
    if !(0.5..=1.5).contains(&f[0].hypot(f[1])) {
        return None;
    }
    Some((p, [f[0], f[1]]))
}

pub(super) fn scene_rays() -> Option<impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>> {
    let sq = game_system("GetSpatialQueriesSystem");
    if sq.is_null() {
        return None;
    }
    Some(move |a: Point, b: Point, floor: bool| {
        let ray = |method, group| {
            view::raycast(
                sq.instance,
                method,
                a.map(f64::from),
                b.map(f64::from),
                group,
                &[Value::Bool(false), Value::Bool(false)],
            )
            .map(|hit| hit.map(|p| p.map(|x| x as f32)))
            .map_err(|_| ())
        };
        if !floor {
            // Include moving blockers in the path check, never as support.
            if let Some(hit) = ray("SyncRaycastByQueryPreset", "PlayerBlocker")? {
                return Ok(Some(hit));
            }
        }
        // On a sloped arc the first surface may not be the higher one.
        let solid = ray("SyncRaycastByCollisionGroup", "Static")?;
        if !floor && solid.is_some() {
            return Ok(solid);
        }
        let terrain = ray("SyncRaycastByCollisionGroup", "Terrain")?;
        let distance = |p: Point| (0..3).map(|i| (p[i] - a[i]).powi(2)).sum::<f32>();
        Ok(match (solid, terrain) {
            (Some(p), Some(q)) => Some(if distance(p) <= distance(q) { p } else { q }),
            _ => solid.or(terrain),
        })
    })
}

fn probe(from: Point, delta: Stick, kind: Kind, rays: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>) -> Option<Point> {
    if let Kind::Swim { vertical, dive, .. } = kind {
        return cvr_body::teleport_water::landing(from, delta, dive, vertical, super::teleport_water::water_level, rays);
    }
    if kind == Kind::Jump {
        jump_landing(from, delta, rays)
    } else {
        landing(from, delta, rays)
    }
}

fn commit(player: &Handle, preview: Preview, release: teleport::Input) -> Option<()> {
    let Preview { start, dest, delta, kind } = preview;
    let (from, [fx, fy]) = origin(player, kind)?;
    let delta = if matches!(kind, Kind::Swim { .. }) {
        delta
    } else {
        [dest[0] - from[0], dest[1] - from[1]]
    };
    if let Kind::Point { side } = kind {
        teleport_pointer(side)?;
    }
    let at = probe(from, delta, kind, scene_rays()?)?;
    if !teleport::same_landing(start, from, dest, at) {
        return None;
    }
    let facility = game_system("GetTeleportationFacility");
    if !teleport::read_input().still_released(release) || !tracking_live() || !blink().covered(teleport::now_ms()) {
        return None;
    }
    warp(&facility, player, at, [fx, fy])?;
    blink().moved(teleport::now_ms());
    cvr_host::log!("[comfort] single teleport requested {kind:?} {from:?} -> {at:?}\n");
    Some(())
}

pub(super) fn ladder_origin(player: &Handle, attached: bool) -> Option<(Point, Stick)> {
    if !tracking_live() || external_camera() || belt::m::<bool>(player, "IsInCombat", &[]) != Ok(false) {
        return None;
    }
    checked_origin(player, Kind::Walk, attached)
}

pub(super) fn cross_ladder(player: &Handle, goal: Point, attached: bool) -> Option<()> {
    let (_, facing) = ladder_origin(player, attached)?;
    warp(&game_system("GetTeleportationFacility"), player, goal, facing)
}

fn warp(facility: &Handle, player: &Handle, at: Point, [fx, fy]: Stick) -> Option<()> {
    let pos = [at[0], at[1], at[2], 1.0];
    let rot = [0.0f32, 0.0, (-fx).atan2(fy).to_degrees()];
    belt::m::<()>(facility, "Teleport", &[Value::Handle(player), Value::Ptr(pos.as_ptr().cast()), Value::Ptr(rot.as_ptr().cast())]).ok()?;
    physhands::note_teleport();
    Some(())
}

fn tracking_live() -> bool {
    let sample = cvr_xr::tracking::roomscale_sample();
    sample.valid
        && cvr_xr::tracking::now_us().saturating_sub(sample.stamp_us) < 150_000
        && !cvr_xr::tracking::recenter_pending()
        && cvr_xr::input::teleport_input_live()
}

/// Passive diagnostics for headset-free runs. A successful Teleport call
/// is distinct from arriving there, so report both the target and live feet.
pub(super) fn status() -> String {
    let player = belt::player();
    let at = (!player.is_null()).then(|| position(&player)).flatten();
    let (accepted, requested, preview) = {
        let state = STATE.lock().unwrap_or_else(|p| p.into_inner());
        (state.accepted, state.requested, state.preview.map(|p| p.dest))
    };
    let input = teleport::read_input();
    let eligible = if comfort::route().water() {
        Kind::Swim {
            dive: comfort::route() == Route::Diving,
            vertical: 0.,
            vertical_only: false,
        }
    } else {
        Kind::Walk
    };
    let facing = origin(&player, eligible).map(|(_, f)| f);
    let target = game_system("GetTargetingSystem");
    let looked = super::lobby_rtti::obj(
        &target,
        "GetLookAtObject",
        &[super::lobby_rtti::A::H(&player), super::lobby_rtti::A::B(false), super::lobby_rtti::A::B(false)],
    );
    let look = (!looked.is_null())
        .then(|| (belt::class_name(&looked), position(&looked), belt::m::<[f32; 4]>(&looked, "GetWorldForward", &[]).ok()));
    let info = serde_json::json!({
        "look": look,
        "route": format!("{:?}", comfort::route()),
        "tracking": tracking_live(),
        "dialogue": format!("{:?}", cvr_input::dialogue::current(teleport::now_ms())),
        "settingsVisible": cvr_body::vr_overlay::cvr_vrui_visible(),
        "boarding": workspot_camera::boarding(),
        "padre": super::comfort_padre::diagnostic(),
        "waterLevel": at.and_then(|p| super::teleport_water::water_level(p).ok().flatten()),
        "cab": physhands::in_moving_elevator(),
        "liftMoving": lift_moving(&player),
        "ride": format!("{:?}", cvr_body::comfort_skip::ride_status(cvr_body::comfort_skip::current())),
        "stick": input.stick, "mode": cvr_settings::lc!(xrMovementSpeedMode),
        "gesture": format!("{:?}", input.kind),
        "position": at, "target": requested, "preview": preview, "accepted": accepted,
        "eligibleForward": facing,
        "scene": live::cvr_cpp_pose_scene_tier(),
        "vehicle": live::cvr_cpp_pose_vehicle_state(), "water": swimming_input::comfort_state(),
        "motion": super::vrik::locomotion_snapshot(),
    });
    format!("comfort {info}")
}

impl State {
    fn walking_target(
        &mut self,
        start: Point,
        delta: Stick,
        now: u64,
        rays: impl FnMut(Point, Point, bool) -> Result<Option<Point>, ()>,
    ) -> Option<Point> {
        let delta = super::comfort_padre::alley(start, delta);
        match assisted_landing_result(start, delta, rays) {
            Ok(hit) => {
                self.rejected = None;
                Some(hit)
            }
            Err(reason) => {
                self.aim.rejected();
                let since = self.rejected.filter(|(r, _)| *r == reason).map_or(now, |(_, since)| since);
                self.rejected = Some((reason, since));
                // Keep diagnostics in the log only, never on the headset.
                if now >= since + 420 && now >= self.next_rejection_log {
                    self.next_rejection_log = now + 4500;
                    cvr_host::log!("[comfort] landing rejected {reason:?} requested={:.2}m\n", delta[0].hypot(delta[1]));
                }
                None
            }
        }
    }
}

/// None hides the marker. An invalid target still gets a red preview.
fn preview(player: &Handle, stick: Stick, kind: Kind, state: &mut State, now: u64) -> Option<(Preview, bool)> {
    let (start, forward) = origin(player, kind)?;
    let mut rays = scene_rays()?;
    // SAFETY: read the current character's live heading on the gameplay thread.
    let yaw = cvr_xr::tracking::cvr_xr_hmd_yaw_rel_to_body() - unsafe { body_heading::cvr_body_heading_offset() };
    if let Kind::Point { side } = kind {
        let (hand, direction) = teleport_pointer(side)?;
        let (hand, direction) = state.aim.ray(now, hand, direction);
        let range = cvr_settings::live_controls::TELEPORT_RANGE_M.load(std::sync::atomic::Ordering::Relaxed);
        let arc = teleport_aim::trace(start, hand, direction, range as f32, |a, b| rays(a, b, true))?;
        let delta = state.aim.request(now, [arc.target[0] - start[0], arc.target[1] - start[1]]);
        let hit = state.walking_target(start, delta, now, rays);
        let dest = hit.unwrap_or([start[0] + delta[0], start[1] + delta[1], start[2]]);
        let actual = [dest[0] - start[0], dest[1] - start[1]];
        let cue = teleport_aim::cue(actual, forward, yaw);
        set_teleport_arc(hand, dest, arc.lift(dest), actual[0].hypot(actual[1]), hit.is_some(), cue, forward);
        return Some((
            Preview {
                start,
                dest,
                delta: actual,
                kind,
            },
            hit.is_some(),
        ));
    }
    state.aim = Default::default();
    let delta = kind.delta(stick, forward, yaw)?;
    let hit = if kind == Kind::Walk {
        state.walking_target(start, delta, now, rays)
    } else {
        state.rejected = None;
        probe(start, delta, kind, rays)
    };
    let dest = hit.unwrap_or([start[0] + delta[0], start[1] + delta[1], start[2]]);
    let [x, y] = stick;
    let cue = match kind {
        Kind::Swim { vertical_only, .. } => {
            let [x, y] = if vertical_only { [0., 0.] } else { [x, y] };
            [x, y, (dest[2] - start[2]) / 1.5]
        }
        _ => [x, y, 0.],
    };
    set_teleport_marker(Some((dest, hit.is_some(), cue)));
    Some((Preview { start, dest, delta, kind }, hit.is_some()))
}

pub(super) fn tick() {
    let enabled = cvr_settings::lc!(xrMovementSpeedMode) == teleport::MODE;
    let mut slot = STATE.lock().unwrap_or_else(|p| p.into_inner());
    if !enabled {
        if slot.player != 0 || comfort::route() != Route::Off {
            let mut skip = std::mem::take(&mut slot.skip);
            drop(slot);
            skip.stop();
            reset();
        }
        return;
    }
    let mut state = std::mem::take(&mut *slot);
    drop(slot);
    let player = belt::player();
    let id = player.instance as usize;
    if id != state.player {
        cvr_gpu::caption::notice::clear();
        workspot_camera::publish(None);
        super::dialogue_input::reset();
        cvr_body::comfort_skip::publish(cvr_body::comfort_skip::Segment::None);
        state = State {
            player: id,
            ..State::default()
        };
        set_teleport_marker(None);
        blink().cancel();
    }
    let now = teleport::now_ms();
    let next = route(&mut state, &player, now);
    comfort::set_route(next);
    let input = teleport::read_input();
    let lost_hand = matches!(state.preview, Some(Preview { kind: Kind::Point { side }, .. }) if teleport_pointer(side).is_none());
    if !next.can_aim() || state.skip.dialogue || state.workspot == Some(true) || input.stick.is_none() || !tracking_live() || lost_hand {
        state.aim = Default::default();
        state.rejected = None;
        state.gesture = Gesture::default();
        state.preview = None;
        set_teleport_marker(None);
        blink().cancel();
        *STATE.lock().unwrap_or_else(|p| p.into_inner()) = state;
        return;
    }
    let input = state.gesture.for_preview(now, input);
    let covered = blink().covered(now);
    match state.gesture.advance(now, input, covered) {
        Action::Hide => {
            state.aim = Default::default();
            state.rejected = None;
            if state.preview.is_some() {
                blink().cancel();
            }
            state.preview = None;
            set_teleport_marker(None);
        }
        Action::Preview(stick) => {
            state.preview = match preview(&player, stick, input.kind, &mut state, now) {
                Some((p, valid)) => valid.then_some(p),
                None => {
                    state.aim = Default::default();
                    state.rejected = None;
                    set_teleport_marker(None);
                    None
                }
            };
        }
        Action::Keep => {}
        Action::CloseEyes => {
            state.aim = Default::default();
            state.rejected = None;
            set_teleport_marker(None);
            if state.preview.is_some() {
                blink().close(now);
            } else {
                state.gesture = Gesture::default();
            }
        }
        Action::Commit => {
            if let Some(p) = state.preview.take().filter(|p| commit(&player, *p, input).is_some()) {
                state.accepted = state.accepted.saturating_add(1);
                state.requested = Some(p.dest);
                state.ignore_motion_until = now + 300;
            } else {
                blink().cancel();
            }
        }
    }
    *STATE.lock().unwrap_or_else(|p| p.into_inner()) = state;
}
