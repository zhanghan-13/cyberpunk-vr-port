# Immersive gameplay and skip requests

From the repository root in the project's Windows x64 Rust/MSVC build environment, run

```powershell
python -B tools/comfort_tests/run.py
```

Use `--wiring-only` for the rendering boundary and localization checks without Rust.
The tests exercise movement, camera handoffs, marker geometry, menu key timing,
ride prompt filtering, settings and fast travel confirmation. They do not launch
Cyberpunk, change the OpenXR runtime or simulate successful quest progression.

In a live session verify that a short Menu press pauses, a long press is a single
request, and loss of focus or an intervening choice cancels the request. Check
that unsupported actions warn once and preserve the VR view. Confirm travel
only after reviewing the station. Changing the waypoint should cancel it.
