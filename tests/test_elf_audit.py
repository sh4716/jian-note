"""Tests for pure-Python ELF64 dependency/GLIBC auditor and zero-dep .deb builder."""

from __future__ import annotations

import struct
import sys
import tarfile
from io import BytesIO
from pathlib import Path
from typing import List

_PACKAGING_DIR = str(Path(__file__).resolve().parent.parent / "packaging")
if _PACKAGING_DIR not in sys.path:
    sys.path.insert(0, _PACKAGING_DIR)

from audit_elf_bundle import (  # noqa: E402
    DT_NEEDED,
    DT_NULL,
    DT_SONAME,
    EM_AARCH64,
    EM_X86_64,
    SHT_DYNAMIC,
    SHT_GNU_VERNEED,
    SHT_STRTAB,
    audit_bundle,
    inspect_elf64_file,
)
from build_linux_bundle import build_zero_dep_deb, copy_application_files  # noqa: E402


def _build_synthetic_elf64(
    machine: int,
    *,
    soname: str = "",
    needed: List[str] | None = None,
    verneeds: List[str] | None = None,
) -> bytes:
    """Synthesize a minimal valid ELF64 little-endian shared object for testing."""
    needed = needed or []
    verneeds = verneeds or []

    # Build .dynstr table
    dynstr = bytearray(b"\x00")
    offsets = {}

    def add_str(s: str) -> int:
        if s not in offsets:
            offsets[s] = len(dynstr)
            dynstr.extend(s.encode("utf-8") + b"\x00")
        return offsets[s]

    if soname:
        add_str(soname)
    for lib in needed:
        add_str(lib)
    for v in verneeds:
        add_str(v)
    add_str("libc.so.6")

    # Build .dynamic section
    dyn_entries = bytearray()
    if soname:
        dyn_entries.extend(struct.pack("<qQ", DT_SONAME, offsets[soname]))
    for lib in needed:
        dyn_entries.extend(struct.pack("<qQ", DT_NEEDED, offsets[lib]))
    dyn_entries.extend(struct.pack("<qQ", DT_NULL, 0))

    # Build .gnu.version_r section (1 Verneed with len(verneeds) Vernaux)
    verneed_sec = bytearray()
    if verneeds:
        verneed_sec.extend(struct.pack("<HHIII", 1, len(verneeds), offsets["libc.so.6"], 16, 0))
        for idx, v in enumerate(verneeds):
            vna_next = 16 if idx + 1 < len(verneeds) else 0
            verneed_sec.extend(struct.pack("<IHHII", 0, 0, idx + 2, offsets[v], vna_next))

    # Layout: [ELF header 64B] [.dynstr] [.dynamic] [.gnu.version_r] [Section headers]
    dynstr_off = 64
    dynamic_off = dynstr_off + len(dynstr)
    verneed_off = dynamic_off + len(dyn_entries)
    shoff = verneed_off + len(verneed_sec)

    # 4 sections: NULL, .dynstr (idx 1), .dynamic (idx 2), .gnu.version_r (idx 3)
    shdrs = bytearray()
    shdrs.extend(b"\x00" * 64)  # SHT_NULL
    shdrs.extend(struct.pack("<IIQQQQIIQQ", 0, SHT_STRTAB, 0, 0, dynstr_off, len(dynstr), 0, 0, 1, 0))
    shdrs.extend(struct.pack("<IIQQQQIIQQ", 0, SHT_DYNAMIC, 0, 0, dynamic_off, len(dyn_entries), 1, 0, 8, 16))
    shdrs.extend(
        struct.pack(
            "<IIQQQQIIQQ",
            0,
            SHT_GNU_VERNEED,
            0,
            0,
            verneed_off,
            len(verneed_sec),
            1,
            1 if verneeds else 0,
            4,
            0,
        )
    )

    e_ident = b"\x7fELF" + bytes([2, 1, 1, 0]) + b"\x00" * 8
    ehdr = struct.pack(
        "<16sHHIQQQIHHHHHH",
        e_ident,
        3,  # ET_DYN
        machine,
        1,  # EV_CURRENT
        0,  # e_entry
        0,  # e_phoff
        shoff,
        0,  # e_flags
        64,  # e_ehsize
        0,  # e_phentsize
        0,  # e_phnum
        64,  # e_shentsize
        4,  # e_shnum
        0,  # e_shstrndx
    )
    return ehdr + bytes(dynstr) + bytes(dyn_entries) + bytes(verneed_sec) + bytes(shdrs)


