"""Tests for SQLite database schema, CRUD, retention pruning, and data relocation."""

from __future__ import annotations

from pathlib import Path

from core.database import Database


def test_schema_tables_and_columns(tmp_path: Path) -> None:
    db = Database(tmp_path / "data")
    try:
        tables = {
            r[0]
            for r in db.conn.execute(
                "SELECT name FROM sqlite_master WHERE type='table'"
            ).fetchall()
        }
        assert {"clipboard_items", "notes", "snippets", "settings"}.issubset(tables)

        clip_cols = {
            r[1] for r in db.conn.execute("PRAGMA table_info(clipboard_items)").fetchall()
        }
        assert clip_cols == {
            "id",
            "content_type",
            "text_content",
            "image_path",
            "content_hash",
            "is_pinned",
            "created_at",
            "updated_at",
        }
        # Fresh DB should seed starter notes & snippets once
        assert len(db.list_notes()) >= 2
        assert len(db.list_snippets()) >= 4
    finally:
        db.close()


def test_clipboard_dedup_and_pruning_protects_pinned(tmp_path: Path) -> None:
    db = Database(tmp_path / "data")
    try:
        a = db.upsert_clipboard_item("text", "hash_a", text_content="Alpha", timestamp_ms=1000)
        b = db.upsert_clipboard_item("text", "hash_b", text_content="Beta", timestamp_ms=2000)
        c = db.upsert_clipboard_item("text", "hash_c", text_content="Gamma", timestamp_ms=3000)
        assert a.id != b.id != c.id

        # Duplicate hash bumps updated_at and does not create new row
        a2 = db.upsert_clipboard_item("text", "hash_a", text_content="Alpha", timestamp_ms=4000)
        assert a2.id == a.id
        assert a2.updated_at == 4000
        assert db.count_clipboard_items() == 3

        # Pin oldest item (Beta), prune to max_items=1 unpinned -> Beta must survive!
        db.set_clipboard_pinned(b.id, True)
        db.prune_clipboard_items(max_items=1, expire_days=0, now_timestamp_ms=5000)
        remaining = db.list_clipboard_items()
        ids = {it.id for it in remaining}
        assert b.id in ids  # pinned survived
        assert a.id in ids  # newest unpinned survived
        assert c.id not in ids  # older unpinned pruned

        # Expiry test: 10 days later, pinned still survives, unpinned expires
        db.prune_clipboard_items(
            max_items=500,
            expire_days=7,
            now_timestamp_ms=4000 + 10 * 86_400_000,
        )
        remaining2 = db.list_clipboard_items()
        assert [it.id for it in remaining2] == [b.id]
    finally:
        db.close()


def test_notes_and_snippets_crud_and_relocate(tmp_path: Path) -> None:
    src_dir = tmp_path / "data_old"
    dst_dir = tmp_path / "data_new"
    db = Database(src_dir)
    try:
        note = db.create_note(title="会议纪要", content="讨论信创适配方案", note_type="text")
        updated = db.update_note(note.id, content="已确定方案", is_pinned=True)
        assert updated is not None and updated.is_pinned and updated.content == "已确定方案"

        snip = db.create_snippet(
            title="统一社会信用代码",
            content="91110000100000000X",
            group_name="单位信息",
        )
        found = db.list_snippets(search="单位信息 信用代码")
        assert any(s.id == snip.id for s in found)

        # Put a fake image file and relocate data dir
        (db.images_dir / "sample.png").write_bytes(b"\x89PNG\r\n\x1a\nfake")
        db.relocate(dst_dir, persist_bootstrap=False)
        assert db.data_dir == dst_dir.resolve()
        assert (dst_dir / "images" / "sample.png").is_file()
        assert db.get_note(note.id) is not None
        assert db.get_snippet(snip.id) is not None
    finally:
        db.close()
