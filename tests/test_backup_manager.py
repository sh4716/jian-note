"""Tests for ZIP backup export, restore, Zip Slip protection, and rollback."""

from __future__ import annotations

import zipfile
from pathlib import Path

import pytest

from core.backup_manager import export_backup, import_backup
from core.clipboard_manager import ClipboardManager, ClipboardPayload
from core.database import Database


def test_export_and_import_backup_roundtrip(tmp_path: Path) -> None:
    src_db = Database(tmp_path / "src_data")
    src_mgr = ClipboardManager(src_db)
    try:
        src_mgr.ingest_payload(ClipboardPayload("text", text="公文备份测试内容"))
        src_mgr.ingest_payload(
            ClipboardPayload("image", image_bytes=b"\x89PNG\r\n\x1a\nimgdata", image_width=10, image_height=10)
        )
        src_db.create_note(title="重要备忘", content="离线备份不可丢", note_type="text")
        src_db.create_snippet(title="测试短语", content="批准执行", group_name="测试组")

        backup_zip = tmp_path / "out" / "backup.zip"
        exp_summary = export_backup(src_db, backup_zip)
        assert backup_zip.is_file()
        assert exp_summary.clipboard_count == 2
        assert exp_summary.image_files == 1
    finally:
        src_db.close()

    dst_db = Database(tmp_path / "dst_data")
    try:
        imp_summary = import_backup(dst_db, backup_zip)
        assert imp_summary.clipboard_count == 2
        assert imp_summary.image_files == 1

        texts = [it.text_content for it in dst_db.list_clipboard_items()]
        assert "公文备份测试内容" in texts
        assert any(n.title == "重要备忘" for n in dst_db.list_notes())
        assert any(s.title == "测试短语" for s in dst_db.list_snippets())
        assert len(list(dst_db.images_dir.glob("*.png"))) == 1
    finally:
        dst_db.close()


def test_import_rejects_zip_slip_and_corrupt_db(tmp_path: Path) -> None:
    db = Database(tmp_path / "safe_data")
    try:
        db.create_note(title="保留便签", content="不能损坏")

        # Zip Slip attempt
        evil_zip = tmp_path / "evil.zip"
        with zipfile.ZipFile(evil_zip, "w") as zf:
            zf.writestr("../../escaped.txt", "bad")
        with pytest.raises(ValueError, match="非法压缩包路径"):
            import_backup(db, evil_zip)

        # Corrupt SQLite inside zip
        bad_db_zip = tmp_path / "bad_db.zip"
        with zipfile.ZipFile(bad_db_zip, "w") as zf:
            zf.writestr("xinchuang_note.db", b"not a sqlite file")
        with pytest.raises(ValueError):
            import_backup(db, bad_db_zip)

        # Existing data must remain intact
        assert any(n.title == "保留便签" for n in db.list_notes())
    finally:
        db.close()
