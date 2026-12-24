"""
Linux ARM64 / x86_64 Offline Zero-Dependency Bundle & .deb Builder.

Follows PRD Section 2.2:
  1. Uses conda-forge `python=3.11`, `pyside6=6.8.*`, `qt6-main`, `python-xlib`
     built against GLIBC 2.17 baseline.
  2. Trims QML / QtQuick / QtWebEngine / Qt3D / QtMultimedia / headers / docs
     to target 40-60 MB bundle size.
  3. Removes host-reused libs (`libc`, `libGL`, `libEGL`, `libfontconfig`, etc.)
     and isolates `libstdc++.so.6` / `libgcc_s.so.1` into `.libs_cpp/` plus
     Debian 10 XCB fallback libs into `.libs_xcb_fallback/`.
  4. Runs `audit_elf_bundle.py` as a mandatory release gate.
  5. Outputs both green `.tar.gz` and zero-dependency shell `.deb` installing to
     `/opt/xinchuang-note/`.
"""

from __future__ import annotations

import argparse
import io
import os
import shutil
import stat
import subprocess
import sys
import tarfile
import time
from pathlib import Path
from typing import List, Optional

SCRIPT_DIR = Path(__file__).resolve().parent
PROJECT_ROOT = SCRIPT_DIR.parent
for _p in (str(SCRIPT_DIR), str(PROJECT_ROOT)):
    if _p not in sys.path:
        sys.path.insert(0, _p)

from audit_elf_bundle import FORBIDDEN_BUNDLED_PREFIXES, audit_bundle
from core.app_info import APP_DISPLAY_NAME, APP_NAME, APP_VERSION

CONDA_SUBDIR_MAP = {
    "aarch64": "linux-aarch64",
    "arm64": "linux-aarch64",
    "x86_64": "linux-64",
    "amd64": "linux-64",
}

DEB_ARCH_MAP = {
    "aarch64": "arm64",
    "arm64": "arm64",
    "x86_64": "amd64",
    "amd64": "amd64",
}

# Unused heavy Qt/Python directories & libraries to strip for 40-60MB Widgets-only target
STRIP_PATTERNS = [
    "include",
    "share/doc",
    "share/man",
    "share/gtk-doc",
    "lib/cmake",
    "lib/pkgconfig",
    "lib/qt6/qml",
    "lib/qt6/libexec",
    "lib/qt6/translations",
    "lib/qt6/plugins/designer",
    "lib/qt6/plugins/qmltooling",
    "lib/qt6/plugins/sceneparsers",
    "lib/qt6/plugins/multimedia",
    "lib/qt6/plugins/position",
    "lib/qt6/plugins/sensors",
    "lib/qt6/plugins/sqldrivers",
    "lib/python3.11/test",
    "lib/python3.11/tkinter",
    "lib/python3.11/idlelib",
    "lib/python3.11/ensurepip",
    "lib/python3.11/pydoc_data",
	 "lib/qt6/plugins/help",
    "lib/qt6/plugins/qmllint",
    "lib/qt6/plugins/qmlls",
    "lib/qt6/qhelpgenerator",
    "lib/qt6/qmlaotstats",
    "lib/qt6/qmlcachegen",
    "lib/qt6/qmlimportscanner",
    "lib/qt6/qmljsrootgen",
	"lib/qt6/bin",
]

STRIP_QT_LIB_PREFIXES = (
    "libQt6Quick",
    "libQt6Qml",
    "libQt6WebEngine",
    "libQt6WebChannel",
    "libQt6WebSockets",
    "libQt6Multimedia",
    "libQt63D",
    "libQt6Charts",
    "libQt6DataVisualization",
    "libQt6Designer",
    "libQt6Help",
    "libQt6Graphs",
    "libQt6Pdf",
    "libQt6Positioning",
    "libQt6RemoteObjects",
    "libQt6Scxml",
    "libQt6Sensors",
    "libQt6SerialBus",
    "libQt6SerialPort",
    "libQt6ShaderTools",
    "libQt6SpatialAudio",
    "libQt6Sql",
    "libQt6StateMachine",
    "libQt6Test",
    "libQt6TextToSpeech",
    "libQt6VirtualKeyboard",
	"libQt6Labs",
    "libpyside6qml",
)

CPP_RUNTIME_PREFIXES = ("libstdc++.so.6", "libgcc_s.so.1")
XCB_FALLBACK_PREFIXES = ("libxcb-cursor.so.",)


