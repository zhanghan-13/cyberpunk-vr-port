"""Offline regression checks. No game, OpenXR session or headset required."""
from pathlib import Path
import json
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
RUST = ROOT / "rust"
CRATES = RUST / "crates"


def check_wiring():
    # These boundaries must not select a quad based on locomotion. Upstream
    # menu quads and the normal single-step blink still belong to the port.
    for path in ("cvr-render/src/xr_submit.rs", "cvr-render/src/xr_cycle_end.rs",
                 "cvr-rig/src/vrik/patch_camera.rs", "cvr-rig/src/vrik/locate_camera.rs"):
        text = (CRATES / path).read_text(encoding="utf-8")
        for name in ("comfort_screen", "cvr_body::comfort::", "cvr_body::comfort_skip::"):
            if name in text:
                raise ValueError(f"{path} unexpectedly references {name}")
    locale = json.loads((CRATES / "cvr-ffi/src/mechanics/menu_locale.json").read_text(encoding="utf-8"))
    panels = (CRATES / "cvr-render/src/overlay_panels.rs").read_text(encoding="utf-8")
    for key in ("Hold Menu to skip", "Warn about continuous motion", "Skip current section", "Fast travel near my map pin",
                "Teleport aim", "Point with controller", "Pointer range limit", "Seated eye height offset", "Reset eye height offset"):
        if key not in panels or sum(key in json.dumps(table) for table in locale.values()) < 2:
            raise ValueError(f"Missing control or translation: {key}")
    parser = (CRATES / "cvr-settings/src/live_controls.rs").read_text(encoding="utf-8")
    writer = (CRATES / "cvr-render/src/live_controls_ui.rs").read_text(encoding="utf-8")
    for key in ("xr_teleport_hand_aim", "xr_teleport_range_m", "xr_head_offset_z"):
        if key not in parser or key + "=" not in writer:
            raise ValueError(f"Missing setting: {key}")
    skip = (CRATES / "cvr-ffi/src/mechanics/comfort_skip.rs").read_text(encoding="utf-8")
    for name in ('blink().close', '"ChoiceApply"', '"Exit"', '"Teleport"'):
        if name in skip:
            raise ValueError(f"Unexpected skip side effect: {name}")
    print("Immersive routing and localized skip, aim and height controls checked", flush=True)


def cargo(*args):
    subprocess.run(["cargo", "test", "--locked", *args, "--test-threads=1"], cwd=RUST, check=True)


if __name__ == "__main__":
    check_wiring()
    if "--wiring-only" not in sys.argv:
        cargo("-p", "cvr-body", "-p", "cvr-xr", "-p", "cvr-settings", "-p", "cvr-rig", "--lib", "--")
        cargo("-p", "cvr-body", "--test", "comfort_teleport", "--")
        cargo("-p", "cvr-render", "--lib", "--", "teleport")
        cargo("-p", "cvr-ffi", "--features", "plugin,vrik", "--lib", "--", "comfort_")
