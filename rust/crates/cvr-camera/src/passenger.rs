//! A local translation reference for one confirmed car passenger. The game
//! supplies the moving seat. Never retain an absolute vehicle world position.

pub type Seat = (usize, usize); // player, vehicle
const LEASE_MS: u64 = 250;
// Preserve small, intentional leans at entry. A larger displacement left
// over from walking or changing seats can put the eyes behind the backrest.
const ENTRY_RADIUS_M: f32 = 0.22;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum View {
    FirstPerson,
    External,
    Story,
}

#[derive(Clone, Copy)]
pub struct Placement {
    /// OpenXR axes, unscaled. The caller applies its existing heading, scale,
    /// user offsets and IPD. The original head still labels the frame.
    pub head: [f32; 3],
    pub first: bool,
}

#[derive(Default)]
pub struct Passenger {
    seat: Option<Seat>,
    updated: u64,
    reference: Option<(u64, [f32; 3])>,
    reported: u8,
}

impl Passenger {
    pub fn publish(&mut self, now: u64, seat: Option<Seat>) {
        if self.seat != seat || now.saturating_sub(self.updated) > LEASE_MS {
            *self = Self::default();
        }
        self.updated = now;
        self.seat = seat;
    }

    pub fn place(
        &mut self,
        now: u64,
        seat: Seat,
        origin: u64,
        head: [f32; 3],
        consumed: [f32; 2],
        view: View,
    ) -> Option<Placement> {
        if seat.0 == 0 || seat.1 == 0 || self.seat != Some(seat) || now.saturating_sub(self.updated) > LEASE_MS {
            return None;
        }
        // The roomscale ledger uses right/forward. OpenXR uses right/up/back.
        let p = [head[0] - consumed[0], head[1], head[2] + consumed[1]];
        if !p.iter().all(|n| n.is_finite()) {
            return None;
        }
        if self.reference.is_some_and(|(id, _)| id != origin) {
            self.reference = None;
            self.reported = 0;
        }
        let (_, entry) = *self.reference.get_or_insert((origin, p));
        // The independent story camera already has its own absolute eye
        // height. Apply only the user's relative motion to that camera.
        let mut head = p;
        let scene = view == View::Story;
        if scene || entry[0] * entry[0] + entry[2] * entry[2] > ENTRY_RADIUS_M * ENTRY_RADIUS_M {
            head[0] -= entry[0];
            head[2] -= entry[2];
        }
        if scene {
            head[1] -= entry[1];
        }
        let bit = 1 << view as u8;
        let first = self.reported & bit == 0;
        self.reported |= bit;
        Some(Placement { head, first })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SEAT: Seat = (0x1234, 0x5678);

    #[test]
    fn walking_before_mount_is_not_replayed_when_the_director_blends_out_of_fpp() {
        let mut s = Passenger::default();
        s.publish(0, Some(SEAT));
        let head = [0.875, -0.125, 1.25];
        let walked = [0.75, -1.25];
        for view in [View::FirstPerson, View::External, View::FirstPerson] {
            assert_eq!(s.place(10, SEAT, 7, head, walked, view).unwrap().head, [0.125, -0.125, 0.0]);
        }
    }

    #[test]
    fn initial_rear_displacement_is_removed_once_without_limiting_later_leaning() {
        let mut s = Passenger::default();
        s.publish(10, Some(SEAT));
        let head = [0.125, -0.125, 0.75];
        let first = s.place(10, SEAT, 1, head, [0.; 2], View::FirstPerson).unwrap();
        assert_eq!(first.head, [0., -0.125, 0.]);
        assert!(first.first);
        s.publish(100, Some(SEAT));
        let leaned = [0.25, 0.125, 0.25];
        for view in [View::External, View::FirstPerson] {
            let sample = s.place(106, SEAT, 1, leaned, [0.; 2], view).unwrap();
            assert_eq!(sample.head, [0.125, 0.125, -0.5]);
            assert_eq!(sample.first, view == View::External);
        }
    }

    #[test]
    fn no_continuous_recentering_after_an_initially_neutral_sample() {
        let mut s = Passenger::default();
        s.publish(1, Some(SEAT));
        let p = [0.0625, -0.125, 0.125];
        assert_eq!(s.place(1, SEAT, 1, p, [0.; 2], View::FirstPerson).unwrap().head, p);
        let p = [-0.5, 0.125, -0.25];
        assert_eq!(s.place(12, SEAT, 1, p, [0.; 2], View::FirstPerson).unwrap().head, p);
    }

    #[test]
    fn story_lens_tracks_relative_head_motion_and_preserves_the_authored_height() {
        let mut s = Passenger::default();
        s.publish(10, Some(SEAT));
        let base = [-0.25, 0.125, 0.75];
        assert_eq!(s.place(10, SEAT, 1, base, [0.; 2], View::Story).unwrap().head, [0.; 3]);
        let moved = [-0.125, 0.25, 0.5];
        assert_eq!(s.place(80, SEAT, 1, moved, [0.; 2], View::Story).unwrap().head, [0.125, 0.125, -0.25]);
        assert_eq!(s.place(90, SEAT, 1, moved, [0.; 2], View::FirstPerson).unwrap().head, [0.125, 0.25, -0.25]);
    }

    #[test]
    fn unmount_changed_vehicle_and_recenter_never_reuse_a_previous_offset() {
        let mut s = Passenger::default();
        let rear = [0., 0., 0.75];
        let eye = View::FirstPerson;
        s.publish(0, Some(SEAT));
        assert_eq!(s.place(1, SEAT, 1, rear, [0.; 2], eye).unwrap().head, [0.; 3]);
        assert_eq!(s.place(2, SEAT, 2, [0.; 3], [0.; 2], eye).unwrap().head, [0.; 3]);
        assert!(s.place(3, (SEAT.0, 1), 2, rear, [0.; 2], eye).is_none());
        s.publish(4, None);
        assert!(s.place(5, SEAT, 2, rear, [0.; 2], eye).is_none());
        s.publish(6, Some(SEAT));
        assert_eq!(s.place(7, SEAT, 2, rear, [0.; 2], eye).unwrap().head, [0.; 3]);
        s.publish(8, Some((SEAT.0, 1)));
        assert_eq!(s.place(9, (SEAT.0, 1), 2, [0.; 3], [0.; 2], eye).unwrap().head, [0.; 3]);
    }

    #[test]
    fn stale_or_invalid_data_cannot_latch_a_reference() {
        let mut s = Passenger::default();
        let eye = View::FirstPerson;
        s.publish(0, Some(SEAT));
        assert!(s.place(1, SEAT, 1, [f32::NAN; 3], [0.; 2], eye).is_none());
        assert!(s.place(2, SEAT, 1, [0.; 3], [f32::INFINITY; 2], eye).is_none());
        assert!(s.place(260, SEAT, 1, [0.; 3], [0.; 2], eye).is_none());
    }
}
