"""
Linux ARM64 / x86_64 Single-Binary Rust Packager & Strict ELF Auditor.

Produces:
  1. Portable green archive `.tar.gz` (single stripped ELF + SVG icon + optional QR asset)
  2. Zero-dependency shell `.deb` installing to `/opt/jian-note/` (empty Depends, NO launch.sh!)

Key Xinchuang guarantees enforced by the built-in ELF release gate:
  - Target architecture matches `aarch64` or `x86_64`
  - Max GLIBC symbol version <= `--max-glibc` (default 2.17; up to 2.28 covers UOS 1043/1060/1070)
  - ZERO `libstdc++.so.*` (no C++ runtime / GLIBCXX mismatch)
  - ZERO `libGL.so.*` / `libEGL.so.*` / `libOpenGL.so.*` / `libvulkan.so.*` (pure CPU tiny-skia)
  - ZERO `libgtk-*` / `libwebkit2gtk*` / `libappindicator*` / `libayatana-appindicator*`
  - ZERO `libxcb-cursor.so.*` / `libsqlite3.so.*` / `libdbus-1.so.*`
"""

from __future__ import annotations

import argparse
import io
import json
import os
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import time
import urllib.request
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Dict, List, Optional, Set, Tuple

APP_NAME = "jian-note"
APP_DISPLAY_NAME = "剪笺"
APP_VERSION = "1.0.1"

SCRIPT_DIR = Path(__file__).resolve().parent
RUST_ROOT = SCRIPT_DIR.parent
REPO_ROOT = RUST_ROOT

ELF_MAGIC = b"\x7fELF"
ELFCLASS64 = 2
ELFDATA2LSB = 1
EM_X86_64 = 62
EM_AARCH64 = 183

ARCH_MAP = {
    "x86_64": EM_X86_64,
    "amd64": EM_X86_64,
    "aarch64": EM_AARCH64,
    "arm64": EM_AARCH64,
}
MACHINE_NAMES = {EM_X86_64: "x86_64", EM_AARCH64: "aarch64"}
DEB_ARCH_MAP = {"aarch64": "arm64", "arm64": "arm64", "x86_64": "amd64", "amd64": "amd64"}
RUST_TRIPLE_MAP = {
    "aarch64": "aarch64-unknown-linux-gnu",
    "arm64": "aarch64-unknown-linux-gnu",
    "x86_64": "x86_64-unknown-linux-gnu",
    "amd64": "x86_64-unknown-linux-gnu",
}

SHT_DYNAMIC = 6
SHT_GNU_VERNEED = 0x6FFFFFFE
DT_NULL = 0
DT_NEEDED = 1

# Only ultra-universal Linux base system libs present on Debian 10 (UOS 1043/1060/1070) & Kylin V10/V11
ALLOWED_RUST_HOST_LIBS: Set[str] = {
    "libc.so.6",
    "libm.so.6",
    "libdl.so.2",
    "libpthread.so.0",
    "librt.so.1",
    "libgcc_s.so.1",
    "ld-linux-aarch64.so.1",
    "ld-linux-x86-64.so.2",
    "linux-vdso.so.1",
}

# Libraries strictly forbidden in Rust single-binary DT_NEEDED
FORBIDDEN_NEEDED_PREFIXES = (
    "libstdc++.so.",
    "libGL.so.",
    "libEGL.so.",
    "libGLX.so.",
    "libOpenGL.so.",
    "libGLdispatch.so.",
    "libvulkan.so.",
    "libwebkit2gtk",
    "libgtk-",
    "libgdk-",
    "libappindicator",
    "libayatana-appindicator",
    "libxcb-cursor.so.",
    "libsqlite3.so.",
    "libdbus-1.so.",
)


def parse_version_tuple(ver: str) -> Tuple[int, ...]:
    parts: List[int] = []
    for tok in ver.strip().split("."):
        try:
            parts.append(int(tok))
        except ValueError:
            break
    return tuple(parts)


def _read_cstr(blob: bytes, offset: int) -> str:
    if offset < 0 or offset >= len(blob):
        return ""
    end = blob.find(b"\x00", offset)
    if end == -1:
        end = len(blob)
    return blob[offset:end].decode("utf-8", errors="replace")


