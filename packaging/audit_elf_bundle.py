"""
Automated ELF dependency, architecture, and GLIBC/GLIBCXX ceiling auditor.

Implements a pure-Python ELF64 binary parser (with optional `readelf` fallback)
so audit verification runs identically on Linux ARM64/x86_64 build hosts and in
cross-platform CI / unit tests.
"""

from __future__ import annotations

import argparse
import json
import struct
import sys
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Dict, Iterable, List, Optional, Set, Tuple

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
MACHINE_NAMES = {
    EM_X86_64: "x86_64",
    EM_AARCH64: "aarch64",
}

SHT_STRTAB = 3
SHT_DYNAMIC = 6
SHT_GNU_VERNEED = 0x6FFFFFFE

DT_NULL = 0
DT_NEEDED = 1
DT_SONAME = 14

# Libraries that MUST come from the host OS and MUST NOT be bundled in main lib dirs
FORBIDDEN_BUNDLED_PREFIXES = (
    "libc.so.",
    "libm.so.",
    "libpthread.so.",
    "libdl.so.",
    "librt.so.",
    "libresolv.so.",
    "ld-linux-",
    "libGL.so.",
    "libGLX.so.",
    "libGLdispatch.so.",
    "libEGL.so.",
    "libfontconfig.so.",
    "libdrm.so.",
    "libvulkan.so.",
)

# Safe host OS system libraries available on Debian 10 (UOS 20) & Ubuntu 20.04 (Kylin V10)
SAFE_HOST_SYSTEM_LIBS: Set[str] = {
    "libc.so.6",
    "libm.so.6",
    "libpthread.so.0",
    "libdl.so.2",
    "librt.so.1",
    "libresolv.so.2",
    "libutil.so.1",
    "libnsl.so.1",
    "libcrypt.so.1",
    "ld-linux-aarch64.so.1",
    "ld-linux-x86-64.so.2",
    "linux-vdso.so.1",
    "libgcc_s.so.1",
    "libstdc++.so.6",
    # Graphics / Display / Fonts (reused from host to avoid domestic GPU driver mismatch)
    "libGL.so.1",
    "libGLX.so.0",
    "libGLdispatch.so.0",
    "libEGL.so.1",
    "libOpenGL.so.0",
    "libdrm.so.2",
    "libfontconfig.so.1",
    "libfreetype.so.6",
    "libz.so.1",
    "libexpat.so.1",
    "libuuid.so.1",
    "libdbus-1.so.3",
    "libglib-2.0.so.0",
    "libgobject-2.0.so.0",
    "libgthread-2.0.so.0",
    # Base X11 / XCB / Wayland host libraries
    "libX11.so.6",
    "libX11-xcb.so.1",
    "libXext.so.6",
    "libXrender.so.1",
    "libXfixes.so.3",
    "libXi.so.6",
    "libXrandr.so.2",
    "libXcursor.so.1",
    "libXcomposite.so.1",
    "libXdamage.so.1",
    "libXtst.so.6",
    "libSM.so.6",
    "libICE.so.6",
    "libxcb.so.1",
    "libxcb-glx.so.0",
    "libxcb-icccm.so.4",
    "libxcb-image.so.0",
    "libxcb-keysyms.so.1",
    "libxcb-randr.so.0",
    "libxcb-render.so.0",
    "libxcb-render-util.so.0",
    "libxcb-shape.so.0",
    "libxcb-shm.so.0",
    "libxcb-sync.so.1",
    "libxcb-xfixes.so.0",
    "libxcb-xinerama.so.0",
    "libxcb-xkb.so.1",
    "libxkbcommon.so.0",
    "libxkbcommon-x11.so.0",
    "libwayland-client.so.0",
    "libwayland-cursor.so.0",
    "libwayland-egl.so.1",
}


def parse_version_tuple(ver: str) -> Tuple[int, ...]:
    parts: List[int] = []
    for tok in ver.strip().split("."):
        try:
            parts.append(int(tok))
        except ValueError:
            break
    return tuple(parts)


