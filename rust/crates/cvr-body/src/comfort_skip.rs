//! Requests originate on the headset or the settings panel. Only the game
//! thread may check the game state or trigger a skip.
use std::sync::atomic::{AtomicU64, Ordering::*};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Segment {
    #[default]
    None,
    Scene,
    Passenger,
    Driver,
    Ladder,
    Elevator,
    Traversal,
    Swim,
    Travel,
}

impl Segment {
    pub fn from_token(token: u64) -> Self {
        match token as u8 {
            1 => Self::Scene,
            2 => Self::Passenger,
            3 => Self::Driver,
            4 => Self::Ladder,
            5 => Self::Elevator,
            6 => Self::Traversal,
            7 => Self::Swim,
            8 => Self::Travel,
            _ => Self::None,
        }
    }
}

static CURRENT: AtomicU64 = AtomicU64::new(0);
static RIDE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RideStatus {
    Waiting,
    Dialogue,
    Reply,
    Manual,
    Ready,
}

impl RideStatus {
    fn decode(raw: u64, token: u64) -> Self {
        if Segment::from_token(token) != Segment::Passenger || (raw >> 8) != (token >> 8) {
            return Self::Waiting;
        }
        match raw as u8 {
            1 => Self::Dialogue,
            2 => Self::Reply,
            3 => Self::Manual,
            4 => Self::Ready,
            _ => Self::Waiting,
        }
    }
}

pub fn publish_ride(token: u64, status: RideStatus) {
    RIDE.store((token & !255) | status as u64, Release);
}

pub fn ride_status(token: u64) -> RideStatus {
    RideStatus::decode(RIDE.load(Acquire), token)
}
static PENDING: Mutex<Option<(u64, u64)>> = Mutex::new(None);

pub fn current() -> u64 {
    CURRENT.load(Acquire)
}

/// Single writer. Even a transition back to the same type is a new segment.
pub fn publish(segment: Segment) -> u64 {
    let old = current();
    if Segment::from_token(old) == segment {
        return old;
    }
    let token = (old & !255).wrapping_add(256) | segment as u64;
    CURRENT.store(token, Release);
    token
}

pub fn request(token: u64) {
    if Segment::from_token(token) != Segment::None && token == current() {
        *PENDING.lock().unwrap_or_else(|p| p.into_inner()) = Some((token, crate::teleport::now_ms()));
    }
}

pub fn take(token: u64, now: u64) -> bool {
    let pending = PENDING.lock().unwrap_or_else(|p| p.into_inner()).take();
    pending.is_some_and(|(id, at)| id == token && now.saturating_sub(at) <= 450)
}

#[derive(Default)]
enum Phase {
    #[default]
    Ready,
    Plain,
    Hold {
        start: u64,
        token: u64,
    },
    Consumed,
    Tap(u64),
}

#[derive(Default)]
pub struct MenuKey {
    phase: Phase,
    last: u64,
}

#[derive(PartialEq, Debug)]
pub enum Action {
    Nothing,
    Pause,
    Skip(u64),
}

impl MenuKey {
    /// A short press still opens pause. A long press fires exactly once.
    /// Never start a long press when the key was held before a transition.
    pub fn update(&mut self, now: u64, down: bool, token: u64, live: bool) -> Action {
        use Action::*;
        use Phase::*;
        let eligible = live && Segment::from_token(token) != Segment::None;
        let gap = now.saturating_sub(self.last) > 180;
        self.last = now;
        match self.phase {
            Hold { start, token: id } => {
                if !eligible || gap || id != token {
                    self.phase = if down { Consumed } else { Ready };
                } else if !down {
                    self.phase = Tap(now + 70);
                    return Pause;
                } else if now.saturating_sub(start) >= 600 {
                    self.phase = Consumed;
                    return Skip(token);
                }
            }
            Consumed => {
                if !down {
                    self.phase = Ready;
                }
            }
            Plain => {
                if down {
                    return Pause;
                }
                self.phase = Ready;
            }
            Tap(until) if now < until && !gap && live && !down => return Pause,
            Ready | Tap(_) => {
                if !down {
                    self.phase = Ready;
                } else if !eligible {
                    self.phase = Plain;
                    return Pause;
                } else {
                    self.phase = Hold { start: now, token };
                }
            }
        }
        Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::{Action::*, *};

    #[test]
    fn ride_availability_does_not_follow_the_player_to_the_next_trip() {
        let first = 256 + Segment::Passenger as u64;
        let raw = 256 + RideStatus::Ready as u64;
        assert_eq!(RideStatus::decode(raw, first), RideStatus::Ready);
        assert_eq!(RideStatus::decode(raw, first + 512), RideStatus::Waiting);
        assert_eq!(RideStatus::decode(raw, 256 + Segment::Driver as u64), RideStatus::Waiting);
    }

    #[test]
    fn old_or_repeated_requests_cannot_skip_a_later_segment() {
        let first = publish(Segment::Passenger);
        request(first);
        publish(Segment::None);
        let next = publish(Segment::Passenger);
        assert_ne!(first, next);
        assert!(!take(next, crate::teleport::now_ms()));
        request(next);
        assert!(!take(next, crate::teleport::now_ms() + 451));
        request(next);
        assert!(take(next, crate::teleport::now_ms()));
        assert!(!take(next, crate::teleport::now_ms()));
        publish(Segment::None);
    }

    #[test]
    fn menu_tap_still_pauses_and_hold_only_requests_once() {
        let mut k = MenuKey::default();
        assert_eq!(k.update(0, true, 1, true), Nothing);
        assert_eq!(k.update(120, false, 1, true), Pause);
        assert_eq!(k.update(132, false, 1, true), Pause);
        assert_eq!(k.update(220, false, 1, true), Nothing);
        for i in 0..=10 {
            let expected = if i == 6 { Skip(1) } else { Nothing };
            assert_eq!(k.update(300 + 100 * i, true, 1, true), expected);
        }
        assert_eq!(k.update(1400, false, 1, true), Nothing);
        assert_eq!(k.update(1500, true, 256, true), Pause);
    }

    #[test]
    fn delayed_input_focus_loss_and_changing_rides_cancel_the_press() {
        for (delay, token, live) in [(700, 1, true), (90, 1, false), (80, 257, true)] {
            let mut k = MenuKey::default();
            k.update(0, true, 1, true);
            assert_eq!(k.update(delay, true, token, live), Nothing);
            for i in 1..=8 {
                assert_eq!(k.update(delay + i * 100, true, 1, true), Nothing);
            }
            assert_eq!(k.update(delay + 900, false, 1, true), Nothing);
        }
    }
}