def _find_conda_tool() -> Optional[str]:
    for tool in ("micromamba", "mamba", "conda"):
        found = shutil.which(tool)
        if found:
            return found
    return None


def create_conda_python_env(target_prefix: Path, arch: str, python_ver: str = "3.11") -> None:
    tool = _find_conda_tool()
    if not tool:
        raise RuntimeError(
            "未检测到 micromamba / mamba / conda。请先安装 micromamba，或通过 --existing-env 指定已准备好的 conda-forge 环境。"
        )
    subdir = CONDA_SUBDIR_MAP[arch]
    env = dict(os.environ)
    env["CONDA_SUBDIR"] = subdir

    cmd = [
        tool,
        "create",
        "-y",
        "-p",
        str(target_prefix),
        "--override-channels",
        "-c",
        "conda-forge",
        f"python={python_ver}",
        "pyside6=6.8.*",
        "qt6-main=6.8.*",
        "python-xlib",
    ]
    print(f"[BUILD] Creating conda-forge env ({subdir}): {' '.join(cmd)}")
    subprocess.run(cmd, env=env, check=True)


def trim_and_isolate_env(bundle_dir: Path, python_dir: Path) -> None:
    """Trim unused QtQuick/QML modules and apply dynamic library isolation strategy."""
    for rel in STRIP_PATTERNS:
        target = python_dir / rel
        if target.is_dir() and not target.is_symlink():
            shutil.rmtree(target, ignore_errors=True)
        elif target.exists() or target.is_symlink():
            target.unlink(missing_ok=True)

    # Remove __pycache__ and .a/.pyc bloat
    for cache_dir in python_dir.rglob("__pycache__"):
        shutil.rmtree(cache_dir, ignore_errors=True)
    for static_lib in python_dir.rglob("*.a"):
        static_lib.unlink(missing_ok=True)

    lib_dir = python_dir / "lib"
    libs_cpp = bundle_dir / ".libs_cpp"
    libs_xcb = bundle_dir / ".libs_xcb_fallback"
    libs_cpp.mkdir(parents=True, exist_ok=True)
    libs_xcb.mkdir(parents=True, exist_ok=True)

    if lib_dir.is_dir():
        for entry in list(lib_dir.iterdir()):
            name = entry.name
            if not entry.is_file() and not entry.is_symlink():
                continue
            # Strip heavy unused Qt6 libraries
            if any(name.startswith(p) for p in STRIP_QT_LIB_PREFIXES):
                entry.unlink(missing_ok=True)
                continue
            # Move libstdc++.so.6 / libgcc_s.so.1 into .libs_cpp/
            if any(name.startswith(p) for p in CPP_RUNTIME_PREFIXES):
                shutil.move(str(entry), str(libs_cpp / name))
                continue
            # Move Debian 10 XCB fallback libs into .libs_xcb_fallback/
            if any(name.startswith(p) for p in XCB_FALLBACK_PREFIXES):
                shutil.move(str(entry), str(libs_xcb / name))
                continue
            # Delete forbidden host libraries (glibc / libGL / libEGL / libfontconfig)
            if any(name.startswith(p) for p in FORBIDDEN_BUNDLED_PREFIXES):
                entry.unlink(missing_ok=True)
                continue

    # Trim matching unused PySide6 Python bindings (.so)
    pyside_dir = python_dir / "lib" / "python3.11" / "site-packages" / "PySide6"
    if pyside_dir.is_dir():
        keep_prefixes = ("QtCore", "QtGui", "QtWidgets", "QtNetwork", "QtDBus", "QtSvg", "__init__", "support")
        for f in list(pyside_dir.iterdir()):
            if f.is_file() and f.suffix == ".so":
                if not any(f.name.startswith(kp) for kp in keep_prefixes):
                    f.unlink(missing_ok=True)

    # Record GLIBCXX threshold marker for launch.sh
    (libs_cpp / "REQUIRED_GLIBCXX").write_text("3.4.30\n", encoding="utf-8")


