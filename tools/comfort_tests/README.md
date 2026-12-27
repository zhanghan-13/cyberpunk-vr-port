# Immersive gameplay and skip requests

From the repository root in the project's Windows x64 Rust/MSVC build environment, run

```powershell
python -B tools/comfort_tests/run.py
```

Use `--wiring-only` for the rendering boundary and localization checks without Rust.
Pass `--input-dir "<game>/cyberpunkvrport/config/input/merged"` to also check the
four native dialogue actions, pad button mappings and press events against an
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
