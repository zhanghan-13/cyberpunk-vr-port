//! Headset-free replay of the production gesture, landing checks and stereo
//! acknowledgement. Only the surface queries, poses, display and clock are synthetic.
use cvr_body::teleport::{self, Action, Blink, Gesture};
use cvr_body::teleport_ground::landing;

#[test]
fn holding_forward_aims_with_the_hand_and_release_uses_only_the_displayed_ring() {
    use cvr_body::teleport::{aim_controls, Input, Kind};
    use cvr_body::teleport_aim::trace;
    use cvr_body::teleport_ground::assisted_landing;

    let feet = [-2245.0, 750.0, 12.0];
    let hand = [-2245.25, 750.3, 13.05];
    let flat = |a: [f32; 3], _: [f32; 3], floor: bool| Ok(floor.then_some([a[0], a[1], feet[2]]));
    let mut g = Gesture::default();
    let mut input = Input::default();
    let mut update = |ms, y, covered| {
        let (s, k) = aim_controls(([0., y], Kind::Walk), Some(0)).unwrap();
        input.stick = Some(s);
        input.kind = k;
        g.advance(ms, input, covered)
    };
    assert_eq!(update(0, 0., false), Action::Hide);
    let mut shown = None;
    for (ms, degrees) in [(10, -60.0_f32), (65, -25.), (125, 0.), (170, 15.)] {
        assert_eq!(update(ms, 1., false), Action::Preview([0., 1.]));
        let (s, c) = degrees.to_radians().sin_cos();
        let arc = trace(feet, hand, [-c, 0., s], 12., |a, b| {
            Ok((b[2] <= feet[2]).then(|| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * (feet[2] - a[2]) / (b[2] - a[2]))))
        })
        .unwrap();
        let delta = [arc.target[0] - feet[0], arc.target[1] - feet[1]];
        let end = assisted_landing(feet, delta, flat).unwrap();
        // Same forward stick throughout, yet the marker moves further left.
        assert!(end[0] < shown.unwrap_or(feet)[0]);
        shown = Some(end);
    }
    let end = shown.unwrap();
    assert_eq!(update(190, 0., false), Action::Keep);
    assert_eq!(update(240, 0., false), Action::CloseEyes);
    assert_eq!(update(250, 0., false), Action::Keep);
    assert_eq!(update(260, 0., true), Action::Commit);
    let delta = [end[0] - feet[0], end[1] - feet[1]];
    assert_eq!(landing(feet, delta, flat), Some(end));
    // New obstacle after release. No fallback to a different point.
    assert!(landing(feet, delta, |a, b, floor| if floor { flat(a, b, true) } else { Ok(Some(a)) }).is_none());
    assert_eq!(update(290, 0., true), Action::Hide);
}

#[test]
fn tutorial_drops_a_held_turn_and_restores_thirty_degree_steps() {
    use cvr_body::comfort::{cinematic, Motion, Route, Router};
    use cvr_body::policy::route_controller_turn;
    let mut router = Router::default();
    let mut armed = 0;
    let mut turn = |now, tier, axis| {
        let route = router.update(
            now,
            Motion {
                enabled: true,
                scene: cinematic(tier),
                ..Motion::default()
            },
        );
        assert!(matches!(route, Route::Foot | Route::Scripted));
        let cmd = route_controller_turn(axis, axis, !route.blocks_snap(tier), &mut armed, 30., 0.8, 0.5);
        if route == Route::Foot {
            assert_eq!(cmd.axis, 0.);
        }
        cmd.snap_degrees
    };
    assert_eq!(turn(0, 1, 0.), 0.);
    assert_eq!(turn(10, 5, 1.), 0.);
    assert_eq!(turn(20, 4, 1.), 0.);
    assert_eq!(turn(300, 3, 1.), 0.);
    assert_eq!(turn(310, 3, 0.), 0.);
    assert_eq!(turn(320, 3, 1.), -30.);
    assert_eq!(turn(330, 2, 1.), 0.);
    assert_eq!(turn(340, 2, 0.), 0.);
    assert_eq!(turn(350, 2, -1.), 30.);
}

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