@dataclass
class RustElfAudit:
    binary_path: str
    expected_arch: str
    actual_arch: str
    max_glibc_allowed: str
    max_glibc_found: str
    needed: List[str] = field(default_factory=list)
    glibc_versions: List[str] = field(default_factory=list)
    errors: List[str] = field(default_factory=list)
    passed: bool = False


def audit_rust_elf(
    binary_path: Path,
    *,
    expected_arch: str = "aarch64",
    max_glibc: str = "2.17",
) -> RustElfAudit:
    data = binary_path.read_bytes()
    if len(data) < 64 or data[:4] != ELF_MAGIC or data[4] != ELFCLASS64 or data[5] != ELFDATA2LSB:
        return RustElfAudit(
            binary_path=str(binary_path),
            expected_arch=expected_arch,
            actual_arch="invalid",
            max_glibc_allowed=max_glibc,
            max_glibc_found="N/A",
            errors=[f"不是有效的 ELF64 小端可执行文件：{binary_path}"],
            passed=False,
        )

    e_machine = struct.unpack_from("<H", data, 18)[0]
    e_shoff = struct.unpack_from("<Q", data, 40)[0]
    e_shentsize = struct.unpack_from("<H", data, 58)[0]
    e_shnum = struct.unpack_from("<H", data, 60)[0]
    actual_arch = MACHINE_NAMES.get(e_machine, f"unknown({e_machine})")
    expected_machine = ARCH_MAP[expected_arch.lower()]
    expected_name = MACHINE_NAMES[expected_machine]

    sections = []
    for i in range(e_shnum):
        off = e_shoff + i * e_shentsize
        if off + 64 > len(data):
            break
        _, sh_type, _, _, sh_offset, sh_size, sh_link, sh_info, _, sh_entsize = struct.unpack_from(
            "<IIQQQQIIQQ", data, off
        )
        sections.append((sh_type, sh_offset, sh_size, sh_link, sh_info, sh_entsize))

    needed: List[str] = []
    glibc_set: Set[str] = set()
    glibcxx_set: Set[str] = set()

    for sh_type, sh_offset, sh_size, sh_link, sh_info, sh_entsize in sections:
        if sh_type == SHT_DYNAMIC and sh_link < len(sections):
            _, str_off, str_size, _, _, _ = sections[sh_link]
            dynstr = data[str_off : str_off + str_size]
            step = sh_entsize if sh_entsize >= 16 else 16
            pos = sh_offset
            end = min(len(data), sh_offset + sh_size)
            while pos + 16 <= end:
                d_tag, d_val = struct.unpack_from("<qQ", data, pos)
                pos += step
                if d_tag == DT_NULL:
                    break
                if d_tag == DT_NEEDED:
                    lib = _read_cstr(dynstr, d_val)
                    if lib:
                        needed.append(lib)
        elif sh_type == SHT_GNU_VERNEED and sh_link < len(sections):
            _, str_off, str_size, _, _, _ = sections[sh_link]
            dynstr = data[str_off : str_off + str_size]
            vn_pos = sh_offset
            sec_end = min(len(data), sh_offset + sh_size)
            for _ in range(max(sh_info, 1)):
                if vn_pos + 16 > sec_end:
                    break
                vn_version, vn_cnt, _, vn_aux, vn_next = struct.unpack_from("<HHIII", data, vn_pos)
                if vn_version != 1:
                    break
                vna_pos = vn_pos + vn_aux
                for _ in range(vn_cnt):
                    if vna_pos + 16 > sec_end:
                        break
                    _, _, _, vna_name, vna_next = struct.unpack_from("<IHHII", data, vna_pos)
                    ver = _read_cstr(dynstr, vna_name)
                    if ver.startswith("GLIBC_"):
                        glibc_set.add(ver[6:])
                    elif ver.startswith("GLIBCXX_"):
                        glibcxx_set.add(ver[8:])
                    if vna_next == 0:
                        break
                    vna_pos += vna_next
                if vn_next == 0:
                    break
                vn_pos += vn_next

    glibc_sorted = sorted(glibc_set, key=parse_version_tuple)
    max_found = glibc_sorted[-1] if glibc_sorted else "N/A"
    errors: List[str] = []

    if e_machine != expected_machine:
        errors.append(f"架构不匹配：实际为 {actual_arch}，期望 {expected_name}")
    if glibc_sorted and parse_version_tuple(max_found) > parse_version_tuple(max_glibc):
        errors.append(f"GLIBC 符号超限：最高 GLIBC_{max_found} > 允许上限 {max_glibc}")
    if glibcxx_set:
        errors.append(f"禁止依赖 C++ 运行库 GLIBCXX：{sorted(glibcxx_set)}")

    for dep in needed:
        if any(dep.startswith(p) for p in FORBIDDEN_NEEDED_PREFIXES):
            errors.append(f"命中禁用动态库依赖：{dep}")
        elif dep not in ALLOWED_RUST_HOST_LIBS:
            errors.append(f"发现非白名单宿主动态库依赖：{dep}")

    return RustElfAudit(
        binary_path=str(binary_path),
        expected_arch=expected_name,
        actual_arch=actual_arch,
        max_glibc_allowed=max_glibc,
        max_glibc_found=max_found,
        needed=needed,
        glibc_versions=glibc_sorted,
        errors=errors,
        passed=(len(errors) == 0),
    )


