//! THE COLLISION VIEW in the overlay (main's src/Overlay/OverlayDebugDraw.cpp, `DrawDebugView`): the view's lines
//! (cvr-rig's debug_view, read through cvr_debug_view_copy), each projected from each eye's own position, the way the
//! barrel dot is, so that it stands in the world in both eyes; cut at a near plane 5 cm ahead, drawn 1.2 px on the
//! background list in the view's palette.
use crate::eye_windows as ew;
use crate::imgui::{self, background_draw_list_handle, Io};
use crate::overlay_exports::CyberpunkVR_BarrelDotEyeSign;
use crate::teleport_marker;
use cvr_camera::barrel_dot::{camera_right, half_ipd, head_center, main_sign};
use cvr_camera::overlay_projection::{project_head, rotate};
use cvr_camera::projection::{map_ndc_x, map_ndc_y, EyeWindow};

/// cvr-rig's debug_view::view::Segment.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Segment {
    a: [f32; 3],
    b: [f32; 3],
    color: u32,
}
const MAX_SEGMENTS: usize = 12000;
/// camera::BarrelFrame.
#[repr(C)]
#[derive(Default)]
struct BarrelFrame {
    cam_quat: [f32; 4],
    muzzle_fwd: [f32; 3],
}
#[allow(non_upper_case_globals)]
extern "C" {
    fn cvr_debug_view_copy(out: *mut Segment, capacity: i32) -> i32;
    fn CyberpunkVRPort_HalfIpd() -> f32;
    fn cvr_camera_barrel_frame_read(out: *mut BarrelFrame) -> bool;
    static g_lastLocatePosFP: [i32; 3];
    static CyberpunkVR_MainIsRightEye: i32;
}
const HALF_IPD_SLOT: i32 = 95;
const fn col(r: u32, g: u32, b: u32, a: u32) -> u32 {
    (a << 24) | (b << 16) | (g << 8) | r
}
/// The view's colours by index: white, green, red, blue, yellow, cyan, magenta, orange, the world's statics, its
/// dynamics.
const PALETTE: [u32; 10] = [
    col(255, 255, 255, 255),
    col(60, 255, 90, 200),
    col(255, 60, 60, 230),
    col(90, 140, 255, 230),
    col(255, 230, 60, 230),
    col(60, 240, 240, 200),
    col(255, 70, 230, 220),
    col(255, 150, 40, 255),
    col(170, 175, 195, 110),
    col(255, 215, 70, 220),
];
const NEAR_PLANE: f32 = 0.05;
const ACCEPT: u32 = col(70, 255, 150, 255);
const REJECT: u32 = col(255, 83, 72, 255);
const DIRECTION: u32 = col(96, 235, 255, 255);
static SEGMENTS: std::sync::Mutex<Vec<Segment>> = std::sync::Mutex::new(Vec::new());

/// The camera's frame is X right, Y forward, Z up. Preserve line order when
/// clipping either end, including arcs which start just behind the headset.
fn clip_near(a: [f32; 3], b: [f32; 3]) -> Option<([f32; 3], [f32; 3])> {
    let cut = |p: [f32; 3], q: [f32; 3]| {
        let t = (NEAR_PLANE - p[1]) / (q[1] - p[1]);
        [p[0] + (q[0] - p[0]) * t, NEAR_PLANE, p[2] + (q[2] - p[2]) * t]
    };
    match (a[1] >= NEAR_PLANE, b[1] >= NEAR_PLANE) {
        (false, false) => None,
        (false, true) => Some((cut(a, b), b)),
        (true, false) => Some((a, cut(b, a))),
        (true, true) => Some((a, b)),
    }
}

fn debug_camera() -> Option<([f32; 3], [f32; 4])> {
    let mut bf = BarrelFrame::default();
    // SAFETY: a plain read into a local.
    if !unsafe { cvr_camera_barrel_frame_read(&mut bf) } {
        return None;
    }
    // SAFETY: the camera hook's published head (a C++ global, volatile).
    let fixed = unsafe {
        let head = core::ptr::addr_of!(g_lastLocatePosFP).cast::<i32>();
        [core::ptr::read_volatile(head), core::ptr::read_volatile(head.add(1)), core::ptr::read_volatile(head.add(2))]
    };
    let (hc, real) = head_center(fixed);
    real.then_some((hc, bf.cam_quat))
}

