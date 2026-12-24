"""
Windows x64 Portable Green ZIP Builder.

Assembles a portable directory containing embedded/venv Python 3.11 + PySide6-Essentials
(trimmed of QML/Quick/WebEngine bloat) + silent VBS launcher + BAT launcher, zipped for
extract-and-run deployment with zero system installation required.
"""

from __future__ import annotations

import argparse
import shutil
import sys
import zipfile
from pathlib import Path
from typing import List, Optional

SCRIPT_DIR = Path(__file__).resolve().parent
PROJECT_ROOT = SCRIPT_DIR.parent
sys.path.insert(0, str(PROJECT_ROOT))

from core.app_info import APP_DISPLAY_NAME, APP_NAME, APP_VERSION

WINDOWS_STRIP_QT_DLL_PREFIXES = (
    "Qt6Quick",
    "Qt6Qml",
    "Qt6WebEngine",
    "Qt6Multimedia",
    "Qt6Pdf",
    "Qt6Sql",
    "Qt6Test",
    "Qt6OpenGL",
    "Qt6Designer",
    "Qt6Help",
    "opengl32sw",  # keep only if --keep-software-gl is passed
)


def build_windows_portable(
    output_dir: Path,
    python_source: Path,
    *,
    keep_software_gl: bool = True,
) -> Path:
    stage_dir = output_dir / f"{APP_NAME}-{APP_VERSION}-win64"
    if stage_dir.exists():
        shutil.rmtree(stage_dir)
    stage_dir.mkdir(parents=True, exist_ok=True)

    app_dir = stage_dir / "app"
    app_dir.mkdir(parents=True, exist_ok=True)
    shutil.copy2(PROJECT_ROOT / "main.py", app_dir / "main.py")
    for pkg in ("core", "platform_adapter", "ui"):
        shutil.copytree(
            PROJECT_ROOT / pkg,
            app_dir / pkg,
            ignore=shutil.ignore_patterns("__pycache__", "*.pyc", "*.pyo"),
        )

    runtime_dir = stage_dir / "runtime"
    shutil.copytree(
        python_source,
        runtime_dir,
        ignore=shutil.ignore_patterns("__pycache__", "*.pyc", "pytest*", "_pytest*", "pip*", "wheel*"),
    )

    # Trim heavy unused Qt DLLs/QML files
    strip_prefixes = tuple(
        p for p in WINDOWS_STRIP_QT_DLL_PREFIXES if not (keep_software_gl and p == "opengl32sw")
    )
    for f in list(runtime_dir.rglob("*.dll")):
        if any(f.name.startswith(pref) for pref in strip_prefixes):
            f.unlink(missing_ok=True)
    for qml_dir in list(runtime_dir.rglob("qml")):
        if qml_dir.is_dir():
            shutil.rmtree(qml_dir, ignore_errors=True)

    # Silent launcher (no console window)
    vbs_launcher = (
        'Set WshShell = CreateObject("WScript.Shell")\n'
        'Set fso = CreateObject("Scripting.FileSystemObject")\n'
        'baseDir = fso.GetParentFolderName(WScript.ScriptFullName)\n'
        'pyw = baseDir & "\\runtime\\Scripts\\pythonw.exe"\n'
        'If Not fso.FileExists(pyw) Then pyw = baseDir & "\\runtime\\pythonw.exe"\n'
        'cmd = Chr(34) & pyw & Chr(34) & " " & Chr(34) & baseDir & "\\app\\main.py" & Chr(34)\n'
        'WshShell.Run cmd, 0, False\n'
    )
    (stage_dir / f"启动{APP_DISPLAY_NAME}.vbs").write_text(vbs_launcher, encoding="utf-8")

    bat_launcher = (
        "@echo off\r\n"
        "setlocal\r\n"
        'set "BASE=%~dp0"\r\n'
        'if exist "%BASE%runtime\\Scripts\\python.exe" (\r\n'
        '    "%BASE%runtime\\Scripts\\python.exe" "%BASE%app\\main.py" %*\r\n'
        ") else (\r\n"
        '    "%BASE%runtime\\python.exe" "%BASE%app\\main.py" %*\r\n'
        ")\r\n"
    )
    (stage_dir / "launch.bat").write_text(bat_launcher, encoding="utf-8")

    zip_path = output_dir / f"{APP_NAME}-{APP_VERSION}-win64-portable.zip"
    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for file_path in sorted(stage_dir.rglob("*")):
            if file_path.is_file():
                arcname = f"{APP_NAME}/{file_path.relative_to(stage_dir).as_posix()}"
                zf.write(file_path, arcname=arcname)
    return zip_path


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="构建 Windows x64 免安装绿色便携包 (.zip)")
    parser.add_argument("--output-dir", default=str(PROJECT_ROOT / "dist"))
    parser.add_argument(
        "--python-dir",
        default=str(PROJECT_ROOT / ".venv"),
        help="便携式 Python 目录（Python Embeddable 或已安装 PySide6 的虚拟环境）",
    )
    args = parser.parse_args(argv)

    zip_path = build_windows_portable(Path(args.output_dir).resolve(), Path(args.python_dir).resolve())
    print(f"[BUILD] Created Windows portable zip: {zip_path} ({zip_path.stat().st_size / 1048576:.1f} MB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
