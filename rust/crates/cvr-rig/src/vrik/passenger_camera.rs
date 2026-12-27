//! A passenger's translation is shared by both eyes and by native camera
//! transitions. This never recentres OpenXR or changes the user's heading.
use super::camera_link::{HeadPose, Vec2};
use cvr_camera::passenger::{Passenger, Seat, View};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};

extern "C" {
    fn cvr_mounted_vehicle_identity() -> usize;
    fn cvr_cpp_pose_vehicle_state() -> i32;
    fn cvr_cpp_is_driving() -> bool;
    fn cvr_cpp_remote_cam_on() -> bool;
}

static LIVE: AtomicBool = AtomicBool::new(false);
static PASSENGER: LazyLock<Mutex<Passenger>> = LazyLock::new(Default::default);

fn now_ms() -> u64 {
    // SAFETY: the plugin test clock or GetTickCount64.
    unsafe { super::gestures::now_ms() }
}

pub fn publish(seat: Option<Seat>) {
    if seat.is_none() && !LIVE.load(Ordering::Acquire) {
        return;
    }
    PASSENGER.lock().unwrap_or_else(|p| p.into_inner()).publish(now_ms(), seat);
    LIVE.store(seat.is_some(), Ordering::Release);
}

pub(super) fn active() -> bool {
    LIVE.load(Ordering::Acquire)
}

pub(super) fn place(view: View, head: &HeadPose, consumed: Vec2) -> Option<[f32; 3]> {
    if !active() || !head.valid {
        return None;
    }
    // SAFETY: the player's current atomic state, refreshed by the camera hook.
    let (vehicle, state) = unsafe {
        if cvr_cpp_is_driving() || cvr_cpp_remote_cam_on() {
            return None;
        }
        (cvr_mounted_vehicle_identity(), cvr_cpp_pose_vehicle_state())
    };
    if !matches!(state, 3 | 7) || super::remote_camera::cvr_in_braindance() {
        return None;
    }
    let seat = (super::roomscale_move::cvr_roomscale_player_identity(), vehicle);
    let placement = PASSENGER.lock().unwrap_or_else(|p| p.into_inner()).place(
        now_ms(), seat, head.origin_serial, head.pos, [consumed.x, consumed.y], view,
    )?;
    if placement.first {
        super::env::log(&format!(
            "[ride-camera] {view:?} passenger state={state} horizontal m: residual=({:.3},{:.3}) placed=({:.3},{:.3})\n",
            head.pos[0] - consumed.x, -head.pos[2] - consumed.y, placement.head[0], -placement.head[2],
        ));
    }
    Some(placement.head)
}
