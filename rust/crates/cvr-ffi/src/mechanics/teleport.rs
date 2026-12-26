//! Single-player, on-foot only. Sample the world on the game thread, never
//! inside XInput or on the compositor thread. A preview is not a permission
//! to move: check the same destination again under the submitted blackout.
use super::{belt, boards, game_system, view};
use crate::script_call::Value;
use cvr_body::teleport::{self, blink, Action, Gesture, Stick};
use cvr_body::teleport_ground::landing;
use cvr_render::teleport_marker::set_teleport_marker;
use cvr_rig::vrik::{body_heading, climb_traversal, nightcoop, physhands, swimming_input};
use red4ext_abi::handle::Handle;
use std::sync::{LazyLock, Mutex};

type Point = [f32; 3];
#[derive(Default)]
struct State {
    gesture: Gesture,
    player: usize,
    preview: Option<(Point, Point)>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);

pub(super) fn reset() {
    teleport::publish(None);
    *STATE.lock().unwrap_or_else(|p| p.into_inner()) = State::default();
    set_teleport_marker(None);
    blink().cancel();
}

fn origin(player: &Handle) -> Option<(Point, Stick)> {
    if player.is_null() || super::game_paused().ok()? || nightcoop::loaded()
        || physhands::in_moving_elevator() || climb_traversal::is_cct_owned()
        || swimming_input::cvr_swimming_active() || super::vrik::body_carrying_state() != 0
        || !belt::m::<bool>(player, "IsAttached", &[]).ok()?
        || belt::m::<bool>(player, "IsDead", &[]).ok()? {
        return None;
    }
    let bb = boards::psm_board(player).ok()?;
    if bb.is_null() { return None; }
    let field = |name| boards::cached_field("PlayerStateMachine", name).ok();
    let int = |name| boards::get::<i32>(&bb, "GetInt", field(name)?).ok();
    if !boards::get::<bool>(&bb, "GetBool", field("IsOnGround")?).ok()?
        || int("Locomotion")? != 0 || int("Vehicle")? != 0 || int("SceneTier")? >= 3
        || int("Takedown")? != 0 || int("Swimming")? != 0 || int("HighLevel")? == 6
        || boards::in_menu_cached(player).ok()? != Some(false) {
        return None;
    }
    let p = belt::m::<[f32; 4]>(player, "GetWorldPosition", &[]).ok()?;
    let f = belt::m::<[f32; 4]>(player, "GetWorldForward", &[]).ok()?;
    if !(0.5..=1.5).contains(&f[0].hypot(f[1])) { return None; }
    Some(([p[0], p[1], p[2]], [f[0], f[1]]))
}

fn probe(from: Point, delta: Stick) -> Option<Point> {
    let sq = game_system("GetSpatialQueriesSystem");
    if sq.is_null() { return None; }
    landing(from, delta, |a, b, floor| {
        let ray = |method, group, flag| {
            view::raycast(sq.instance, method, a.map(f64::from), b.map(f64::from), group,
                &[Value::Bool(flag), Value::Bool(false)])
                .map(|hit| hit.map(|p| p.map(|x| x as f32))).map_err(|_| ())
        };
        if floor {
            return ray("SyncRaycastByCollisionGroup", "Static", false);
        }
        if let Some(hit) = ray("SyncRaycastByQueryPreset", "PlayerBlocker", true)? {
            return Ok(Some(hit));
        }
        ray("SyncRaycastByCollisionGroup", "Static", false)
    })
}

fn commit(player: &Handle, preview: (Point, Point), epoch: u64) -> Option<()> {
    let (start, dest) = preview;
    let (from, [fx, fy]) = origin(player)?;
    let at = probe(from, [dest[0] - from[0], dest[1] - from[1]])?;
    if !teleport::same_landing(start, from, dest, at) { return None; }
    let facility = game_system("GetTeleportationFacility");
    let latest = teleport::read_input();
    let [x, y] = latest.stick?;
    if latest.epoch != epoch || x.hypot(y) >= 0.15 || !tracking_live() || !blink().covered(teleport::now_ms()) {
        return None;
    }
    let pos = [at[0], at[1], at[2], 1.0];
    let rot = [0.0f32, 0.0, (-fx).atan2(fy).to_degrees()];
    belt::m::<()>(&facility, "Teleport", &[
        Value::Handle(player), Value::Ptr(pos.as_ptr().cast()), Value::Ptr(rot.as_ptr().cast())
    ]).ok()?;
    physhands::note_teleport();
    blink().moved(teleport::now_ms());
    cvr_host::vlog!("[comfort] requested one grounded teleport\n");
    Some(())
}

fn tracking_live() -> bool {
    let sample = cvr_xr::tracking::roomscale_sample();
    sample.valid && cvr_xr::tracking::now_us().saturating_sub(sample.stamp_us) < 150_000
        && !cvr_xr::tracking::recenter_pending() && cvr_xr::input::teleport_input_live()
}

pub(super) fn tick() {
    let enabled = cvr_settings::lc!(xrMovementSpeedMode) == teleport::MODE;
    let mut slot = STATE.lock().unwrap_or_else(|p| p.into_inner());
    if !enabled && slot.player == 0 { return; }
    let mut state = std::mem::take(&mut *slot);
    drop(slot);
    let input = teleport::read_input();
    if !enabled || input.stick.is_none() || !tracking_live() {
        if state.player != 0 {
            set_teleport_marker(None);
            blink().cancel();
        }
        return;
    }
    let player = belt::player();
    let id = player.instance as usize;
    if id != state.player {
        state = State { player: id, ..State::default() };
        set_teleport_marker(None);
        blink().cancel();
    }
    let now = teleport::now_ms();
    let covered = blink().covered(now);
    match state.gesture.advance(now, input, covered) {
        Action::Hide => {
            if state.preview.is_some() { blink().cancel(); }
            state.preview = None;
            set_teleport_marker(None);
        }
        Action::Preview(stick) => {
            // Same tracking-relative yaw as the native on-foot input path.
            // SAFETY: read the current character's live heading on the gameplay thread.
            let yaw = cvr_xr::tracking::cvr_xr_hmd_yaw_rel_to_body()
                - unsafe { body_heading::cvr_body_heading_offset() };
            let target = origin(&player).and_then(|(from, f)| {
                let delta = teleport::offset(stick, f, yaw)?;
                let fallback = [from[0] + delta[0], from[1] + delta[1], from[2]];
                let hit = probe(from, delta);
                Some((from, hit.unwrap_or(fallback), hit.is_some()))
            });
            set_teleport_marker(target.map(|(_, p, valid)| (p, valid)));
            state.preview = target.and_then(|(from, p, valid)| valid.then_some((from, p)));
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
            if state.preview.take().and_then(|p| commit(&player, p, input.epoch)).is_none() {
                blink().cancel();
            }
        }
    }
    *STATE.lock().unwrap_or_else(|p| p.into_inner()) = state;
}