def _ar_entry(name: str, payload: bytes, mtime: int) -> bytes:
    header = f"{name:<16}{mtime:<12}{0:<6}{0:<6}{'100644':<8}{len(payload):<10}`\n".encode("ascii")
    assert len(header) == 60
    pad = b"\n" if (len(payload) % 2 == 1) else b""
    return header + payload + pad


def _normalize_tarinfo(ti: tarfile.TarInfo) -> tarfile.TarInfo:
    ti.uid = 0
    ti.gid = 0
    ti.uname = "root"
    ti.gname = "root"
    ti.mtime = int(ti.mtime)
    ti.pax_headers = {}
    return ti


def _make_dir_tarinfo(name: str, mtime: int) -> tarfile.TarInfo:
    di = tarfile.TarInfo(name=name)
    di.type = tarfile.DIRTYPE
    di.mode = 0o755
    di.mtime = mtime
    return _normalize_tarinfo(di)


def _build_postinst() -> bytes:
    return (
        "#!/bin/sh\n"
        "set -e\n"
        f"chmod +x /opt/{APP_NAME}/{APP_NAME} || true\n"
        f'DESKTOP_SRC="/usr/share/applications/{APP_NAME}.desktop"\n'
        'if [ -f "$DESKTOP_SRC" ] && [ -r /etc/passwd ]; then\n'
        '    while IFS=: read -r u_name _pw u_uid u_gid _gecos u_home _sh; do\n'
        '        case "$u_uid" in ""|*[!0-9]*) continue ;; esac\n'
        '        if [ "$u_uid" -ge 1000 ] && [ "$u_name" != "nobody" ] && [ -d "$u_home" ]; then\n'
        '            desk=""\n'
        '            [ -d "$u_home/桌面" ] && desk="$u_home/桌面"\n'
        '            [ -z "$desk" ] && [ -d "$u_home/Desktop" ] && desk="$u_home/Desktop"\n'
        '            if [ -n "$desk" ]; then\n'
        f'                cp -f "$DESKTOP_SRC" "$desk/{APP_NAME}.desktop" || true\n'
        f'                chown "$u_uid:$u_gid" "$desk/{APP_NAME}.desktop" 2>/dev/null || true\n'
        f'                chmod 755 "$desk/{APP_NAME}.desktop" || true\n'
        f'                su - "$u_name" -c "gio set \'$desk/{APP_NAME}.desktop\' metadata::trusted true" 2>/dev/null || true\n'
        '            fi\n'
        '        fi\n'
        '    done < /etc/passwd\n'
        'fi\n'
        "command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q /usr/share/applications || true\n"
        "exit 0\n"
    ).encode("utf-8")


def _build_prerm() -> bytes:
    return (
        "#!/bin/sh\n"
        "set -e\n"
        'if [ "${1:-}" = "remove" ] || [ "${1:-}" = "upgrade" ]; then\n'
        f'    pkill -TERM -x "{APP_NAME}" 2>/dev/null || true\n'
        'fi\n'
        "exit 0\n"
    ).encode("utf-8")


