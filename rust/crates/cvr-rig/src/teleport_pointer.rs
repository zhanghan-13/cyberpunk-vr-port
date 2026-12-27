//! Publish controller pointing rays independently of the weapon and arm solvers.
use crate::math::{quat_mul, quat_norm, quat_rotate_vec as qrot, Q, V3};

// One copy per fresh solve. Readers never touch the pose lock or the live skeleton.
#[derive(Clone, Copy)]
struct PointerFrame {
    sequence: u32,
    at_ms: u64,
    hands: [Option<(V3, V3)>; 2],
}
static POINTERS: std::sync::Mutex<Option<PointerFrame>> = std::sync::Mutex::new(None);

impl PointerFrame {
    fn get(self, side: usize, now: u64) -> Option<(V3, V3)> {
        if now.wrapping_sub(self.at_ms) >= 150 {
            return None;
        }
        *self.hands.get(side)?
    }
}

pub(crate) fn publish_pointers(sequence: u32, hands: [Option<(V3, V3)>; 2]) {
    let now = cvr_body::teleport::now_ms();
    let mut slot = POINTERS.lock().unwrap_or_else(|p| p.into_inner());
    // A new animation batch can reuse an old tracking sample. Never renew its lifetime.
    let at_ms = slot.as_ref().filter(|f| f.sequence == sequence).map_or(now, |f| f.at_ms);
    *slot = Some(PointerFrame { sequence, at_ms, hands });
}

/// Calibrated controller origin and unit direction in world space. Physical left = 0, right = 1.
pub fn current(side: usize) -> Option<([f32; 3], [f32; 3])> {
    let frame = *POINTERS.lock().unwrap_or_else(|p| p.into_inner());
    frame?.get(side, cvr_body::teleport::now_ms())
}

// Same hand axes as vr_menu::aim_world. Anchor at the calibrated controller before weapon
// offsets, support grips and recoil. Both view positions and the rotation belong to this solve.
pub(crate) fn pointer_ray(axis: f32, world: V3, model: V3, mut m2w: Q, target: V3, grip: Q, wrist: Q, tracked: Q) -> Option<(V3, V3)> {
    // VRIK_BuildViewHandTarget can normalise a bad input to identity. Check the source too.
    for q in [tracked, m2w, grip, wrist] {
        if !(0.5..=1.5).contains(&q.iter().map(|v| v * v).sum::<f32>()) {
            return None;
        }
    }
    quat_norm(&mut m2w);
    let offset = qrot(&m2w, &core::array::from_fn(|i| target[i] - model[i]));
    let origin: V3 = core::array::from_fn(|i| world[i] + offset[i]);
    let mut calibrated = quat_mul(&grip, &wrist);
    quat_norm(&mut calibrated);
    let mut direction = qrot(&m2w, &qrot(&calibrated, &[axis, 0.0, 0.0]));
    let length = crate::math::norm3(&mut direction);
    (origin.iter().all(|v| v.is_finite()) && (0.99..=1.01).contains(&length)).then_some((origin, direction))
}

#[cfg(test)]
mod pointer_tests {
    use super::{current, pointer_ray, publish_pointers, PointerFrame, POINTERS};
    use crate::math::{dist3, IDENTITY};

    #[test]
    fn stale_controller_sequence_cannot_renew_a_pointer() {
        let mut guard = POINTERS.lock().unwrap();
        *guard = Some(PointerFrame {
            sequence: 8,
            at_ms: cvr_body::teleport::now_ms().wrapping_sub(500),
            hands: [None; 2],
        });
        drop(guard);
        let ray = Some(([1.; 3], [0., 1., 0.]));
        publish_pointers(8, [ray, None]);
        assert!(current(0).is_none());
        publish_pointers(9, [ray, None]);
        assert_eq!(current(0), ray);
        publish_pointers(9, [None; 2]);
        assert!(current(0).is_none());
    }

    #[test]
    fn calibrated_ray_uses_the_same_view_origin_and_rotation() {
        let h = core::f32::consts::FRAC_1_SQRT_2;
        let turn = [0.0, 0.0, h, h];
        let ray = |axis, raw| pointer_ray(axis, [10., 20., 3.], [0., 0., 1.5], turn, [-0.5, 0.25, 1.], IDENTITY, turn, raw);
        let (o, d) = ray(1., IDENTITY).unwrap();
        assert!(dist3(&o, &[9.75, 19.5, 2.5]) < 1e-5);
        assert!(dist3(&d, &[-1., 0., 0.]) < 1e-5);
        assert!(dist3(&ray(-1., IDENTITY).unwrap().1, &[1., 0., 0.]) < 1e-5);
        assert!(ray(1., [0.; 4]).is_none());
        let frame = PointerFrame {
            sequence: 1,
            at_ms: 100,
            hands: [Some((o, d)), None],
        };
        assert_eq!(frame.get(0, 249), Some((o, d)));
        assert!(frame.get(0, 250).is_none());
        assert!(frame.get(1, 100).is_none());
        assert!(frame.get(2, 100).is_none());
    }
}