/// DrawDebugView. The teleport preview shares the per-eye projection, independent of debug switches.
#[no_mangle]
pub extern "C" fn cvr_overlay_debug_view() {
    let mut segments = SEGMENTS.lock().unwrap_or_else(|e| e.into_inner());
    if segments.is_empty() {
        segments.resize(MAX_SEGMENTS + teleport_marker::MAX_LINES, Segment::default());
    }
    // SAFETY: the first MAX_SEGMENTS entries are reserved for the collision view.
    let count = unsafe { cvr_debug_view_copy(segments.as_mut_ptr(), MAX_SEGMENTS as i32) }.clamp(0, MAX_SEGMENTS as i32) as usize;
    let mut end = count;
    let preview = teleport_marker::current();
    let color = if preview.is_some_and(|m| m.valid) { ACCEPT } else { REJECT };
    let camera = if let Some(marker) = &preview {
        let mut stroke = |a, b| {
            segments[end] = Segment { a, b, color };
            end += 1;
        };
        marker.arc(&mut stroke);
        marker.lines(stroke);
        let camera = crate::world_markers::located_camera();
        if let Some((head, q)) = camera {
            let world = |p| {
                let v = rotate(p, q);
                [head[0] + v[0], head[1] + v[1], head[2] + v[2]]
            };
            marker.cue(|a, b| {
                segments[end] = Segment { a: world(a), b: world(b), color: if marker.valid { DIRECTION } else { REJECT } };
                end += 1;
            });
        }
        camera
    } else if count > 0 {
        debug_camera()
    } else {
        return;
    };
    let Some((hc, q)) = camera else { return };
    let engine_stereo = ew::engine_stereo();
    if engine_stereo && ew::one_picture() {
        return;
    }
    let back = Io::get().display_size();
    let display = [if engine_stereo { back[0] * 0.5 } else { back[0] }, back[1]];
    if display[0] <= 1.0 || display[1] <= 1.0 {
        return;
    }
    let Some(dl) = background_draw_list_handle() else { return };
    let Some(window) = ew::overlay_window(display[0], display[1]) else { return };
    // Legacy second-eye replay omits the background list. In engine stereo
    // both projections go directly into the side-by-side back buffer.
    let guide = if !engine_stereo && preview.is_some() { imgui::foreground_draw_list() } else { dl };
    let thickness = (display[1] * 0.0022).clamp(3.0, 7.0);
    let label = preview.as_ref().and_then(|m| m.distance().map(|text| (m.label_point(), text))).map(|(at, text)| {
        let font = imgui::font();
        let size = (display[1] * 0.025).clamp(22.0, 64.0);
        let extent = font.calc_text_size_a(size, f32::MAX, 0.0, text);
        (at, text, font, size, extent)
    });
    let rgt = camera_right(q);
    // SAFETY: a plain call.
    let half = half_ipd(unsafe { CyberpunkVRPort_HalfIpd() }, ew::shared_slot(HALF_IPD_SLOT));
    // SAFETY: C++ globals (dllexport live controls).
    let (main_is_right, eye_sign) = unsafe {
        (core::ptr::read_volatile(core::ptr::addr_of!(CyberpunkVR_MainIsRightEye)) != 0, core::ptr::read_volatile(core::ptr::addr_of!(CyberpunkVR_BarrelDotEyeSign)))
    };
    let main_eye = usize::from(main_is_right);
    let s_main = main_sign(engine_stereo, main_is_right, eye_sign);
    let mut windows = [EyeWindow::default(); 2];
    let mapped = engine_stereo && ew::asym_windows(&mut windows);
    let inverse = [-q[0], -q[1], -q[2], q[3]];
    let eyes = if engine_stereo { 0..2 } else { main_eye..main_eye + 1 };
    for eye in eyes {
        let sign = if eye == main_eye { s_main } else { -s_main };
        let e = [hc[0] + rgt[0] * half * sign, hc[1] + rgt[1] * half * sign, hc[2] + rgt[2] * half * sign];
        let left = if engine_stereo { eye as f32 * display[0] } else { 0.0 };
        dl.push_clip_rect([left, 0.0], [left + display[0], display[1]], true);
        let to_screen = |l: [f32; 3]| -> Option<[f32; 2]> {
            let mut sc = project_head([l[0], l[2], -l[1]], display[0], display[1], &window)?;
            if mapped && eye != main_eye {
                let mut nx = (sc[0] / display[0]) * 2.0 - 1.0;
                let mut ny = 1.0 - (sc[1] / display[1]) * 2.0;
                nx = map_ndc_x(nx, &windows[main_eye], &windows[1 - main_eye]);
                ny = map_ndc_y(ny, &windows[main_eye], &windows[1 - main_eye]);
                sc = [(nx * 0.5 + 0.5) * display[0], (0.5 - ny * 0.5) * display[1]];
            }
            (sc[0].is_finite() && sc[1].is_finite()).then_some([left + sc[0], sc[1]])
        };
        // Batch connected strokes so the dark outline never cuts through
        // the bright arc at each join. No allocations or extra projections.
        let draw = |points: &[[f32; 2]], tint| {
            if points.len() >= 2 {
                guide.polyline(points, col(0, 0, 0, 216), 0, thickness * 1.75);
                guide.polyline(points, tint, 0, thickness);
            }
        };
        let mut points = [[0.0; 2]; teleport_marker::MAX_LINES + 1];
        let mut n = 0;
        let mut tint = color;
        for (i, s) in segments[..end].iter().enumerate() {
            let a = rotate([s.a[0] - e[0], s.a[1] - e[1], s.a[2] - e[2]], inverse);
            let b = rotate([s.b[0] - e[0], s.b[1] - e[1], s.b[2] - e[2]], inverse);
            let Some((a, b)) = clip_near(a, b) else { continue };
            let (Some(pa), Some(pb)) = (to_screen(a), to_screen(b)) else { continue };
            if i < count {
                let color = PALETTE.get(s.color as usize).copied().unwrap_or(PALETTE[0]);
                dl.line(pa, pb, color, 1.2);
                continue;
            }
            if n > 0 && (points[n - 1] != pa || tint != s.color) {
                draw(&points[..n], tint);
                n = 0;
            }
            if n == 0 {
                points[0] = pa;
                tint = s.color;
                n = 1;
            }
            points[n] = pb;
            n += 1;
        }
        draw(&points[..n], tint);
        // Project the readout at the final validated landing in each eye.
        // Never leave a wall distance floating in the middle of the HUD.
        if let Some((at, text, font, size, [w, h])) = label {
            let p = rotate([at[0] - e[0], at[1] - e[1], at[2] - e[2]], inverse);
            if let Some([x, y]) = to_screen(p).filter(|_| p[1] > 0.22) {
                let pos = [x - w * 0.5, y - h * 0.5];
                let (px, py) = (size * 0.34, size * 0.15);
                guide.rect_filled_rounded(
                    [pos[0] - px, pos[1] - py],
                    [pos[0] + w + px, pos[1] + h + py],
                    col(5, 10, 14, 225), size * 0.2, 0,
                );
                guide.text(font, size, pos, color, text.as_ptr(), core::ptr::null(), 0.0);
            }
        }
        dl.pop_clip_rect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_crossing_arc_in_both_directions_without_mirroring_behind_the_eye() {
        let rear = [-1.0, NEAR_PLANE - 0.25, 1.0];
        let front = [1.0, NEAR_PLANE + 0.25, 2.0];
        let cut = [0.0, NEAR_PLANE, 1.5];
        assert_eq!(clip_near(rear, front), Some((cut, front)));
        assert_eq!(clip_near(front, rear), Some((front, cut)));
        assert_eq!(clip_near(cut, front), Some((cut, front)));
        assert_eq!(clip_near(rear, [0.0; 3]), None);
    }
}
