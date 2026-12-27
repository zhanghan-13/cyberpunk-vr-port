"""Offline regression checks. No game, OpenXR session or headset required."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import xml.etree.ElementTree as ET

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
    for key in ("Keep HUD and prompts in view", "Request ride skip", "Hold Menu to skip", "Snap view when sitting or standing up", "Warn about continuous motion", "Skip current section", "Fast travel near my map pin",
                "Teleport aim", "Point with controller", "Pointer range limit", "Seated eye height offset", "Reset eye height offset"):
        if key not in panels or sum(key in json.dumps(table) for table in locale.values()) < 2:
            raise ValueError(f"Missing control or translation: {key}")
    parser = (CRATES / "cvr-settings/src/live_controls.rs").read_text(encoding="utf-8")
    writer = (CRATES / "cvr-render/src/live_controls_ui.rs").read_text(encoding="utf-8")
    for key in ("xr_teleport_hand_aim", "xr_teleport_range_m", "xr_head_offset_z", "xr_comfort_workspot_snap", "xr_comfort_center_hud"):
        if key not in parser or key + "=" not in writer:
            raise ValueError(f"Missing setting: {key}")
    teleport = (CRATES / "cvr-ffi/src/mechanics/teleport.rs").read_text(encoding="utf-8")
    for name in ("scanner_hud::say", "haptics::pulse", "VRHapticEvent", "SetVRHapticPulse"):
        if name in teleport:
            raise ValueError(f"Unexpected pop-up or vibration while aiming: {name}")
    skip = (CRATES / "cvr-ffi/src/mechanics/comfort_skip.rs").read_text(encoding="utf-8")
    controller = (CRATES / "cvr-xr/src/input.rs").read_text(encoding="utf-8")
    if "owned.request" in controller or "both sticks requested a skip" in controller:
        raise ValueError("A stick click pair must not request a skip")
    if any(old in text for text in (skip, panels) for old in ("Tap both sticks", "短按双杆")):
        raise ValueError("Obsolete two-stick skip hint")
    for name in ('blink().close', '"ChoiceApply"', '"Exit"', '"Teleport"'):
        if name in skip:
            raise ValueError(f"Unexpected skip side effect: {name}")
    print("Immersive routing and localized skip, aim, seating and height controls checked", flush=True)


def check_input(path):
    """Optional read-only check against the user's effective merged game bindings."""
    contexts = ET.parse(path / "inputContexts.xml")
    bindings = ET.parse(path / "inputUserMappings.xml")
    actions = contexts.find(".//context[@name='InteractionActions']")
    if actions is None:
        raise ValueError("Missing InteractionActions context")
    for action, button in (("ChoiceScrollUp", "DigitUp"), ("ChoiceScrollDown", "DigitDown"),
                           ("ChoiceApply", "X_SQUARE"), ("SceneFastForward", "DigitLeft")):
        entry = actions.find(f"action[@name='{action}']")
        if entry is None:
            raise ValueError(f"Missing action {action}")
        mapping = entry.get("map")
        if bindings.find(f".//mapping[@name='{mapping}']/button[@id='IK_Pad_{button}']") is None:
            raise ValueError(f"{action} does not use the expected pad button {button}")
        if contexts.find(f".//acceptedEvents[@action='{action}']/event[@name='BUTTON_PRESSED']") is None:
            raise ValueError(f"{action} does not accept a button press")
    if bindings.find(".//mapping[@name='ToggleCrouch_Button_Alternative']/button[@id='IK_Pad_RightThumb']") is None:
        raise ValueError("Expected RightThumb for the Alternative controller scheme")
    if bindings.find(".//mapping[@name='CallVehicle_Button']/button[@id='IK_Pad_DigitRight']") is None:
        raise ValueError("Expected D-pad right for CallVehicle")
    print("Checked D-pad right vehicle binding", flush=True)
    print("Checked Alternative controller crouch binding", flush=True)
    print("Verified four dialogue and fast-forward actions against the installed input files", flush=True)


def check_local_game(game):
    """Generate and validate all three supported archive variants in memory."""
    tool = Path(__file__).parent
    for script, options in [("padre.py", []), ("ride_gates.py", []), ("ride_gates.py", ["--story"])]:
        subprocess.run([sys.executable, "-B", str(tool / script), "--game", str(game), *options], check=True)


def cargo(*args):
    subprocess.run(["cargo", "test", "--locked", *args, "--test-threads=1"], cwd=RUST, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wiring-only", action="store_true")
    parser.add_argument("--input-dir", type=Path, help="Optional folder with merged game input XML")
    parser.add_argument("--game", type=Path, help="Also verify local PC 2.51 scene resources without writing them")
    args = parser.parse_args()
    check_wiring()
    if args.game:
        check_local_game(args.game)
    if args.input_dir:
        check_input(args.input_dir)
    if not args.wiring_only:
        cargo("-p", "cvr-body", "-p", "cvr-xr", "-p", "cvr-settings", "-p", "cvr-rig", "-p", "cvr-input", "-p", "cvr-camera", "--lib", "--")
        cargo("-p", "cvr-gpu", "--lib", "--", "caption::notice::tests")
        cargo("-p", "cvr-body", "--test", "comfort_teleport", "--")
        cargo("-p", "cvr-render", "--lib", "--", "teleport")
        cargo("-p", "cvr-ffi", "--features", "plugin,vrik", "--lib", "--", "comfort_")