def _build_postrm() -> bytes:
    return (
        "#!/bin/sh\n"
        "set -e\n"
        'if [ "${1:-}" = "remove" ] || [ "${1:-}" = "purge" ]; then\n'
        '    if [ -r /etc/passwd ]; then\n'
        '        while IFS=: read -r u_name _pw u_uid _gid _gecos u_home _sh; do\n'
        '            case "$u_uid" in ""|*[!0-9]*) continue ;; esac\n'
        '            if [ "$u_uid" -ge 1000 ] && [ "$u_name" != "nobody" ]; then\n'
        f'                rm -f "$u_home/桌面/{APP_NAME}.desktop" "$u_home/Desktop/{APP_NAME}.desktop" || true\n'
        '            fi\n'
        '        done < /etc/passwd\n'
        '    fi\n'
        '    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q /usr/share/applications || true\n'
        'fi\n'
        "exit 0\n"
    ).encode("utf-8")


def _build_user_install_sh() -> bytes:
    return (
        "#!/bin/sh\n"
        "# 免 sudo 用户级安装脚本（无需 root 权限、无需 FUSE）\n"
        "set -eu\n"
        'SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"\n'
        'BIN_DIR="$HOME/.local/bin"\n'
        'APP_DIR="$HOME/.local/share/applications"\n'
        'ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"\n'
        'mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR"\n'
        f'cp -f "$SCRIPT_DIR/{APP_NAME}" "$BIN_DIR/{APP_NAME}"\n'
        f'chmod 755 "$BIN_DIR/{APP_NAME}"\n'
        f'if [ -f "$SCRIPT_DIR/{APP_NAME}.svg" ]; then\n'
        f'    cp -f "$SCRIPT_DIR/{APP_NAME}.svg" "$ICON_DIR/{APP_NAME}.svg"\n'
        "fi\n"
        f'cat > "$APP_DIR/{APP_NAME}.desktop" <<EOF\n'
        "[Desktop Entry]\n"
        "Type=Application\n"
        f"Name={APP_DISPLAY_NAME}\n"
        f"Name[zh_CN]={APP_DISPLAY_NAME}\n"
        "Comment=纯离线桌面便签、待办清单与剪贴板历史工具\n"
        f'Exec="$BIN_DIR/{APP_NAME}"\n'
        f"Icon=$ICON_DIR/{APP_NAME}.svg\n"
        "Terminal=false\n"
        "Categories=Utility;Office;\n"
        f"StartupWMClass={APP_NAME}\n"
        "EOF\n"
        f'chmod 755 "$APP_DIR/{APP_NAME}.desktop"\n'
        'desk=""\n'
        '[ -d "$HOME/桌面" ] && desk="$HOME/桌面"\n'
        '[ -z "$desk" ] && [ -d "$HOME/Desktop" ] && desk="$HOME/Desktop"\n'
        'if [ -n "$desk" ]; then\n'
        f'    cp -f "$APP_DIR/{APP_NAME}.desktop" "$desk/{APP_NAME}.desktop"\n'
        f'    chmod 755 "$desk/{APP_NAME}.desktop"\n'
        f'    command -v gio >/dev/null 2>&1 && gio set "$desk/{APP_NAME}.desktop" metadata::trusted true 2>/dev/null || true\n'
        "fi\n"
        'command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$APP_DIR" || true\n'
        f'echo "[OK] 已免 sudo 安装到 $BIN_DIR/{APP_NAME}，可直接从应用菜单或桌面启动！"\n'
    ).encode("utf-8")


def _build_user_uninstall_sh() -> bytes:
    return (
        "#!/bin/sh\n"
        "# 免 sudo 用户级卸载脚本（不删除你的本地便签与剪贴板数据）\n"
        "set -eu\n"
        f'pkill -TERM -x "{APP_NAME}" 2>/dev/null || true\n'
        f'rm -f "$HOME/.local/bin/{APP_NAME}" \\\n'
        f'      "$HOME/.local/share/applications/{APP_NAME}.desktop" \\\n'
        f'      "$HOME/.local/share/icons/hicolor/scalable/apps/{APP_NAME}.svg" \\\n'
        f'      "$HOME/桌面/{APP_NAME}.desktop" \\\n'
        f'      "$HOME/Desktop/{APP_NAME}.desktop"\n'
        'command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$HOME/.local/share/applications" || true\n'
        'echo "[OK] 已卸载程序与快捷方式（用户数据目录 ~/.local/share/jian-note 已保留）。"\n'
    ).encode("utf-8")


