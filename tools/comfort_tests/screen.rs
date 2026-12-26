//! C ABI for the real screen state machine, without a game process or plugin.
#[path = "../../rust/crates/cvr-render/src/comfort_screen.rs"]
mod comfort_screen;

use comfort_screen::Screen;
use openxr_sys as xr;
use std::sync::{LazyLock, Mutex};

static SCREEN: LazyLock<Mutex<Screen>> = LazyLock::new(Mutex::default);

#[no_mangle]
pub extern "C" fn screen_begin(
    requested: bool,
    local: u64,
    head: &xr::Posef,
    serial: u64,
    image: &xr::SwapchainSubImage,
    out: &mut xr::CompositionLayerQuad,
) -> bool {
    let p = head.position;
    let q = head.orientation;
    let pose = ([p.x, p.y, p.z], [q.x, q.y, q.z, q.w]);
    let (anchor, _) = SCREEN.lock().unwrap().begin(requested, [1, 1, local], false, Some(pose), serial);
    let Some(anchor) = anchor else { return false };
    *out = anchor.quad(local, *image, 2.2);
    true
}

#[no_mangle]
pub extern "C" fn screen_submitted(serial: u64) {
    SCREEN.lock().unwrap().submitted(serial, false);
}
