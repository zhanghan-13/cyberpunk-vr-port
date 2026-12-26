# Fixed-screen OpenXR test

Run from the repository root in a non-elevated x64 MSVC developer shell with
Python 3.10+, the project's Rust toolchain, a D3D12 GPU, the
[OpenXR SDK](https://github.com/KhronosGroup/OpenXR-SDK) and the extracted
[OpenXR Simulator 1.7.1](https://github.com/elliotttate/OpenXR-Simulator/releases/tag/v1.7.1).
Use an x64 static OpenXR loader built with the dynamic CRT (`DYNAMIC_LOADER=OFF`, `/MD`).

```powershell
python -B tools/comfort_tests/run.py --sdk <sdk-root> --loader <openxr_loader.lib> --runtime <openxr_simulator.json>
```

`--sdk` points to the directory containing `include/openxr`. Omit `--loader`
if the library is in `<sdk-root>/lib`. Only the test process uses the simulator.
Its preview may appear briefly. No runtime registration, game, save or headset is needed.

The test builds the actual `comfort_screen.rs` and submits D3D12 colour targets.
It checks the two original eye colours, one shared blue screen at a constant
LOCAL pose, apparent screen movement during a 32 cm sidestep and 0.24 radian
turn, and the return to stereo. Six simulator captures, their measured results
and binary hashes go under `build/local/xrscreen/`. The test covers the
screen and compositor. In-game routing, controls and physical comfort still need playtesting.