def _ensure_appimage_runtime(arch: str, runtime_override: str) -> Optional[Path]:
    if runtime_override:
        p = Path(runtime_override).expanduser().resolve()
        return p if p.is_file() else None
    cache_dir = SCRIPT_DIR / ".cache"
    cache_dir.mkdir(parents=True, exist_ok=True)
    runtime_name = f"runtime-{arch}"
    cached = cache_dir / runtime_name
    if cached.is_file() and cached.stat().st_size > 64 * 1024:
        return cached
    url = f"https://github.com/AppImage/type2-runtime/releases/download/continuous/{runtime_name}"
    print(f"[APPIMAGE] Downloading static type2-runtime: {url}")
    try:
        req = urllib.request.Request(url, headers={"User-Agent": f"{APP_NAME}-packager/1.0"})
        with urllib.request.urlopen(req, timeout=45) as resp:
            data = resp.read()
        if len(data) < 64 * 1024 or data[:4] != ELF_MAGIC:
            print(f"[APPIMAGE] Downloaded runtime invalid ({len(data)} bytes)")
            return None
        cached.write_bytes(data)
        return cached
    except Exception as e:
        print(f"[APPIMAGE] Failed to download {runtime_name}: {e}")
        return None


def build_appimage(
    bin_path: Path,
    out_dir: Path,
    arch: str,
    runtime_override: str = "",
) -> Optional[Path]:
    """Assemble a standard Type-2 AppImage (static type2-runtime + SquashFS AppDir)."""
    mksquashfs = shutil.which("mksquashfs")
    if not mksquashfs:
        print(
            "[APPIMAGE] 未找到 `mksquashfs`（请在 Linux/WSL 下安装 `squashfs-tools` 后重试，"
            "或使用 GitHub Actions release.yml 自动构建 AppImage）。"
        )
        return None

    runtime_path = _ensure_appimage_runtime(arch, runtime_override)
    if not runtime_path:
        return None

    appdir = out_dir / f"{APP_NAME}-{arch}.AppDir"
    if appdir.exists():
        shutil.rmtree(appdir)
    (appdir / "usr" / "bin").mkdir(parents=True, exist_ok=True)
    (appdir / "usr" / "share" / "applications").mkdir(parents=True, exist_ok=True)
    (appdir / "usr" / "share" / "icons" / "hicolor" / "scalable" / "apps").mkdir(
        parents=True, exist_ok=True
    )

    dst_bin = appdir / "usr" / "bin" / APP_NAME
    shutil.copy2(bin_path, dst_bin)
    dst_bin.chmod(0o755)

    apprun = appdir / "AppRun"
    apprun.write_bytes(
        (
            "#!/bin/sh\n"
            'HERE="$(dirname "$(readlink -f "$0")")"\n'
            f'exec "$HERE/usr/bin/{APP_NAME}" "$@"\n'
        ).encode("utf-8")
    )
    apprun.chmod(0o755)

    desktop_txt = (
        "[Desktop Entry]\n"
        "Type=Application\n"
        f"Name={APP_DISPLAY_NAME}\n"
        f"Name[zh_CN]={APP_DISPLAY_NAME}\n"
        "Comment=纯离线桌面便签、待办清单与剪贴板历史工具\n"
        f"Exec={APP_NAME}\n"
        f"Icon={APP_NAME}\n"
        "Terminal=false\n"
        "Categories=Utility;Office;\n"
        f"StartupWMClass={APP_NAME}\n"
    )
    (appdir / f"{APP_NAME}.desktop").write_bytes(desktop_txt.encode("utf-8"))
    (appdir / "usr" / "share" / "applications" / f"{APP_NAME}.desktop").write_bytes(
        desktop_txt.encode("utf-8")
    )

    icon_src = SCRIPT_DIR / f"{APP_NAME}.svg"
    if icon_src.is_file():
        shutil.copy2(icon_src, appdir / f"{APP_NAME}.svg")
        shutil.copy2(icon_src, appdir / ".DirIcon")
        shutil.copy2(
            icon_src,
            appdir / "usr" / "share" / "icons" / "hicolor" / "scalable" / "apps" / f"{APP_NAME}.svg",
        )

    sqfs_path = out_dir / f"{APP_NAME}-{APP_VERSION}-{arch}.squashfs"
    if sqfs_path.exists():
        sqfs_path.unlink()

    cmd = [
        mksquashfs,
        str(appdir),
        str(sqfs_path),
        "-root-owned",
        "-noappend",
        "-comp",
        "gzip",
        "-b",
        "131072",
    ]
    print(f"[APPIMAGE] Running: {' '.join(cmd)}")
    subprocess.run(cmd, check=True)

    appimage_path = out_dir / f"{APP_NAME}-{APP_VERSION}-{arch}.AppImage"
    with open(appimage_path, "wb") as out_f:
        out_f.write(runtime_path.read_bytes())
        out_f.write(sqfs_path.read_bytes())
    appimage_path.chmod(0o755)
    sqfs_path.unlink(missing_ok=True)
    shutil.rmtree(appdir, ignore_errors=True)
    return appimage_path


