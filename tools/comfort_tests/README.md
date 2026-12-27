# Immersive gameplay and skip requests

From the repository root in the project's Windows x64 Rust/MSVC build environment, run

```powershell
python -B tools/comfort_tests/run.py
```

Use `--wiring-only` for the rendering boundary and localization checks without Rust.
Pass `--input-dir "<game>/cyberpunkvrport/config/input/merged"` to also check the
four native dialogue actions, press events, vehicle call and Alternative crouch bindings against an
installation. These XML checks are read-only.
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
from settings or with a Menu hold. With multiple replies or no offer, the request
should explain what is available. Test a right-stick tap on foot, including with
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
