"""Tests for ClipboardManager ingestion, dedup, pause, and orphaned image cleanup."""

from __future__ import annotations

from pathlib import Path

from core.clipboard_manager import ClipboardManager, ClipboardPayload
from core.database import Database


def test_clipboard_manager_text_image_file_and_cleanup(tmp_path: Path) -> None:
    db = Database(tmp_path / "data")
    mgr = ClipboardManager(db)
    try:
        # 1. Text ingestion + whitespace-only ignored
        assert mgr.ingest_payload(ClipboardPayload("text", text="   \n\t ")) is None
        t1 = mgr.ingest_payload(ClipboardPayload("text", text="关于加强信息安全的通知"), timestamp_ms=1000)
        assert t1 is not None
        t1_dup = mgr.ingest_payload(ClipboardPayload("text", text="关于加强信息安全的通知"), timestamp_ms=2000)
        assert t1_dup is not None and t1_dup.id == t1.id and t1_dup.updated_at == 2000

        # 2. Image ingestion writes PNG under images/ and deletes file on delete_item
        png_bytes = b"\x89PNG\r\n\x1a\n" + b"\x00" * 32
        img_item = mgr.ingest_payload(
            ClipboardPayload("image", image_bytes=png_bytes, image_width=800, image_height=600),
            timestamp_ms=3000,
        )
        assert img_item is not None
        assert img_item.image_path.startswith("images/")
        img_file = mgr.get_image_abs_path(img_item)
        assert img_file is not None and img_file.is_file()

        # 3. File paths ingestion
        file_item = mgr.ingest_payload(
            ClipboardPayload("file", file_paths=["/home/kylin/公文.ofd", "/home/kylin/附件.pdf"]),
            timestamp_ms=4000,
        )
        assert file_item is not None and file_item.content_type == "file"

        # 4. Pause mode skips captures
        mgr.set_paused(True)
        assert mgr.ingest_payload(ClipboardPayload("text", text="隐私密码123456")) is None
        mgr.set_paused(False)

        # 5. Suppress next hash prevents self-echo when copying back
        mgr.suppress_next_hash(t1.content_hash)
        assert mgr.ingest_payload(ClipboardPayload("text", text="关于加强信息安全的通知")) is None

        # 6. Deleting image removes file on disk
        mgr.delete_item(img_item.id)
        assert not img_file.exists()
    finally:
        db.close()
