"""Build Windows Release binary (`jian-note.exe` with static CRT, embedded icon & metadata) and green `.zip`."""

from __future__ import annotations

import os
import shutil
import struct
import subprocess
import zipfile
from pathlib import Path

APP_NAME = "jian-note"
APP_VERSION = "1.0.1"
WIN_TARGET = "x86_64-pc-windows-msvc"

SCRIPT_DIR = Path(__file__).resolve().parent
RUST_ROOT = SCRIPT_DIR.parent


def read_pe_imports(exe_path: Path) -> list[str]:
    data = exe_path.read_bytes()
    pe_off = struct.unpack_from("<I", data, 0x3C)[0]
    opt_off = pe_off + 24
    magic = struct.unpack_from("<H", data, opt_off)[0]
    n_sec = struct.unpack_from("<H", data, pe_off + 6)[0]
    opt_sz = struct.unpack_from("<H", data, pe_off + 20)[0]
    sec_off = opt_off + opt_sz
    dd_off = opt_off + (112 if magic == 0x20B else 96)
    imp_rva, _ = struct.unpack_from("<II", data, dd_off + 8)
    if imp_rva == 0:
        return []
    secs = []
    for i in range(n_sec):
        o = sec_off + i * 40
        vsz, vrva, rsz, rptr = struct.unpack_from("<IIII", data, o + 8)
        secs.append((vrva, max(vsz, rsz), rptr))

    def rva2off(rva: int) -> int | None:
        for vrva, sz, rptr in secs:
            if vrva <= rva < vrva + sz:
                return rptr + (rva - vrva)
        return None

    off = rva2off(imp_rva)
    if off is None:
        return []
    dlls: list[str] = []
    while off + 20 <= len(data):
        _, _, _, name_rva, _ = struct.unpack_from("<IIIII", data, off)
        if name_rva == 0:
            break
        noff = rva2off(name_rva)
        if noff is not None:
            end = data.index(b"\x00", noff)
            dlls.append(data[noff:end].decode("ascii", "replace"))
        off += 20
    return dlls


def main() -> int:
    env = dict(os.environ)
    # Statically link MSVC CRT so clean Win10/11 machines never need VCRUNTIME140.dll
    # Scoped via --target + CARGO_TARGET_*_RUSTFLAGS so host proc-macros/build.rs stay dynamic.
    existing_flags = env.get("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS", "").strip()
    if "+crt-static" not in existing_flags:
        env["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"] = (
            f"{existing_flags} -C target-feature=+crt-static".strip()
        )
    cmd = ["cargo", "build", "--release", "--target", WIN_TARGET]
    print(f"[WIN-BUILD] Running: {' '.join(cmd)} (+crt-static)")
    subprocess.run(cmd, cwd=str(RUST_ROOT), env=env, check=True)

    exe_path = RUST_ROOT / "target" / WIN_TARGET / "release" / f"{APP_NAME}.exe"
    if not exe_path.is_file():
        print(f"[WIN-BUILD] Missing binary: {exe_path}")
        return 1

    imports = read_pe_imports(exe_path)
    vc_deps = [d for d in imports if d.lower().startswith(("vcruntime", "msvcp", "ucrtbase"))]
    print(f"[WIN-BUILD] PE Imports ({len(imports)}): {', '.join(imports)}")
    if vc_deps:
        print(f"[WIN-BUILD] WARNING: dynamic VC runtime DLLs detected: {vc_deps}")
    else:
        print("[WIN-BUILD] PE Audit PASS: zero VCRUNTIME140 / MSVCP dynamic dependencies!")

    dist_dir = RUST_ROOT / "dist"
    dist_dir.mkdir(parents=True, exist_ok=True)
    out_exe = dist_dir / f"{APP_NAME}.exe"
    shutil.copy2(exe_path, out_exe)

    zip_path = dist_dir / f"{APP_NAME}-{APP_VERSION}-windows-x86_64.zip"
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
