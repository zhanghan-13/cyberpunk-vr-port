# Immersive gameplay and skip requests

From the repository root in the project's Windows x64 Rust/MSVC build environment, run

```powershell
python -B tools/comfort_tests/run.py
```

Use `--wiring-only` for the rendering boundary and localization checks without Rust.
Pass `--input-dir "<game>/cyberpunkvrport/config/input/merged"` to also check the
four native dialogue actions, press events, vehicle call and Alternative crouch bindings against an
installation. These XML checks are read-only. Pass `--game "<game>"` to build the
three optional archive variants in memory, validate their source, verify each graph
and compare the final archives against pinned digests. Run with `--wiring-only`
to perform just these checks and the wiring tests without a Rust build.
The tests exercise controller calibration, arc geometry, assisted landings, release
revalidation, camera handoffs, marker geometry, saved controls, menu key timing,
ride prompt filtering, settings and fast travel confirmation. They do not launch
Cyberpunk, change the OpenXR runtime or simulate successful quest progression.

In a live session, try opening a dialogue with a stick or face button held.
It must not select an answer. Centre the stick, scroll once, then confirm with
A or X. Verify that B skips a line when offered and stops at choices. On sitting
down or standing up the camera should still track both eyes and the head while
its base stays put until the transition settles.

Keep the move stick forward while pointing near and far. Check
that the arc and distance follow the controller even when looking elsewhere.
Pull back to cancel, then try a doorway. The landing should stay in front of any
blocking surface and the preview must not extend on release. Check the optional
stick mode and confirm that eye height is unchanged until adjusted.

Verify that a short Menu press pauses, a long press is a single
request, and loss of focus or an intervening choice cancels the request. Check
that unsupported actions warn once and preserve the VR view. Confirm travel
only after reviewing the station. Changing the waypoint should cancel it.

Hold both stick buttons for half a second during a story prompt. Release both and
verify that settings open once, with no skip or crouch. Point with the controller
and click with its trigger, then repeat the hold to close. A short tap must not
open the panel or request a skip. Check that the landing ring changes colour without an explanatory
pop-up or a controller pulse.

Check a story car from both a neutral seated position and after a room-scale step. Confirm
that each eye follows the seat, leaning still works and B never dismounts V. Hold L3
and push the right stick fully left during a skippable line. Keep it there across the
end of the prompt and check that the radio stays off until released. A fresh D-pad
left press outside dialogue should operate the radio as usual. Request a ride skip
from settings or with a Menu hold. For ordinary scenes, verify that a second hold cancels an outstanding request
and that a reply stops advance. The dedicated Padre exit uses a separate signal
and can skip a visible reply without selecting it. Test a right-stick tap on foot, including with
the left controller resting out of view. Check that a held grip still owns the gadget.
Compare centred HUD corners to the original layout by toggling the comfort setting.

Compare the same line with no input and with a fresh L3 + left flick, using
the debug log's dialogue timestamps. Stop at the first reply prompt. Capture
both eyes to check the position of the hint independently of the desktop mirror.

In an isolated test save, use the existing developer car probe with
`mount rear`, `mount passenger` or `mount driver-animated` to request an animated entry.
Check the `boarding` and `ride` fields of the `comfort` diagnostic, then unmount.
A stationary test vehicle can verify the HUD and seat state. A real scripted
trip is required to verify the destination of a native Skip Ride action.

## Streetkid ride and lift (PC 2.51)

Use a disposable local save and the optional archive built by
`python -B tools/comfort_tests/padre.py --game GAME --output GAME/archive/pc/mod/cvr_padre_ride.archive`.
Without `--output` the tool checks the local source, graph edges and resulting package in memory.
Do not commit the archive, a user save or the game data.

1. During `05a_get_to_the_street`, aim beyond the alley exit from the bar side.
   Check the preview and release on the same spot. A long blink stops inside the
   narrow quest trigger. Advance the conversation on a test save.
2. At `07_get_inside_the_car`, check that the regular boarding choice stays visible.
   The debug command `comfort` reports `padre.active`, `padre.armed` and `padre.installed`.
   Hold Menu for 0.6 s, release and repeat. With `armed=false`, confirming boarding
   should start `08_drive_downtown` and enter the passenger seat.
3. Reload at the door. Arm once and confirm boarding within 30 seconds.
   Check that the mod flag clears and the game advances to `10_go_inside_elevator`
   with no vehicle mounted. Wait for streaming to finish before capturing both eyes.
4. Enter the lift and check `cab`, `liftMoving` and `route` at rest, in motion and
   after stopping. Use the lower floor button. Check for the next objective and
   a fresh teleport after arrival. Never infer success from just a submitted request.


## On-demand rides and story fast-forward

1. With the Padre archive, board normally. Check the centred prompt, then hold
   Menu while seated, while travelling, during a reply and at the roadside stop
   in separate runs. Check that `padre.inCar` and `padre.skipNow` clear, that V
   is on foot near the elevator and that no reply was submitted. Complete a
   normal ride too. It must still use the original car exit and retire the listener.
2. Build the other optional archive from the local installation with
   `python -B tools/comfort_tests/ride_gates.py --game GAME --story --output GAME/archive/pc/mod/cvr_ride_controls.archive`.
   Omit `--story` to keep all section locks. Both variants use the same path.
   Each channel from 1 to 31 belongs to one specific tooltip and its immediate wait.
   The original Exit condition remains available. Only that wait can accept the
   matching VR request. Verify the channel returns to zero when the path ends.
3. Compare a locked section and its unlocked counterpart with the same save,
   hold and camera pose. Record the time to the next reply and confirm that
   no input reaches it. Keep quest actions, combat, decisions and sockets intact.
   A static resource check alone does not demonstrate successful gameplay.

## Ladder and water

- Approach the front of a measured ladder. Hold Menu once with feet on the
  ground, then in a separate run after grabbing the first rung. Verify a stable,
  on-foot landing at the top. Turn around and look down at the ladder to try
  the return transfer. A back-side approach and a missing platform must not
  offer a transfer. Verify native climbing with one stick push as a control.
- Start in deep open water. Dive, swim horizontally, rise and surface. Repeat
  with short flicks, longer deflections and two simultaneous sticks, reversing
  their release order. Check the change in `accepted`, actual displacement
  and the resulting surface or diving state. A new gesture or lost tracking
  must invalidate a pending release. The water buffer never retries a rejected
  destination or replays input from a previous context.
