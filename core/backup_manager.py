"""One-click ZIP backup export and validated restore for SQLite + images."""

from __future__ import annotations

import json
import shutil
import sqlite3
import tempfile
import zipfile
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path

from core.app_info import APP_NAME, APP_VERSION, DB_FILENAME, IMAGES_DIRNAME
from core.database import Database

REQUIRED_TABLES = {"clipboard_items", "notes", "snippets", "settings"}
MANIFEST_FILENAME = "manifest.json"


@dataclass
class BackupSummary:
    zip_path: Path
    clipboard_count: int
    notes_count: int
    snippets_count: int
    image_files: int


def export_backup(db: Database, target_zip: str | Path) -> BackupSummary:
    """Safely snapshot SQLite DB (WAL-safe) and images/ directory into a .zip file."""
    zip_path = Path(target_zip).expanduser().resolve()
    zip_path.parent.mkdir(parents=True, exist_ok=True)

    counts = db.get_counts()
    image_count = 0

    with tempfile.TemporaryDirectory(prefix="xc_backup_export_") as tmp:
        tmp_dir = Path(tmp)
        snapshot_db = tmp_dir / DB_FILENAME

        # Online backup guarantees consistency even in WAL mode
        with db._lock:
            dst_conn = sqlite3.connect(str(snapshot_db))
            try:
                db.conn.backup(dst_conn)
            finally:
                dst_conn.close()

        manifest = {
            "app": APP_NAME,
            "version": APP_VERSION,
            "exported_at": datetime.now(timezone.utc).isoformat(),
            "counts": counts,
        }

        with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            zf.writestr(MANIFEST_FILENAME, json.dumps(manifest, ensure_ascii=False, indent=2))
            zf.write(snapshot_db, arcname=DB_FILENAME)

            if db.images_dir.exists():
                for img_file in sorted(db.images_dir.iterdir()):
                    if img_file.is_file():
                        zf.write(img_file, arcname=f"{IMAGES_DIRNAME}/{img_file.name}")
                        image_count += 1

    return BackupSummary(
        zip_path=zip_path,
        clipboard_count=counts["clipboard_items"],
        notes_count=counts["notes"],
        snippets_count=counts["snippets"],
        image_files=image_count,
    )


def _validate_sqlite_file(db_file: Path) -> dict[str, int]:
    """Verify the extracted file is a valid SQLite DB with all required tables."""
    conn = sqlite3.connect(str(db_file))
    try:
        rows = conn.execute(
            "SELECT name FROM sqlite_master WHERE type='table'"
        ).fetchall()
        tables = {str(r[0]) for r in rows}
        missing = REQUIRED_TABLES - tables
        if missing:
            raise ValueError(f"备份数据库缺少必要数据表：{', '.join(sorted(missing))}")
        return {
            "clipboard_items": int(
                conn.execute("SELECT COUNT(*) FROM clipboard_items").fetchone()[0]
            ),
            "notes": int(conn.execute("SELECT COUNT(*) FROM notes").fetchone()[0]),
            "snippets": int(conn.execute("SELECT COUNT(*) FROM snippets").fetchone()[0]),
        }
    except sqlite3.DatabaseError as exc:
        raise ValueError(f"备份中的数据库文件已损坏或格式无效：{exc}") from exc
    finally:
        conn.close()


def _safe_extract_zip(zf: zipfile.ZipFile, dest_dir: Path) -> None:
    """Extract archive safely, blocking Zip Slip path traversal."""
    dest_resolved = dest_dir.resolve()
    for member in zf.infolist():
        if member.is_dir():
            continue
        target_path = (dest_resolved / member.filename).resolve()
        try:
            target_path.relative_to(dest_resolved)
        except ValueError as exc:
            raise ValueError(f"检测到非法压缩包路径：{member.filename}") from exc
        target_path.parent.mkdir(parents=True, exist_ok=True)
        with zf.open(member, "r") as src, open(target_path, "wb") as dst:
            shutil.copyfileobj(src, dst)


def import_backup(db: Database, source_zip: str | Path) -> BackupSummary:
    """Validate and restore backup archive atomically with rollback on failure."""
    zip_path = Path(source_zip).expanduser().resolve()
    if not zip_path.is_file():
        raise FileNotFoundError(f"备份文件不存在：{zip_path}")

    with tempfile.TemporaryDirectory(prefix="xc_backup_import_") as tmp:
        tmp_dir = Path(tmp)
        extract_dir = tmp_dir / "extracted"
        rollback_dir = tmp_dir / "rollback"
        extract_dir.mkdir(parents=True, exist_ok=True)
        rollback_dir.mkdir(parents=True, exist_ok=True)

        try:
            with zipfile.ZipFile(zip_path, "r") as zf:
                _safe_extract_zip(zf, extract_dir)
        except zipfile.BadZipFile as exc:
            raise ValueError("所选文件不是有效的 ZIP 备份包") from exc

        extracted_db = extract_dir / DB_FILENAME
        if not extracted_db.is_file():
            raise ValueError(f"备份包中未找到数据库文件 {DB_FILENAME}")

        counts = _validate_sqlite_file(extracted_db)
        extracted_images = extract_dir / IMAGES_DIRNAME
        image_count = (
            sum(1 for f in extracted_images.iterdir() if f.is_file())
            if extracted_images.exists()
            else 0
        )

        with db._lock:
            db.close()
            try:
                # Snapshot existing data for rollback
                for suffix in ("", "-wal", "-shm"):
                    existing = db.data_dir / f"{DB_FILENAME}{suffix}"
                    if existing.exists():
                        shutil.copy2(existing, rollback_dir / existing.name)
                if db.images_dir.exists():
                    shutil.copytree(db.images_dir, rollback_dir / IMAGES_DIRNAME)

                # Clear stale WAL/SHM files before replacing DB
                for suffix in ("-wal", "-shm"):
                    stale = db.data_dir / f"{DB_FILENAME}{suffix}"
                    if stale.exists():
                        stale.unlink()

                shutil.copy2(extracted_db, db.db_path)

                if db.images_dir.exists():
                    shutil.rmtree(db.images_dir)
                db.images_dir.mkdir(parents=True, exist_ok=True)
                if extracted_images.exists():
                    for img in extracted_images.iterdir():
                        if img.is_file():
                            shutil.copy2(img, db.images_dir / img.name)

                db.open()
            except Exception:
                # Rollback
                try:
                    db.close()
                    for suffix in ("", "-wal", "-shm"):
                        cur_f = db.data_dir / f"{DB_FILENAME}{suffix}"
                        if cur_f.exists():
                            cur_f.unlink()
                        rb_f = rollback_dir / f"{DB_FILENAME}{suffix}"
                        if rb_f.exists():
                            shutil.copy2(rb_f, cur_f)
                    if db.images_dir.exists():
                        shutil.rmtree(db.images_dir)
                    rb_imgs = rollback_dir / IMAGES_DIRNAME
                    if rb_imgs.exists():
                        shutil.copytree(rb_imgs, db.images_dir)
                    else:
                        db.images_dir.mkdir(parents=True, exist_ok=True)
                    db.open()
                except Exception:
                    pass
                raise

    return BackupSummary(
        zip_path=zip_path,
        clipboard_count=counts["clipboard_items"],
        notes_count=counts["notes"],
        snippets_count=counts["snippets"],
        image_files=image_count,
    )
