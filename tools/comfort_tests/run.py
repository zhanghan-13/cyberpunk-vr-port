"""Build and run the fixed-screen OpenXR test in a per-process simulator."""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import winreg

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BUILD = ROOT / "build/local/xrscreen"
SCREEN = ROOT / "rust/crates/cvr-render/src/comfort_screen.rs"


def active_runtime():
    try:
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Khronos\OpenXR\1") as key:
            return winreg.QueryValueEx(key, "ActiveRuntime")[0]
    except FileNotFoundError:
        return None


def build(sdk, loader, folder):
    cargo = subprocess.run([
        "cargo", "build", "--locked", "-p", "openxr-sys", "--target-dir", BUILD / "cargo",
        "--message-format=json",
    ], cwd=ROOT / "rust", check=True, stdout=subprocess.PIPE, encoding="utf-8")
    artifacts = [json.loads(line) for line in cargo.stdout.splitlines()]
    rlib, = (Path(name) for a in artifacts if a.get("target", {}).get("name") == "openxr_sys"
             for name in a["filenames"] if name.endswith(".rlib"))
    subprocess.run([
        "rustc", "--edition=2021", "--crate-type=staticlib", "--extern", f"openxr_sys={rlib}",
        "-L", f"dependency={rlib.parent / 'deps'}", HERE / "screen.rs", "-o", folder / "screen.lib",
    ], cwd=ROOT / "rust", check=True)
    subprocess.run([
        "cl.exe", "/nologo", "/std:c++17", "/EHsc", "/MD", "/utf-8", "/O2", f"/I{sdk / 'include'}",
        HERE / "screen.cpp", "/Fe:screen.exe", "/link", "screen.lib", loader, "d3d12.lib", "dxgi.lib",
        "advapi32.lib", "ole32.lib", "pathcch.lib", "user32.lib", "ws2_32.lib", "userenv.lib",
        "bcrypt.lib", "ntdll.lib", "dbghelp.lib",
    ], cwd=folder, check=True)


def measure(data, label):
    meta = json.loads((data / f"screenshot_status.{label}.json").read_text(encoding="utf-8"))
    geometry = meta["geometry"]
    assert meta["eye"] == "both" and meta["capture_id"] == label
    assert geometry["layout"] == "side_by_side" and geometry["supported"]
    bmp = (data / f"screenshot.{label}.bmp").read_bytes()
    width, height = struct.unpack_from("<ii", bmp, 18)
    bpp, = struct.unpack_from("<H", bmp, 28)
    offset, = struct.unpack_from("<I", bmp, 10)
    assert bmp[:2] == b"BM" and bpp in (24, 32)
    assert width == meta["width"] and abs(height) == meta["height"]
    stride = ((bpp * width + 31) // 32) * 4
    eyes = []
    for side in (0, 1):
        total = blue = red = xsum = 0
        for y in range(4, abs(height), 8):
            for x in range(4, width // 2, 8):
                pixel = offset + y * stride + (x + side * (width // 2)) * (bpp // 8)
                b, g, r = struct.unpack_from("<BBB", bmp, pixel)
                total += 1
                if b > r + 50 and b > g + 20:
                    blue += 1
                    xsum += x
                if r > b + 50 and r > g + 20:
                    red += 1
        eyes.append(dict(blue=blue / total, red=red / total, center=xsum / max(blue, 1) / (width // 2)))
    return dict(frame=meta["capturedFrame"], head=geometry["head"], eyes=eyes, surfaces=geometry["surfaces"])


def verify(frames):
    for name in ("before", "after"):
        left, right = frames[name]["eyes"]
        assert not frames[name]["surfaces"] and left["blue"] > .95 and right["red"] > .95, name
    anchor, = frames["center"]["surfaces"]
    assert anchor["visibility"] == 0 and abs(anchor["size"][0] - 2.2) < .001
    assert abs(anchor["pose"]["position"][2] + 2.) < .001
    for name in ("center", "shift", "turn", "restored"):
        assert frames[name]["surfaces"] == [anchor], name
        assert all(.1 < eye["blue"] < .45 and eye["red"] == 0 for eye in frames[name]["eyes"]), name
    assert .315 < frames["shift"]["head"]["position"][0] < .325
    assert .115 < frames["turn"]["head"]["orientation"][1] < .125
    for side in (0, 1):
        x = {name: frame["eyes"][side]["center"] for name, frame in frames.items()}
        assert x["shift"] < x["center"] - .04, x
        assert x["turn"] > x["center"] + .07, x
        assert abs(x["restored"] - x["center"]) < .01, x


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", required=True, type=Path, help="OpenXR SDK containing include/openxr/")
    parser.add_argument("--loader", type=Path, help="Static x64 /MD openxr_loader.lib (default SDK/lib)")
    parser.add_argument("--runtime", type=Path, required=True, help="64-bit OpenXR Simulator JSON manifest")
    args = parser.parse_args()
    if not __debug__ or ctypes.windll.shell32.IsUserAnAdmin():
        parser.error("Use a non-elevated process with Python assertions enabled. Elevated loaders can ignore XR_RUNTIME_JSON.")
    sdk = args.sdk.resolve(strict=True)
    loader = (args.loader or sdk / "lib/openxr_loader.lib").resolve(strict=True)
    manifest = args.runtime.resolve(strict=True)
    runtime = json.loads(manifest.read_text(encoding="utf-8-sig"))["runtime"]
    dll = (manifest.parent / runtime["library_path"]).resolve(strict=True)
    if runtime.get("name") != "OpenXR Simulator" or dll.name.lower() != "openxr_simulator.dll":
        parser.error("Expected the x64 OpenXR Simulator manifest.")
    BUILD.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(prefix="screen-", dir=BUILD))
    print(f"Evidence in {folder}", flush=True)
    build(sdk, loader, folder)
    exe = folder / "screen.exe"
    data = folder / "OpenXR-Simulator"
    data.mkdir()
    inputs = [exe, dll, loader, SCREEN, HERE / "screen.cpp", HERE / "screen.rs", HERE / "run.py"]
    hashes = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in inputs}
    (folder / "identity.json").write_text(json.dumps(hashes, indent=2), encoding="utf-8")
    env = dict(os.environ, XR_RUNTIME_JSON=str(manifest), SIMXR_DATA_DIR=str(data),
               LOCALAPPDATA=str(folder), SIMXR_AUTOMATION_ONLY="1")
    baseline = active_runtime()
    startup = subprocess.STARTUPINFO()
    startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
    startup.wShowWindow = subprocess.SW_HIDE
    try:
        subprocess.run([exe], cwd=data, env=env, creationflags=subprocess.CREATE_NO_WINDOW,
                       startupinfo=startup, timeout=40, check=True)
    finally:
        if (data / "probe.log").exists():
            print((data / "probe.log").read_text(errors="replace"))
        assert active_runtime() == baseline, "Active OpenXR runtime changed during test"
    frames = {name: measure(data, name) for name in ("before", "center", "shift", "turn", "restored", "after")}
    (folder / "results.json").write_text(json.dumps(frames, indent=2), encoding="utf-8")
    verify(frames)
    print("PASS: stereo, fixed LOCAL quad in both eyes, translation and yaw, return to stereo")


if __name__ == "__main__":
    main()