def build_tar_and_deb(bundle_dir: Path, out_dir: Path, arch: str) -> Tuple[Path, Path]:
    deb_arch = DEB_ARCH_MAP[arch]
    mtime = int(time.time())
    out_dir.mkdir(parents=True, exist_ok=True)

    def _tar_filter(ti: tarfile.TarInfo) -> tarfile.TarInfo:
        base = ti.name.rsplit("/", 1)[-1]
        if ti.isdir():
            ti.mode = 0o755
        elif base in (APP_NAME, "install-user.sh", "uninstall-user.sh"):
            ti.mode = 0o755
        else:
            ti.mode = 0o644
        return _normalize_tarinfo(ti)

    tar_path = out_dir / f"{APP_NAME}-{APP_VERSION}-linux-{arch}.tar.gz"
    with tarfile.open(tar_path, "w:gz", compresslevel=6) as tf:
        tf.add(bundle_dir, arcname=APP_NAME, filter=_tar_filter)

    total_bytes = sum(
        p.stat().st_size
        for p in bundle_dir.rglob("*")
        if p.is_file() and p.name not in ("install-user.sh", "uninstall-user.sh")
    )
    installed_kb = max(1, total_bytes // 1024)

    control_txt = (
        f"Package: {APP_NAME}\n"
        f"Version: {APP_VERSION}\n"
        f"Section: utils\n"
        f"Priority: optional\n"
        f"Architecture: {deb_arch}\n"
        f"Installed-Size: {installed_kb}\n"
        f"Maintainer: 老沈 (sh4716) <https://github.com/sh4716/jian-note>\n"
        f"Description: {APP_DISPLAY_NAME} (Rust 原生单文件零依赖版)\n"
        f" 纯离线、零系统依赖、纯CPU软渲染，支持 UOS 1043/1060/1070 与银河麒麟 X11/Wayland。\n"
    ).encode("utf-8")

    control_buf = io.BytesIO()
    with tarfile.open(fileobj=control_buf, mode="w:gz", format=tarfile.GNU_FORMAT) as ctar:
        ctar.addfile(_make_dir_tarinfo("./", mtime))
        for name, content, mode in (
            ("./control", control_txt, 0o644),
            ("./postinst", _build_postinst(), 0o755),
            ("./prerm", _build_prerm(), 0o755),
            ("./postrm", _build_postrm(), 0o755),
        ):
            ti = tarfile.TarInfo(name=name)
            ti.size = len(content)
            ti.mode = mode
            ti.mtime = mtime
            _normalize_tarinfo(ti)
            ctar.addfile(ti, io.BytesIO(content))

    desktop_bytes = (SCRIPT_DIR / "jian-note.desktop").read_text(encoding="utf-8").replace("\r\n", "\n").encode("utf-8")

    data_buf = io.BytesIO()
    with tarfile.open(fileobj=data_buf, mode="w:xz", format=tarfile.GNU_FORMAT, preset=6) as dtar:
        seen: Set[str] = set()

        def ensure_dir(rel_dir: str) -> None:
            if "." not in seen:
                seen.add(".")
                dtar.addfile(_make_dir_tarinfo("./", mtime))
            cur = "."
            for part in [p for p in rel_dir.strip("./").split("/") if p and p != "."]:
                cur = f"{cur}/{part}"
                if cur not in seen:
                    seen.add(cur)
                    dtar.addfile(_make_dir_tarinfo(f"{cur}/", mtime))

        ensure_dir(f"./opt/{APP_NAME}")
        for item in sorted(bundle_dir.rglob("*"), key=lambda p: p.relative_to(bundle_dir).parts):
            if item.name in ("install-user.sh", "uninstall-user.sh"):
                continue
            rel_posix = item.relative_to(bundle_dir).as_posix()
            arcname = f"./opt/{APP_NAME}/{rel_posix}"
            parent = f"./opt/{APP_NAME}/{rel_posix.rsplit('/', 1)[0]}" if "/" in rel_posix else f"./opt/{APP_NAME}"
            ensure_dir(parent)
            if item.is_dir():
                ensure_dir(arcname)
            else:
                ti = dtar.gettarinfo(str(item), arcname=arcname)
                if item.name == APP_NAME:
                    ti.mode = 0o755
                else:
                    ti.mode = 0o644
                _normalize_tarinfo(ti)
                with open(item, "rb") as f:
                    dtar.addfile(ti, f)

        ensure_dir("./usr/local/bin")
        link_ti = tarfile.TarInfo(name=f"./usr/local/bin/{APP_NAME}")
        link_ti.type = tarfile.SYMTYPE
        link_ti.linkname = f"/opt/{APP_NAME}/{APP_NAME}"
        link_ti.mode = 0o777
        link_ti.mtime = mtime
        _normalize_tarinfo(link_ti)
        dtar.addfile(link_ti)

        ensure_dir("./usr/share/applications")
        desk_ti = tarfile.TarInfo(name=f"./usr/share/applications/{APP_NAME}.desktop")
        desk_ti.size = len(desktop_bytes)
        desk_ti.mode = 0o644
        desk_ti.mtime = mtime
        _normalize_tarinfo(desk_ti)
        dtar.addfile(desk_ti, io.BytesIO(desktop_bytes))

    deb_path = out_dir / f"{APP_NAME}_{APP_VERSION}_{deb_arch}.deb"
    with open(deb_path, "wb") as f:
        f.write(b"!<arch>\n")
        f.write(_ar_entry("debian-binary", b"2.0\n", mtime))
        f.write(_ar_entry("control.tar.gz", control_buf.getvalue(), mtime))
        f.write(_ar_entry("data.tar.xz", data_buf.getvalue(), mtime))

    return tar_path, deb_path


def _build_env_with_zig() -> Dict[str, str]:
    env = dict(os.environ)
    if shutil.which("zig", path=env.get("PATH")):
        return env
    # Auto-discover pip-installed `ziglang` package (e.g. Windows Python314\Lib\site-packages\ziglang)
    candidates: List[Path] = []
    try:
        import ziglang  # type: ignore

        candidates.append(Path(ziglang.__file__).resolve().parent)
    except Exception:
        pass
    for py in ("python", "python3", "py"):
        if shutil.which(py):
            try:
                res = subprocess.run(
                    [py, "-c", "import ziglang, pathlib; print(pathlib.Path(ziglang.__file__).resolve().parent)"],
                    capture_output=True,
                    text=True,
                    timeout=5,
                )
                if res.returncode == 0 and res.stdout.strip():
                    candidates.append(Path(res.stdout.strip()))
            except Exception:
                pass
    for cand in candidates:
        if (cand / "zig.exe").is_file() or (cand / "zig").is_file():
            env["PATH"] = f"{cand}{os.pathsep}{env.get('PATH', '')}"
            break
    return env


def _has_cargo_zigbuild(env: Dict[str, str]) -> bool:
    if shutil.which("cargo-zigbuild", path=env.get("PATH")):
        return True
    if shutil.which("cargo", path=env.get("PATH")):
        res = subprocess.run(["cargo", "zigbuild", "--help"], env=env, capture_output=True)
        return res.returncode == 0
    return False


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="构建 Rust 单文件零依赖信创离线包与严格 ELF 审计")
    parser.add_argument("--arch", default="aarch64", choices=["aarch64", "x86_64"])
    parser.add_argument("--binary", default="", help="已有编译好的 Linux ELF 可执行文件路径（跳过 cargo 编译）")
    parser.add_argument("--glibc-target", default="2.17", help="cargo-zigbuild 目标 GLIBC 版本（默认 2.17，可设 2.28）")
    parser.add_argument("--max-glibc", default="2.28", help="ELF 审计允许的 GLIBC 上限（默认 2.28，覆盖 UOS 1043/1060/1070）")
    parser.add_argument("--output-dir", default=str(RUST_ROOT / "dist"))
    parser.add_argument("--audit-only", action="store_true", help="仅执行 ELF 审计不打包")
    parser.add_argument("--appimage", action="store_true", help="同时生成免 sudo 单文件 Type-2 .AppImage")
    parser.add_argument("--appimage-runtime", default="", help="本地 AppImage type2-runtime 路径（可选，留空自动下载）")
    args = parser.parse_args(argv)

    triple = RUST_TRIPLE_MAP[args.arch]
    if args.binary:
        bin_path = Path(args.binary).expanduser().resolve()
    else:
        build_env = _build_env_with_zig()
        if _has_cargo_zigbuild(build_env) and shutil.which("zig", path=build_env.get("PATH")):
            target_spec = f"{triple}.{args.glibc_target}"
            cmd = ["cargo", "zigbuild", "--release", "--target", target_spec]
            print(f"[BUILD] Running: {' '.join(cmd)}")
            subprocess.run(cmd, cwd=str(RUST_ROOT), env=build_env, check=True)
            bin_path = RUST_ROOT / "target" / triple / "release" / APP_NAME
        else:
            cmd = ["cargo", "build", "--release", "--target", triple]
            print(f"[BUILD] cargo-zigbuild/zig not found, running native: {' '.join(cmd)}")
            subprocess.run(cmd, cwd=str(RUST_ROOT), env=build_env, check=True)
            bin_path = RUST_ROOT / "target" / triple / "release" / APP_NAME

    if not bin_path.is_file():
        print(f"[BUILD] 找不到编译产物：{bin_path}")
        return 1

    report = audit_rust_elf(bin_path, expected_arch=args.arch, max_glibc=args.max_glibc)
    print("=" * 68)
    print(f"[RUST ELF AUDIT] Binary : {report.binary_path} ({bin_path.stat().st_size / 1048576:.2f} MB)")
    print(f"[RUST ELF AUDIT] Arch   : {report.actual_arch} (expected {report.expected_arch})")
    print(f"[RUST ELF AUDIT] GLIBC  : max {report.max_glibc_found} (limit {report.max_glibc_allowed})")
    print(f"[RUST ELF AUDIT] NEEDED : {', '.join(report.needed)}")
    print(f"[RUST ELF AUDIT] Status : {'PASS' if report.passed else 'FAIL'}")
    print("=" * 68)
    if not report.passed:
        for e in report.errors:
            print(f"  [FAIL] {e}")
        return 1
    if args.audit_only:
        return 0

    out_dir = Path(args.output_dir).resolve()
    bundle_dir = out_dir / f"{APP_NAME}-{APP_VERSION}-linux-{args.arch}"
    if bundle_dir.exists():
        shutil.rmtree(bundle_dir)
    bundle_dir.mkdir(parents=True, exist_ok=True)

    dst_bin = bundle_dir / APP_NAME
    shutil.copy2(bin_path, dst_bin)
    dst_bin.chmod(dst_bin.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

    icon_src = RUST_ROOT / "packaging" / "jian-note.svg"
    if icon_src.is_file():
        shutil.copy2(icon_src, bundle_dir / "jian-note.svg")

    # Include zero-sudo user-level install/uninstall helpers inside the portable bundle
    user_inst = bundle_dir / "install-user.sh"
    user_inst.write_bytes(_build_user_install_sh())
    user_inst.chmod(0o755)
    user_uninst = bundle_dir / "uninstall-user.sh"
    user_uninst.write_bytes(_build_user_uninstall_sh())
    user_uninst.chmod(0o755)

    assets_src = RUST_ROOT / "assets"
    if assets_src.is_dir():
        for qr_name in ("wechat_qr.png", "wechat_qr.jpg", "wechat_qr.jpeg"):
            cand = assets_src / qr_name
            if cand.is_file():
                (bundle_dir / "assets").mkdir(exist_ok=True)
                shutil.copy2(cand, bundle_dir / "assets" / qr_name)

    tar_path, deb_path = build_tar_and_deb(bundle_dir, out_dir, args.arch)
    print(f"[BUILD] Portable .tar.gz : {tar_path} ({tar_path.stat().st_size / 1048576:.2f} MB)")
    print(f"[BUILD] Zero-dep .deb    : {deb_path} ({deb_path.stat().st_size / 1048576:.2f} MB)")

    if args.appimage:
        ai_path = build_appimage(bin_path, out_dir, args.arch, args.appimage_runtime)
        if ai_path is None:
            return 1
        print(f"[BUILD] Single .AppImage : {ai_path} ({ai_path.stat().st_size / 1048576:.2f} MB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
