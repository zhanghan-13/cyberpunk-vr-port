//! Pass only game-thread eligibility to the camera hook. Camera callbacks
//! never call game scripts or touch the player's transform.
use cvr_camera::workspot::{Mount, Tracking, WorkspotCamera};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

static CAMERA: LazyLock<Mutex<WorkspotCamera>> = LazyLock::new(Default::default);
static STORY_UNTIL: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    // SAFETY: the plugin's clock hook or GetTickCount64.
    unsafe { super::gestures::now_ms() }
}

/// The ordinary story gate and braindance playback share one engine flag.
/// Require a fresh, acknowledged non-braindance pose from the camera bridge.
pub fn publish_story_camera(confirmed: bool) {
    STORY_UNTIL.store(if confirmed { now_ms().saturating_add(200) } else { 0 }, Ordering::Release);
}

pub fn story_camera() -> bool {
    let until = STORY_UNTIL.load(Ordering::Acquire);
    until != 0 && now_ms() < until && !super::remote_camera::cvr_in_braindance()
}

/// Publish each gameplay tick. Some(false) is eligible outside a workspot.
/// None resets the observation and any active hold, including on menu entry.
pub fn publish(workspot: Option<bool>) {
    CAMERA.lock().unwrap_or_else(|e| e.into_inner()).publish(now_ms(), workspot);
}

/// Read the vehicle position only while getting in or out. No
/// script or RTTI calls are made while holding the render thread's lock.
pub fn boarding() -> bool {
    CAMERA.lock().unwrap_or_else(|e| e.into_inner()).boarding()
}

pub fn publish_mount(transition: bool, vehicle: Option<(usize, [f32; 3])>) {
    let mount = Mount { transition, vehicle };
    CAMERA.lock().unwrap_or_else(|e| e.into_inner()).publish_context(now_ms(), Some(false), Some(mount));
}

pub(super) fn heading(player: usize, origin: u64, current: [f32; 4]) -> [f32; 4] {
    CAMERA.lock().unwrap_or_else(|e| e.into_inner()).heading(now_ms(), (player, origin), current)
}

pub(super) fn sample(
    player: usize, origin: u64, pose: u64, tier_four: bool, main: Option<[i32; 3]>,
    tracking: Option<Tracking>, delta: [i32; 3],
) -> Option<([i32; 3], [i32; 3])> {
    let mut camera = CAMERA.lock().unwrap_or_else(|e| e.into_inner());
    let base = camera.sample(now_ms(), (player, origin), pose, tier_four, main);
    let offset = tracking.map_or(delta, |sample| camera.tracked_delta(sample));
    base.map(|base| (base, offset))
}

pub(super) fn story(
    player: usize,
    origin: u64,
    pose: u64,
    tier_four: bool,
    base: [i32; 3],
    head: [f32; 3],
    passenger: Option<[f32; 3]>,
    yaw: f32,
) -> Option<([i32; 3], [f32; 3])> {
    if !story_camera() {
        return None;
    }
    let mut camera = CAMERA.lock().unwrap_or_else(|e| e.into_inner());
    let placement = camera.story(now_ms(), (player, origin), pose, tier_four, base, head);
    // A scripted passenger uses a separate seat calibration. Retain its
    // actual translation when an exit switches back to the gameplay lens.
    if !camera.boarding() && placement.is_none() {
        if let Some([x, y, z]) = passenger {
            let lean = cvr_camera::anchor::rotate_anchor_yaw(cvr_camera::anchor::av(x, y, z), yaw);
            let delta = [lean.x, lean.y, lean.z].map(|m| (m * 131072.0) as i32);
            camera.tracked_delta(Tracking { room: head, yaw, delta });
        }
    }
    placement
}
