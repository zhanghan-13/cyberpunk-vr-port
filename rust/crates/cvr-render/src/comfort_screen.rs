//! One gameplay picture fixed in LOCAL space. The XR submitter owns the anchor
//! so moving in the room never drags the screen around with the headset.
use openxr_sys::{self as xr, Handle as _};

/// A mono source intentionally feeds both eyes. In stereo a missing or
/// recycled second eye cannot count as a complete pair or confirm a blink.
pub(crate) fn complete_source(stereo: bool, second: bool, reused: bool) -> bool {
    !stereo || (second && !reused)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Anchor {
    pub position: [f32; 3],
    pub orientation: [f32; 4],
}

impl Anchor {
    fn ahead([x, y, z]: [f32; 3], [i, j, k, w]: [f32; 4]) -> Option<Self> {
        // Project the OpenXR forward axis (-Z) onto the floor. Keep the screen
        // upright even when the player looks down or banks into a turn.
        let fx = -2.0 * (i * k + j * w);
        let fz = 2.0 * (i * i + j * j) - 1.0;
        let len = fx.hypot(fz);
        let norm = i * i + j * j + k * k + w * w;
        if ![x, y, z, len].iter().all(|v| v.is_finite()) || len < 0.01 || !(0.98..=1.02).contains(&norm) {
            return None;
        }
        let (s, c) = (0.5 * (-fx).atan2(-fz)).sin_cos();
        Some(Self {
            position: [x + 2.0 * fx / len, y, z + 2.0 * fz / len],
            orientation: [0.0, s, 0.0, c],
        })
    }

    /// Keep the whole HUD. The capture has already split the side-by-side
    /// backbuffer, so use the aspect of the selected eye, never the pair.
    pub fn size(width: f32, w: i32, h: i32) -> [f32; 2] {
        let width = if width.is_finite() { width.clamp(1.4, 3.2) } else { 2.2 };
        [width, width * h.max(1) as f32 / w.max(1) as f32]
    }

    pub fn quad(self, local: u64, sub_image: xr::SwapchainSubImage, width: f32) -> xr::CompositionLayerQuad {
        let [x, y, z] = self.position;
        let position = xr::Vector3f { x, y, z };
        let [x, y, z, w] = self.orientation;
        let orientation = xr::Quaternionf { x, y, z, w };
        let pixels = sub_image.image_rect.extent;
        let [width, height] = Self::size(width, pixels.width, pixels.height);
        xr::CompositionLayerQuad {
            ty: xr::StructureType::COMPOSITION_LAYER_QUAD,
            next: core::ptr::null(),
            layer_flags: xr::CompositionLayerFlags::EMPTY,
            space: xr::Space::from_raw(local),
            eye_visibility: xr::EyeVisibility::BOTH,
            sub_image,
            pose: xr::Posef { position, orientation },
            size: xr::Extent2Df { width, height },
        }
    }
}

#[derive(Default)]
struct Drain {
    last: u64,
    complete: u8,
    main: u8,
}

#[derive(Default)]
pub(crate) struct Screen {
    // mode generation, tracking origin, LOCAL handle
    key: Option<[u64; 3]>,
    anchor: Option<Anchor>,
    visible: bool,
    draining: Option<Drain>,
}

impl Screen {
    /// The second return value invalidates the previous held submission on
    /// transitions. A missed first frame must never show a moving 3D world.
    pub fn begin(
        &mut self,
        requested: bool,
        key: [u64; 3],
        menu: bool,
        head: Option<([f32; 3], [f32; 4])>,
        present_count: u64,
    ) -> (Option<Anchor>, bool) {
        let leaving = self.key.is_some() && !requested;
        let start = Drain { last: present_count, ..Drain::default() };
        if requested {
            self.draining = None;
        } else if leaving && menu {
            // A UI frame in the capture ring cannot count towards recovery.
            self.draining = Some(start);
        } else if leaving {
            self.draining.get_or_insert(start);
        }
        // Normally wait for three complete frames. If the second eye stays
        // unavailable, eight fresh MAIN frames outlast the five capture slots
        // and three-frame eye reuse window. A frozen game never times out.
        let active = requested || (leaving && self.draining.as_ref().is_some_and(|d| d.complete < 3 && d.main < 8));
        let visible = active && !menu;
        // The final frames stay at the old anchor even if the viewer turned
        // away just before getting out. A runtime space reset still relatches.
        let key = match self.key {
            Some(old) if leaving => [old[0], key[1], key[2]],
            _ => key,
        };
        let relatch = active && self.key != Some(key);
        let invalidate = self.visible != visible || relatch;
        if !active || relatch {
            self.anchor = None;
        }
        self.key = active.then_some(key);
        self.visible = visible;
        if !visible {
            return (None, invalidate);
        }
        if self.anchor.is_none() {
            self.anchor = head.and_then(|(p, q)| Anchor::ahead(p, q));
        }
        // Before the very first good pose use a stationary placeholder.
        // A tracking dropout after that keeps the existing anchor.
        let fallback = Anchor {
            position: [0.0, 0.0, -2.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        };
        (Some(self.anchor.unwrap_or(fallback)), invalidate)
    }

    /// Keep old driving frames inside the screen until fresh stereo pictures
    /// have flushed the capture ring. Compare the Present serial from
    /// cvr-xr/present.rs, independent of timestamps, clock resets and framegen.
    pub fn submitted(&mut self, serial: u64, skip: bool) {
        if !skip {
            self.record_real(serial, true);
        }
    }

    /// For a fresh game frame shown on the quad. Only affects screen exit,
    /// independent of the two-eye checks that authorize a teleport.
    pub fn record_real(&mut self, serial: u64, complete: bool) {
        if let Some(d) = &mut self.draining {
            if self.visible && serial > d.last {
                d.last = serial;
                d.main += 1;
                d.complete += u8::from(complete);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEAD: ([f32; 3], [f32; 4]) = ([0.0, 1.6, 0.0], [0.0, 0.0, 0.0, 1.0]);

    #[test]
    fn intentional_mono_uses_normal_three_frame_exit() {
        let mut s = Screen::default();
        let begin = |s: &mut Screen, on| s.begin(on, [1; 3], false, Some(HEAD), 10);
        begin(&mut s, true);
        begin(&mut s, false);
        assert!(!complete_source(true, false, false));
        assert!(!complete_source(true, true, true));
        assert!(complete_source(true, true, false));
        for serial in 20..23 {
            s.submitted(serial, !complete_source(false, false, false));
        }
        assert_eq!(begin(&mut s, false), (None, true));
    }

    #[test]
    fn missing_or_recycled_eye_can_exit_only_with_distinct_new_main_frames() {
        let mut s = Screen::default();
        s.begin(true, [1; 3], false, Some(HEAD), 8);
        s.begin(false, [1; 3], false, Some(HEAD), 10);
        for serial in 11..18 {
            let has_eye = serial % 2 == 0;
            let complete = complete_source(true, has_eye, has_eye);
            s.record_real(serial, complete);
            assert!(s.begin(false, [1; 3], false, Some(HEAD), serial).0.is_some());
        }
        // Neither elapsed time, old MAIN frames nor generated frames qualify.
        for _ in 0..100 {
            s.record_real(10, false);
            s.record_real(17, false);
            s.submitted(18, true);
            assert!(s.begin(false, [1; 3], false, Some(HEAD), 18).0.is_some());
        }
        s.record_real(18, false);
        assert_eq!(s.begin(false, [1; 3], false, Some(HEAD), 18), (None, true));
    }

    #[test]
    fn opening_a_menu_discards_partial_main_only_recovery() {
        let mut s = Screen::default();
        s.begin(true, [1; 3], false, Some(HEAD), 8);
        s.begin(false, [1; 3], false, Some(HEAD), 10);
        for serial in 11..18 {
            s.record_real(serial, false);
        }
        s.begin(false, [1; 3], true, Some(HEAD), 18);
        s.begin(false, [1; 3], false, Some(HEAD), 19);
        for serial in 19..26 {
            s.record_real(serial, false);
            assert!(s.begin(false, [1; 3], false, Some(HEAD), serial).0.is_some());
        }
        s.record_real(26, false);
        assert_eq!(s.begin(false, [1; 3], false, Some(HEAD), 26), (None, true));
    }

    #[test]
    fn openxr_quad_shares_one_whole_eye_without_depth_or_blending() {
        let pose = Anchor::ahead(HEAD.0, HEAD.1).unwrap();
        let image = xr::SwapchainSubImage {
            swapchain: xr::Swapchain::from_raw(12),
            image_rect: xr::Rect2Di {
                offset: xr::Offset2Di { x: 0, y: 0 },
                extent: xr::Extent2Di { width: 2000, height: 1800 },
            },
            image_array_index: 0,
        };
        let q = pose.quad(7, image, 2.2);
        assert_eq!(q.ty, xr::StructureType::COMPOSITION_LAYER_QUAD);
        assert_eq!(q.space, xr::Space::from_raw(7));
        assert!(q.next.is_null());
        assert_eq!(q.layer_flags, xr::CompositionLayerFlags::EMPTY);
        assert_eq!(q.eye_visibility, xr::EyeVisibility::BOTH);
        assert_eq!(q.sub_image.swapchain, image.swapchain);
        assert_eq!(q.sub_image.image_rect.extent.width, 2000);
        assert_eq!(q.pose.position.z, -2.0);
        assert!((q.size.height - 1.98).abs() < 1e-5);
    }

    #[test]
    fn stays_in_local_space_until_recenter_even_across_menus_and_pose_loss() {
        let mut s = Screen::default();
        let (a, changed) = s.begin(true, [1, 2, 3], false, Some(HEAD), 0);
        assert!(changed);
        assert_eq!(a.unwrap().position, [0., 1.6, -2.]);
        let side = ([0.2, 1.5, 0.3], [0.0, 0.70710677, 0.0, 0.70710677]);
        assert_eq!(s.begin(true, [1, 2, 3], false, Some(side), 10), (a, false));
        assert_eq!(s.begin(true, [1, 2, 3], true, Some(side), 20), (None, true));
        assert_eq!(s.begin(true, [1, 2, 3], false, None, 30), (a, true));
        let (b, changed) = s.begin(true, [1, 3, 3], false, Some(side), 40);
        assert!(changed);
        let [x, y, z] = b.unwrap().position;
        assert!((x + 1.8).abs() < 1e-5 && (z - 0.3).abs() < 1e-5 && y == 1.5);
        assert_eq!(s.begin(true, [2, 3, 3], false, Some(HEAD), 50), (a, true));
    }

    #[test]
    fn no_projection_until_real_gameplay_frames_replace_the_last_ride() {
        let mut s = Screen::default();
        let begin = |s: &mut Screen, on| s.begin(on, [1, 1, 1], false, Some(HEAD), 20);
        assert_eq!(begin(&mut s, false), (None, false));
        assert!(begin(&mut s, true).0.is_some());
        assert!(begin(&mut s, false).0.is_some());
        for (serial, fake) in [(19, false), (20, false), (21, true), (21, false), (21, false), (27, false)] {
            s.submitted(serial, fake);
            assert!(begin(&mut s, false).0.is_some());
        }
        s.submitted(29, false);
        assert_eq!(begin(&mut s, false), (None, true));
        assert_eq!(begin(&mut s, false), (None, false));
    }

    #[test]
    fn invalid_tracking_and_panel_width_are_bounded() {
        let mut s = Screen::default();
        let bad = ([f32::NAN; 3], HEAD.1);
        let p = s.begin(true, [0; 3], false, Some(bad), 0).0.unwrap();
        assert_eq!(p.position, [0., 0., -2.]);
        assert_eq!(s.begin(true, [0; 3], false, Some(HEAD), 1).0.unwrap().position[1], 1.6);
        assert_eq!(Anchor::size(f32::NAN, 2000, 2000), [2.2, 2.2]);
        assert_eq!(Anchor::size(9., 1920, 1080), [3.2, 1.8]);
        assert_eq!(Anchor::size(0., 1000, 1000), [1.4, 1.4]);
    }

    #[test]
    fn dismount_does_not_reanchor_and_an_interrupted_exit_resets_the_drain() {
        let mut s = Screen::default();
        let (anchor, _) = s.begin(true, [1, 1, 1], false, Some(HEAD), 10);
        let moved = Some(([0.7, 1.7, 0.0], HEAD.1));
        assert_eq!(s.begin(false, [2, 1, 1], false, moved, 20), (anchor, false));
        s.submitted(21, false);
        s.submitted(22, false);
        let (new_anchor, changed) = s.begin(true, [3, 1, 1], false, moved, 30);
        assert!(changed && new_anchor != anchor);
        s.begin(false, [4, 1, 1], false, moved, 40);
        s.submitted(41, false);
        assert_eq!(s.begin(false, [4, 1, 1], false, moved, 42), (new_anchor, false));
    }

    #[test]
    fn stall_and_menu_frames_do_not_complete_recovery() {
        let mut s = Screen::default();
        let (anchor, _) = s.begin(true, [1; 3], false, Some(HEAD), 8);
        s.begin(false, [1; 3], false, None, 10);
        for _ in 0..500 {
            s.submitted(10, false);
            assert_eq!(s.begin(false, [1; 3], false, None, 10), (anchor, false));
        }
        for i in 11..15 {
            assert_eq!(s.begin(false, [1; 3], true, Some(HEAD), i), (None, true));
            s.submitted(i, false);
            assert_eq!(s.begin(false, [1; 3], false, Some(HEAD), i), (anchor, true));
        }
        for i in 15..18 {
            s.submitted(i, false);
        }
        assert_eq!(s.begin(false, [1; 3], false, Some(HEAD), 18), (None, true));
    }
}
