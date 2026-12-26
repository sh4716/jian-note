"""Build Windows Release binary (`xinchuang-note.exe` with embedded icon & metadata) and green `.zip`."""

from __future__ import annotations

import shutil
import subprocess
import zipfile
from pathlib import Path

APP_NAME = "xinchuang-note"
APP_VERSION = "1.0.0"

SCRIPT_DIR = Path(__file__).resolve().parent
RUST_ROOT = SCRIPT_DIR.parent


def main() -> int:
    print("[WIN-BUILD] Running: cargo build --release")
    subprocess.run(["cargo", "build", "--release"], cwd=str(RUST_ROOT), check=True)

    exe_path = RUST_ROOT / "target" / "release" / f"{APP_NAME}.exe"
    if not exe_path.is_file():
        print(f"[WIN-BUILD] Missing binary: {exe_path}")
        return 1

    dist_dir = RUST_ROOT / "dist"
    dist_dir.mkdir(parents=True, exist_ok=True)
    out_exe = dist_dir / f"{APP_NAME}.exe"
    shutil.copy2(exe_path, out_exe)

    zip_path = dist_dir / f"{APP_NAME}-rs-{APP_VERSION}-windows-x86_64.zip"
    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
        zf.write(exe_path, arcname=f"{APP_NAME}/{APP_NAME}.exe")
        readme = RUST_ROOT / "README.md"
        if readme.is_file():
            zf.write(readme, arcname=f"{APP_NAME}/README.md")

    print(f"[WIN-BUILD] Standalone .exe : {out_exe} ({out_exe.stat().st_size / 1048576:.2f} MB)")
    print(f"[WIN-BUILD] Portable .zip   : {zip_path} ({zip_path.stat().st_size / 1048576:.2f} MB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