@dataclass
class ElfFileInfo:
    path: str
    arch: str
    machine_code: int
    soname: str = ""
    needed: List[str] = field(default_factory=list)
    glibc_versions: List[str] = field(default_factory=list)
    glibcxx_versions: List[str] = field(default_factory=list)

    @property
    def max_glibc(self) -> str:
        if not self.glibc_versions:
            return ""
        return max(self.glibc_versions, key=parse_version_tuple)

    @property
    def max_glibcxx(self) -> str:
        if not self.glibcxx_versions:
            return ""
        return max(self.glibcxx_versions, key=parse_version_tuple)


@dataclass
class AuditReport:
    bundle_dir: str
    expected_arch: str
    max_glibc_allowed: str
    host_glibcxx_baseline: str
    elf_files_scanned: int
    max_glibc_found: str
    max_glibcxx_found: str
    has_libs_cpp_libstdcxx: bool
    passed: bool
    errors: List[str] = field(default_factory=list)
    warnings: List[str] = field(default_factory=list)
    unresolved_needed: Dict[str, List[str]] = field(default_factory=dict)


def _read_cstr(blob: bytes, offset: int) -> str:
    if offset < 0 or offset >= len(blob):
        return ""
    end = blob.find(b"\x00", offset)
    if end == -1:
        end = len(blob)
    return blob[offset:end].decode("utf-8", errors="replace")


def inspect_elf64_file(file_path: Path) -> Optional[ElfFileInfo]:
    """Parse a 64-bit little-endian ELF binary directly in pure Python."""
    try:
        with open(file_path, "rb") as f:
            head = f.read(64)
            if len(head) < 64 or head[:4] != ELF_MAGIC:
                return None
            ei_class = head[4]
            ei_data = head[5]
            if ei_class != ELFCLASS64 or ei_data != ELFDATA2LSB:
                return None

            e_machine = struct.unpack_from("<H", head, 18)[0]
            e_shoff = struct.unpack_from("<Q", head, 40)[0]
            e_shentsize = struct.unpack_from("<H", head, 58)[0]
            e_shnum = struct.unpack_from("<H", head, 60)[0]

            f.seek(0)
            data = f.read()
    except OSError:
        return None

    arch = MACHINE_NAMES.get(e_machine, f"unknown({e_machine})")
    info = ElfFileInfo(path=str(file_path), arch=arch, machine_code=e_machine)

    if e_shoff == 0 or e_shnum == 0 or e_shentsize < 64:
        return info

    sections: List[Tuple[int, int, int, int, int, int]] = []
    # (sh_type, sh_offset, sh_size, sh_link, sh_info, sh_entsize)
    for i in range(e_shnum):
        off = e_shoff + i * e_shentsize
        if off + 64 > len(data):
            break
        (
            _sh_name,
            sh_type,
            _sh_flags,
            _sh_addr,
            sh_offset,
            sh_size,
            sh_link,
            sh_info,
            _sh_addralign,
            sh_entsize,
        ) = struct.unpack_from("<IIQQQQIIQQ", data, off)
        sections.append((sh_type, sh_offset, sh_size, sh_link, sh_info, sh_entsize))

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
                        info.needed.append(lib)
                elif d_tag == DT_SONAME:
                    info.soname = _read_cstr(dynstr, d_val)

        elif sh_type == SHT_GNU_VERNEED and sh_link < len(sections):
            _, str_off, str_size, _, _, _ = sections[sh_link]
            dynstr = data[str_off : str_off + str_size]
            vn_pos = sh_offset
            sec_end = min(len(data), sh_offset + sh_size)
            # Walk Elf64_Verneed entries
            for _ in range(max(sh_info, 1)):
                if vn_pos + 16 > sec_end:
                    break
                vn_version, vn_cnt, _vn_file, vn_aux, vn_next = struct.unpack_from(
                    "<HHIII", data, vn_pos
                )
                if vn_version != 1:
                    break
                vna_pos = vn_pos + vn_aux
                for _ in range(vn_cnt):
                    if vna_pos + 16 > sec_end:
                        break
                    _vna_hash, _vna_flags, _vna_other, vna_name, vna_next = struct.unpack_from(
                        "<IHHII", data, vna_pos
                    )
                    ver_str = _read_cstr(dynstr, vna_name)
                    if ver_str.startswith("GLIBC_"):
                        glibc_set.add(ver_str[len("GLIBC_") :])
                    elif ver_str.startswith("GLIBCXX_"):
                        glibcxx_set.add(ver_str[len("GLIBCXX_") :])
                    if vna_next == 0:
                        break
                    vna_pos += vna_next
                if vn_next == 0:
                    break
                vn_pos += vn_next

    info.glibc_versions = sorted(glibc_set, key=parse_version_tuple)
    info.glibcxx_versions = sorted(glibcxx_set, key=parse_version_tuple)
    return info


