//! Single-player comfort locomotion. Sample the world on the game thread, never
//! inside XInput or on the compositor thread. A preview is not a permission
//! to move: check the same destination again under the submitted blackout.
use super::{belt, boards, game_system, view};
use crate::script_call::Value;
use cvr_body::comfort::{self, Motion, Route, Router};
use cvr_body::teleport::{self, blink, Action, Gesture, Kind, Stick};
use cvr_body::teleport_ground::{jump_landing, landing};
use cvr_render::cpp_services as live;
use cvr_render::teleport_marker::set_teleport_marker;
use cvr_rig::vrik::{body_heading, climb_traversal, nightcoop, physhands, swimming_input};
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
    router: Router,
    water_check: Option<(u64, bool)>,
    last_position: Option<(u64, Point, [f32; 2])>,
    ignore_motion_until: u64,
    accepted: u32,
    requested: Option<Point>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);

pub(super) fn reset() {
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

fn route(state: &mut State, player: &Handle, now: u64) -> Route {
    if player.is_null() || live::cvr_cpp_lobby_world_shown() {
        cvr_body::comfort_skip::publish(cvr_body::comfort_skip::Segment::None);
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
        elevator: physhands::in_moving_elevator(),
        ladder: live::cvr_cpp_ladder_active(),
        traversal: cvr_rig::vrik::roomscale_move::blade_traversal_active() || super::vrik::body_carrying_state() != 0,
        loco,
        detailed,
        water,
        in_water: wet,
        water_known,
    };
    let next = state.router.update(now, motion);
    state.skip.update(player, motion, next, tier, now);
    if next != comfort::route() {
        cvr_host::log!(
            "[comfort] route={next:?} tier={tier} scene={} vehicle={} loco={loco}/{detailed} water={water} pushed={pushed}\n",
            motion.scene,
            motion.vehicle
        );
    }
    next
}

fn origin(player: &Handle, kind: Kind) -> Option<(Point, Stick)> {
    if player.is_null()
        || super::game_paused().ok()?
        || nightcoop::loaded()
        || physhands::in_moving_elevator()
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
    if let Kind::Swim { dive, .. } = kind {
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

fn probe(player: &Handle, from: Point, delta: Stick, kind: Kind) -> Option<Point> {
    if player.is_null() {
        return None;
    }
    let sq = game_system("GetSpatialQueriesSystem");
    if sq.is_null() {
        return None;
    }
    let rays = |a: Point, b: Point, floor: bool| {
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
        // A mesh can overlap a beach or street. A vertical ray lands on the higher surface.
        let solid = ray("SyncRaycastByCollisionGroup", "Static")?;
        if !floor && solid.is_some() {
            return Ok(solid);
        }
        let terrain = ray("SyncRaycastByCollisionGroup", "Terrain")?;
        Ok(match (solid, terrain) {
            (Some(a), Some(b)) => Some(if a[2] >= b[2] { a } else { b }),
            _ => solid.or(terrain),
        })
    };
    if let Kind::Swim { vertical, dive, .. } = kind {
        return cvr_body::teleport_water::landing(from, delta, dive, vertical, super::teleport_water::water_level, rays);
    }
    if kind == Kind::Jump {
        jump_landing(from, delta, rays)
    } else {
        landing(from, delta, rays)
    }
}

fn commit(player: &Handle, preview: Preview, epoch: u64) -> Option<()> {
    let Preview { start, dest, delta, kind } = preview;
    let (from, [fx, fy]) = origin(player, kind)?;
    let delta = if matches!(kind, Kind::Swim { .. }) {
        delta
    } else {
        [dest[0] - from[0], dest[1] - from[1]]
    };
    let at = probe(player, from, delta, kind)?;
    if !teleport::same_landing(start, from, dest, at) {
        return None;
    }
    let facility = game_system("GetTeleportationFacility");
    let latest = teleport::read_input();
    let [x, y] = latest.stick?;
    if latest.epoch != epoch || x.hypot(y) >= 0.15 || !tracking_live() || !blink().covered(teleport::now_ms()) {
        return None;
    }
    let pos = [at[0], at[1], at[2], 1.0];
    let rot = [0.0f32, 0.0, (-fx).atan2(fy).to_degrees()];
    belt::m::<()>(
        &facility,
        "Teleport",
        &[
            Value::Handle(player),
            Value::Ptr(pos.as_ptr().cast()),
            Value::Ptr(rot.as_ptr().cast()),
        ],
    )
    .ok()?;
    physhands::note_teleport();
    blink().moved(teleport::now_ms());
    cvr_host::log!("[comfort] single teleport requested {kind:?} {from:?} -> {at:?}\n");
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
    let info = serde_json::json!({
        "route": format!("{:?}", comfort::route()),
        "tracking": tracking_live(),
        "stick": input.stick, "mode": cvr_settings::lc!(xrMovementSpeedMode),
        "position": at, "target": requested, "preview": preview, "accepted": accepted,
        "eligibleForward": facing,
        "scene": live::cvr_cpp_pose_scene_tier(),
        "vehicle": live::cvr_cpp_pose_vehicle_state(), "water": swimming_input::comfort_state(),
        "motion": super::vrik::locomotion_snapshot(),
    });
    format!("comfort {info}")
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
    if !next.can_aim() || input.stick.is_none() || !tracking_live() {
        state.gesture = Gesture::default();
        state.preview = None;
        set_teleport_marker(None);
        blink().cancel();
        *STATE.lock().unwrap_or_else(|p| p.into_inner()) = state;
        return;
    }
    let covered = blink().covered(now);
    match state.gesture.advance(now, input, covered) {
        Action::Hide => {
            if state.preview.is_some() {
                blink().cancel();
            }
            state.preview = None;
            set_teleport_marker(None);
        }
        Action::Preview(stick) => {
            // Same tracking-relative yaw as the native on-foot input path.
            // SAFETY: read the current character's live heading on the gameplay thread.
            let yaw = cvr_xr::tracking::cvr_xr_hmd_yaw_rel_to_body() - unsafe { body_heading::cvr_body_heading_offset() };
            let target = origin(&player, input.kind).and_then(|(from, f)| {
                let delta = input.kind.delta(stick, f, yaw)?;
                let fallback = [from[0] + delta[0], from[1] + delta[1], from[2]];
                let hit = probe(&player, from, delta, input.kind);
                Some((
                    Preview {
                        start: from,
                        dest: hit.unwrap_or(fallback),
                        delta,
                        kind: input.kind,
                    },
                    hit.is_some(),
                ))
            });
            set_teleport_marker(target.map(|(p, valid)| {
                let [x, y] = stick;
                let cue = match p.kind {
                    Kind::Swim { vertical_only, .. } => {
                        let [x, y] = if vertical_only { [0., 0.] } else { [x, y] };
                        [x, y, (p.dest[2] - p.start[2]) / 1.5]
                    }
                    _ => [x, y, 0.],
                };
                (p.dest, valid, cue)
            }));
            state.preview = target.and_then(|(p, valid)| valid.then_some(p));
        }
        Action::Keep => {}
        Action::CloseEyes => {
            set_teleport_marker(None);
            if state.preview.is_some() {
                blink().close(now);
            } else {
                state.gesture = Gesture::default();
            }
        }
        Action::Commit => {
            if let Some(p) = state.preview.take().filter(|p| commit(&player, *p, input.epoch).is_some()) {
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
