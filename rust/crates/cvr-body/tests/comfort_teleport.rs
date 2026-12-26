//! Headset-free replay of the production gesture, landing checks and stereo
//! acknowledgement. Only the surface queries, poses, display and clock are synthetic.
use cvr_body::teleport::{self, Action, Blink, Gesture};
use cvr_body::teleport_ground::landing;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Scenario {
    Walk,
    Cancel,
    LostTracking,
    DoorCloses,
    NoEyePair,
    Pushed,
}

fn replay(hz: u64, axis: [f32; 2], yaw: f32, scenario: Scenario) -> usize {
    let mut gesture = Gesture::default();
    let mut blink = Blink::default();
    let mut preview = None;
    let mut count = 0;
    let feet = [-2253.0, 752.0, 12.0];
    let mut epoch = 0;
    for frame in 0..hz {
        let now = frame * 1000 / hz;
        let mut input = teleport::Input::default();
        input.stick = Some(if (100..400).contains(&now) { axis } else { [0., 0.] });
        if (310..360).contains(&now) && scenario == Scenario::Cancel {
            epoch += 1; // a press and release in between game updates
        }
        if (400..480).contains(&now) && scenario == Scenario::LostTracking {
            input.stick = None;
        }
        input.epoch = epoch;
        let check = |start, delta| {
            landing(start, delta, |p, _, floor| {
                if floor {
                    Ok(Some([p[0], p[1], feet[2]]))
                } else {
                    Ok((scenario == Scenario::DoorCloses && now >= 400).then_some(p))
                }
            })
        };
        match gesture.advance(now, input, blink.covered(now)) {
            Action::Hide => {
                preview = None;
                blink.cancel();
            }
            Action::Preview(stick) => {
                let delta = teleport::offset(stick, [0., 1.], yaw).unwrap();
                preview = check(feet, delta);
                assert!(preview.is_some());
            }
            Action::CloseEyes => {
                if preview.is_some() {
                    blink.close(now);
                }
            }
            Action::Commit => {
                assert!(blink.covered(now));
                let goal = preview.take().unwrap();
                let mut from = feet;
                if scenario == Scenario::Pushed {
                    from[0] += 0.5; // the player was pushed after the preview
                }
                let rechecked = check(from, [goal[0] - from[0], goal[1] - from[1]]);
                if rechecked.is_some_and(|to| teleport::same_landing(feet, from, goal, to)) {
                    count += 1;
                    blink.moved(now);
                } else {
                    blink.cancel();
                }
            }
            Action::Keep => {}
        }
        if let Some(token) = blink.token(now) {
            if scenario != Scenario::NoEyePair {
                blink.submitted(token, frame);
            }
        }
    }
    assert!(blink.token(1000).is_none());
    count
}

#[test]
fn replay_across_frame_rates_and_headings() {
    for hz in [30, 45, 60, 72, 80, 90, 120] {
        for angle in (0..360).step_by(15) {
            for stick in [[0., 1.], [0., -0.5], [0.25, 0.], [-0.7, 0.7]] {
                for scenario in [
                    Scenario::Walk,
                    Scenario::Cancel,
                    Scenario::LostTracking,
                    Scenario::DoorCloses,
                    Scenario::NoEyePair,
                    Scenario::Pushed,
                ] {
                    let moves = replay(hz, stick, (angle as f32).to_radians(), scenario);
                    assert_eq!(
                        moves,
                        usize::from(scenario == Scenario::Walk),
                        "{hz} Hz, {angle}°, {stick:?}, {scenario:?}"
                    );
                }
            }
        }
    }
}