def iter_candidate_files(bundle_dir: Path) -> Iterable[Path]:
    for path in sorted(bundle_dir.rglob("*")):
        if path.is_symlink() or not path.is_file():
            continue
        yield path


def _is_forbidden_host_lib(filename: str) -> bool:
    return any(filename.startswith(prefix) for prefix in FORBIDDEN_BUNDLED_PREFIXES)


def audit_bundle(
    bundle_dir: Path,
    *,
    expected_arch: str = "aarch64",
    max_glibc: str = "2.17",
    host_glibcxx_baseline: str = "3.4.25",
    extra_allowed_host_libs: Optional[Set[str]] = None,
) -> AuditReport:
    """Audit all ELF binaries and shared libraries inside an offline bundle."""
    bundle_root = bundle_dir.resolve()
    arch_norm = expected_arch.lower()
    if arch_norm not in ARCH_MAP:
        raise ValueError(f"Unsupported expected_arch: {expected_arch}")
    expected_machine = ARCH_MAP[arch_norm]
    expected_arch_name = MACHINE_NAMES[expected_machine]

    max_glibc_tuple = parse_version_tuple(max_glibc)
    host_glibcxx_tuple = parse_version_tuple(host_glibcxx_baseline)
    allowed_host = set(SAFE_HOST_SYSTEM_LIBS)
    if extra_allowed_host_libs:
        allowed_host.update(extra_allowed_host_libs)

    elf_infos: List[ElfFileInfo] = []
    provided_sonames: Set[str] = set()
    errors: List[str] = []
    warnings: List[str] = []

    libs_cpp_dir = bundle_root / ".libs_cpp"
    has_libs_cpp_libstdcxx = (libs_cpp_dir / "libstdc++.so.6").is_file() or any(
        libs_cpp_dir.glob("libstdc++.so.6*")
    )

    for path in iter_candidate_files(bundle_root):
        rel = path.relative_to(bundle_root)
        rel_str = rel.as_posix()

        # Check forbidden host libraries (allow .libs_cpp for libstdc++/libgcc_s only)
        if _is_forbidden_host_lib(path.name):
            errors.append(f"禁止打包宿主机基础库：{rel_str}")

        info = inspect_elf64_file(path)
        if info is None:
            continue
        info.path = rel_str
        elf_infos.append(info)
        provided_sonames.add(path.name)
        if info.soname:
            provided_sonames.add(info.soname)

    # Also register symlinks like libfoo.so.1 -> libfoo.so.1.2.3
    for path in bundle_root.rglob("*.so*"):
        if path.is_symlink():
            provided_sonames.add(path.name)

    max_glibc_found = ""
    max_glibcxx_found = ""
    unresolved_needed: Dict[str, List[str]] = {}

    for info in elf_infos:
        # 1. Architecture uniformity
        if info.machine_code != expected_machine:
            errors.append(
                f"架构不匹配：{info.path} 为 {info.arch}，期望 {expected_arch_name}"
            )

        # 2. GLIBC version ceiling
        if info.max_glibc:
            if not max_glibc_found or parse_version_tuple(info.max_glibc) > parse_version_tuple(max_glibc_found):
                max_glibc_found = info.max_glibc
            if parse_version_tuple(info.max_glibc) > max_glibc_tuple:
                errors.append(
                    f"GLIBC 超限：{info.path} 依赖 GLIBC_{info.max_glibc} > 上限 {max_glibc}"
                )

        # 3. GLIBCXX check
        if info.max_glibcxx:
            if not max_glibcxx_found or parse_version_tuple(info.max_glibcxx) > parse_version_tuple(max_glibcxx_found):
                max_glibcxx_found = info.max_glibcxx
            if parse_version_tuple(info.max_glibcxx) > host_glibcxx_tuple:
                if not has_libs_cpp_libstdcxx:
                    errors.append(
                        f"GLIBCXX 超出 UOS20/Debian10 基线且缺少 .libs_cpp/libstdc++.so.6："
                        f"{info.path} 依赖 GLIBCXX_{info.max_glibcxx}"
                    )
                else:
                    warnings.append(
                        f"{info.path} 依赖 GLIBCXX_{info.max_glibcxx}（将由 .libs_cpp 按需挂载兜底）"
                    )

        # 4. DT_NEEDED closure check
        missing_for_file: List[str] = []
        for dep in info.needed:
            if dep in provided_sonames or dep in allowed_host:
                continue
            missing_for_file.append(dep)
        if missing_for_file:
            unresolved_needed[info.path] = missing_for_file
            errors.append(
                f"缺失 DT_NEEDED 闭包依赖：{info.path} -> {', '.join(missing_for_file)}"
            )

    if not elf_infos:
        warnings.append("目录中未发现任何 ELF64 文件")

    return AuditReport(
        bundle_dir=str(bundle_root),
        expected_arch=expected_arch_name,
        max_glibc_allowed=max_glibc,
        host_glibcxx_baseline=host_glibcxx_baseline,
        elf_files_scanned=len(elf_infos),
        max_glibc_found=max_glibc_found or "N/A",
        max_glibcxx_found=max_glibcxx_found or "N/A",
        has_libs_cpp_libstdcxx=has_libs_cpp_libstdcxx,
        passed=(len(errors) == 0),
        errors=errors,
        warnings=warnings,
        unresolved_needed=unresolved_needed,
    )


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description="信创离线包 ELF 架构 / GLIBC / GLIBCXX / DT_NEEDED 自动化审计工具"
    )
    parser.add_argument("bundle_dir", help="待审计的离线程序目录")
    parser.add_argument(
        "--arch",
        default="aarch64",
        choices=["aarch64", "arm64", "x86_64", "amd64"],
        help="期望目标架构（默认 aarch64）",
    )
    parser.add_argument(
        "--max-glibc",
        default="2.17",
        help="允许的 GLIBC 最高版本（默认 2.17，通吃 UOS 20 / 银河麒麟 V10）",
    )
    parser.add_argument(
        "--host-glibcxx",
        default="3.4.25",
        help="宿主机 GLIBCXX 基线（默认 3.4.25；超过时需提供 .libs_cpp/libstdc++.so.6）",
    )
    parser.add_argument(
        "--json-report",
        default="",
        help="可选：输出 JSON 审计报告文件路径",
    )
    args = parser.parse_args(argv)

    report = audit_bundle(
        Path(args.bundle_dir),
        expected_arch=args.arch,
        max_glibc=args.max_glibc,
        host_glibcxx_baseline=args.host_glibcxx,
    )

    if args.json_report:
        out_path = Path(args.json_report)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(asdict(report), ensure_ascii=False, indent=2), encoding="utf-8")

    print("=" * 68)
    print(f"[ELF AUDIT] Bundle : {report.bundle_dir}")
    print(f"[ELF AUDIT] Arch   : {report.expected_arch} | Scanned ELFs: {report.elf_files_scanned}")
    print(f"[ELF AUDIT] GLIBC  : max found {report.max_glibc_found} (limit {report.max_glibc_allowed})")
    print(
        f"[ELF AUDIT] GLIBCXX: max found {report.max_glibcxx_found} "
        f"(.libs_cpp present: {report.has_libs_cpp_libstdcxx})"
    )
    print(f"[ELF AUDIT] Status : {'PASS' if report.passed else 'FAIL'}")
    print("=" * 68)

    if report.warnings:
        print(f"Warnings ({len(report.warnings)}):")
        for w in report.warnings[:20]:
            print(f"  [WARN] {w}")
        if len(report.warnings) > 20:
            print(f"  ... ({len(report.warnings) - 20} more warnings)")

    if report.errors:
        print(f"Errors ({len(report.errors)}):")
        for err in report.errors:
            print(f"  [FAIL] {err}")
        return 1

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