def test_elf_auditor_passes_clean_arm64_bundle(tmp_path: Path) -> None:
    bundle = tmp_path / "bundle"
    (bundle / "python" / "lib").mkdir(parents=True)
    (bundle / ".libs_cpp").mkdir(parents=True)

    # Bundled Qt-like lib depending on libc (host), libstdc++ (.libs_cpp), and internal helper
    helper_bytes = _build_synthetic_elf64(
        EM_AARCH64,
        soname="libinternal.so.1",
        needed=["libc.so.6"],
        verneeds=["GLIBC_2.17"],
    )
    main_bytes = _build_synthetic_elf64(
        EM_AARCH64,
        soname="libQt6Widgets.so.6",
        needed=["libc.so.6", "libstdc++.so.6", "libinternal.so.1"],
        verneeds=["GLIBC_2.17", "GLIBCXX_3.4.30"],
    )
    libstdcxx_bytes = _build_synthetic_elf64(
        EM_AARCH64,
        soname="libstdc++.so.6",
        needed=["libc.so.6", "libm.so.6"],
        verneeds=["GLIBC_2.17"],
    )
    (bundle / "python" / "lib" / "libinternal.so.1").write_bytes(helper_bytes)
    (bundle / "python" / "lib" / "libQt6Widgets.so.6").write_bytes(main_bytes)
    (bundle / ".libs_cpp" / "libstdc++.so.6").write_bytes(libstdcxx_bytes)

    parsed = inspect_elf64_file(bundle / "python" / "lib" / "libQt6Widgets.so.6")
    assert parsed is not None
    assert parsed.arch == "aarch64"
    assert parsed.max_glibc == "2.17"
    assert parsed.max_glibcxx == "3.4.30"

    report = audit_bundle(bundle, expected_arch="aarch64", max_glibc="2.17")
    assert report.passed is True
    assert report.elf_files_scanned == 3
    assert report.has_libs_cpp_libstdcxx is True


def test_elf_auditor_catches_glibc_arch_forbidden_and_missing_closure(tmp_path: Path) -> None:
    bundle = tmp_path / "bad_bundle"
    (bundle / "python" / "lib").mkdir(parents=True)

    # 1. Wrong arch (x86_64) + GLIBC_2.34 + missing dep + high GLIBCXX without .libs_cpp
    bad_so = _build_synthetic_elf64(
        EM_X86_64,
        soname="libbad.so.1",
        needed=["libc.so.6", "libnonexistent_foo.so.9"],
        verneeds=["GLIBC_2.34", "GLIBCXX_3.4.30"],
    )
    (bundle / "python" / "lib" / "libbad.so.1").write_bytes(bad_so)

    # 2. Forbidden host lib bundled accidentally
    (bundle / "python" / "lib" / "libGL.so.1").write_bytes(
        _build_synthetic_elf64(EM_AARCH64, soname="libGL.so.1", verneeds=["GLIBC_2.17"])
    )

    report = audit_bundle(bundle, expected_arch="aarch64", max_glibc="2.17")
    assert report.passed is False
    joined = "\n".join(report.errors)
    assert "架构不匹配" in joined
    assert "GLIBC 超限" in joined
    assert "GLIBCXX 超出" in joined
    assert "缺失 DT_NEEDED" in joined
    assert "禁止打包宿主机基础库" in joined


def test_build_zero_dep_deb_structure(tmp_path: Path) -> None:
    bundle = tmp_path / "mini_bundle"
    bundle.mkdir()
    copy_application_files(bundle)
    deb_path = tmp_path / "xinchuang-note_1.0.0_arm64.deb"
    build_zero_dep_deb(bundle, deb_path, "aarch64")

    raw = deb_path.read_bytes()
    assert raw.startswith(b"!<arch>\n")
    assert b"debian-binary" in raw
    assert b"control.tar.gz" in raw
    assert b"data.tar.gz" in raw

    # Verify launch.sh has LF line endings (no CRLF)
    launch_bytes = (bundle / "launch.sh").read_bytes()
    assert b"\r\n" not in launch_bytes

    # Inspect embedded data.tar.gz for /opt/xinchuang-note/launch.sh and .desktop
    idx = raw.index(b"data.tar.gz")
    size = int(raw[idx + 48 : idx + 58].decode("ascii").strip())
    data_start = idx + 60
    with tarfile.open(fileobj=BytesIO(raw[data_start : data_start + size]), mode="r:gz") as tf:
        names = tf.getnames()
        assert "./opt/xinchuang-note/launch.sh" in names
        assert "./usr/local/bin/xinchuang-note" in names
        assert "./usr/share/applications/xinchuang-note.desktop" in names