def copy_application_files(bundle_dir: Path, wl_paste_bin: Optional[Path] = None) -> None:
    app_dest = bundle_dir / "app"
    if app_dest.exists():
        shutil.rmtree(app_dest)
    app_dest.mkdir(parents=True, exist_ok=True)

    shutil.copy2(PROJECT_ROOT / "main.py", app_dest / "main.py")
    for pkg in ("core", "platform_adapter", "ui"):
        shutil.copytree(
            PROJECT_ROOT / pkg,
            app_dest / pkg,
            ignore=shutil.ignore_patterns("__pycache__", "*.pyc", "*.pyo"),
        )

    launch_dst = bundle_dir / "launch.sh"
    shutil.copy2(SCRIPT_DIR / "launch.sh", launch_dst)
    # Normalize LF line endings for Linux shell execution even when built from Windows
    launch_text = launch_dst.read_text(encoding="utf-8").replace("\r\n", "\n")
    launch_dst.write_text(launch_text, encoding="utf-8", newline="\n")
    launch_dst.chmod(launch_dst.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

    icon_src = SCRIPT_DIR / "xinchuang-note.svg"
    if icon_src.is_file():
        shutil.copy2(icon_src, bundle_dir / "xinchuang-note.svg")

    if wl_paste_bin and wl_paste_bin.is_file():
        bin_dir = bundle_dir / "bin"
        bin_dir.mkdir(parents=True, exist_ok=True)
        dst = bin_dir / "wl-paste"
        shutil.copy2(wl_paste_bin, dst)
        dst.chmod(dst.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def build_tar_gz(bundle_dir: Path, out_tar: Path) -> Path:
    out_tar.parent.mkdir(parents=True, exist_ok=True)
    with tarfile.open(out_tar, "w:gz") as tf:
        tf.add(bundle_dir, arcname=APP_NAME)
    return out_tar


def _ar_entry(name: str, payload: bytes, mtime: int) -> bytes:
    header = (
        f"{name:<16}"
        f"{mtime:<12}"
        f"{0:<6}"
        f"{0:<6}"
        f"{'100644':<8}"
        f"{len(payload):<10}"
        "`\n"
    ).encode("ascii")
    assert len(header) == 60
    pad = b"\n" if (len(payload) % 2 == 1) else b""
    return header + payload + pad


def build_zero_dep_deb(bundle_dir: Path, out_deb: Path, arch: str) -> Path:
    """
    Build a zero-dependency shell .deb package in pure Python (ar + control.tar.gz + data.tar.gz).
    Installs self-contained bundle to /opt/xinchuang-note/ with empty Depends and .desktop integration.
    """
    deb_arch = DEB_ARCH_MAP[arch]
    mtime = int(time.time())

    # Calculate installed size in KiB
    total_bytes = sum(p.stat().st_size for p in bundle_dir.rglob("*") if p.is_file())
    installed_kb = max(1, total_bytes // 1024)

    control_txt = (
        f"Package: {APP_NAME}\n"
        f"Version: {APP_VERSION}\n"
        f"Section: utils\n"
        f"Priority: optional\n"
        f"Architecture: {deb_arch}\n"
        f"Installed-Size: {installed_kb}\n"
        f"Maintainer: Xinchuang Office Team <offline@local>\n"
        f"Description: {APP_DISPLAY_NAME} - 跨平台信创桌面便签与剪贴板效率工具\n"
        f" 纯离线、零系统依赖、支持银河麒麟 KylinOS 与统信 UOS (X11/Wayland)。\n"
    ).encode("utf-8")

    postinst_txt = (
        "#!/bin/sh\n"
        "set -e\n"
        f"chmod +x /opt/{APP_NAME}/launch.sh || true\n"
        "if command -v update-desktop-database >/dev/null 2>&1; then\n"
        "    update-desktop-database -q /usr/share/applications || true\n"
        "fi\n"
        "exit 0\n"
    ).encode("utf-8")

    # Build control.tar.gz in memory
    control_buf = io.BytesIO()
    with tarfile.open(fileobj=control_buf, mode="w:gz") as ctar:
        for fname, content, mode in (
            ("./control", control_txt, 0o644),
            ("./postinst", postinst_txt, 0o755),
        ):
            ti = tarfile.TarInfo(name=fname)
            ti.size = len(content)
            ti.mode = mode
            ti.mtime = mtime
            ctar.addfile(ti, io.BytesIO(content))
    control_bytes = control_buf.getvalue()

    # Build data.tar.gz in memory
    desktop_src = SCRIPT_DIR / "xinchuang-note.desktop"
    desktop_bytes = desktop_src.read_text(encoding="utf-8").replace("\r\n", "\n").encode("utf-8")

    data_buf = io.BytesIO()
    with tarfile.open(fileobj=data_buf, mode="w:gz") as dtar:
        # 1. All bundle files under ./opt/xinchuang-note/
        for item in sorted(bundle_dir.rglob("*")):
            rel = item.relative_to(bundle_dir).as_posix()
            arcname = f"./opt/{APP_NAME}/{rel}"
            dtar.add(item, arcname=arcname, recursive=False)

        # 2. Symlink /usr/local/bin/xinchuang-note -> /opt/xinchuang-note/launch.sh
        link_ti = tarfile.TarInfo(name=f"./usr/local/bin/{APP_NAME}")
        link_ti.type = tarfile.SYMTYPE
        link_ti.linkname = f"/opt/{APP_NAME}/launch.sh"
        link_ti.mode = 0o777
        link_ti.mtime = mtime
        dtar.addfile(link_ti)

        # 3. Desktop entry /usr/share/applications/xinchuang-note.desktop
        desk_ti = tarfile.TarInfo(name=f"./usr/share/applications/{APP_NAME}.desktop")
        desk_ti.size = len(desktop_bytes)
        desk_ti.mode = 0o644
        desk_ti.mtime = mtime
        dtar.addfile(desk_ti, io.BytesIO(desktop_bytes))

    data_bytes = data_buf.getvalue()

    # Write standard Debian ar archive
    out_deb.parent.mkdir(parents=True, exist_ok=True)
    with open(out_deb, "wb") as f:
        f.write(b"!<arch>\n")
        f.write(_ar_entry("debian-binary", b"2.0\n", mtime))
        f.write(_ar_entry("control.tar.gz", control_bytes, mtime))
        f.write(_ar_entry("data.tar.gz", data_bytes, mtime))
    return out_deb


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="构建 Linux ARM64/x86_64 离线零依赖便携包与空壳 .deb")
    parser.add_argument("--arch", default="aarch64", choices=["aarch64", "x86_64"])
    parser.add_argument("--output-dir", default=str(PROJECT_ROOT / "dist"))
    parser.add_argument("--existing-env", default="", help="复用已有 conda-forge 环境目录（跳过下载）")
    parser.add_argument("--wl-paste", default="", help="可选：内置 wl-paste 二进制文件路径（用于 Wayland）")
    parser.add_argument("--max-glibc", default="2.17", help="ELF 审计 GLIBC 版本上限")
    parser.add_argument("--skip-audit", action="store_true", help="仅调试用：跳过 ELF 审计门禁")
    args = parser.parse_args(argv)

    out_root = Path(args.output_dir).resolve()
    bundle_dir = out_root / f"{APP_NAME}-{APP_VERSION}-linux-{args.arch}"
    if bundle_dir.exists():
        shutil.rmtree(bundle_dir)
    bundle_dir.mkdir(parents=True, exist_ok=True)

    python_dir = bundle_dir / "python"
    if args.existing_env:
        print(f"[BUILD] Copying existing conda env from {args.existing_env}...")
        shutil.copytree(args.existing_env, python_dir, symlinks=True)
    else:
        create_conda_python_env(python_dir, args.arch)

    print("[BUILD] Trimming QML/unused modules & isolating .libs_cpp / .libs_xcb_fallback...")
    trim_and_isolate_env(bundle_dir, python_dir)

    print("[BUILD] Copying application source & launch.sh...")
    wl_path = Path(args.wl_paste).resolve() if args.wl_paste else None
    copy_application_files(bundle_dir, wl_paste_bin=wl_path)

    if not args.skip_audit:
        print("[BUILD] Running mandatory ELF dependency & GLIBC ceiling audit...")
        report = audit_bundle(bundle_dir, expected_arch=args.arch, max_glibc=args.max_glibc)
        if not report.passed:
            print("[BUILD] ELF audit FAILED! Blocking release packaging:")
            for err in report.errors:
                print(f"  - {err}")
            return 1
        print(
            f"[BUILD] ELF audit PASSED ({report.elf_files_scanned} ELFs, "
            f"max GLIBC={report.max_glibc_found}, max GLIBCXX={report.max_glibcxx_found})"
        )

    tar_path = out_root / f"{APP_NAME}-{APP_VERSION}-linux-{args.arch}.tar.gz"
    build_tar_gz(bundle_dir, tar_path)
    print(f"[BUILD] Created portable archive: {tar_path} ({tar_path.stat().st_size / 1048576:.1f} MB)")

    deb_arch = DEB_ARCH_MAP[args.arch]
    deb_path = out_root / f"{APP_NAME}_{APP_VERSION}_{deb_arch}.deb"
    build_zero_dep_deb(bundle_dir, deb_path, args.arch)
    print(f"[BUILD] Created zero-dep .deb   : {deb_path} ({deb_path.stat().st_size / 1048576:.1f} MB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
