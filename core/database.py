"""SQLite database management and CRUD layer for xinchuang-note."""

from __future__ import annotations

import shutil
import sqlite3
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Dict, List, Optional

from core.app_info import (
    DB_FILENAME,
    DEFAULT_SETTINGS,
    IMAGES_DIRNAME,
    save_configured_data_dir,
)


def now_ms() -> int:
    return int(time.time() * 1000)


@dataclass
class ClipboardItem:
    id: int
    content_type: str  # 'text' | 'image' | 'file'
    text_content: str
    image_path: str
    content_hash: str
    is_pinned: bool
    created_at: int
    updated_at: int


@dataclass
class NoteItem:
    id: int
    title: str
    content: str
    note_type: str  # 'text' | 'todo'
    theme_color: str
    is_pinned: bool
    remind_at: Optional[int]
    updated_at: int


@dataclass
class SnippetItem:
    id: int
    group_name: str
    title: str
    content: str
    sort_order: int
    updated_at: int


SCHEMA_SQL = """
-- 1. 剪贴板历史表
CREATE TABLE IF NOT EXISTS clipboard_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    content_type TEXT NOT NULL,       -- 'text' | 'image' | 'file'
    text_content TEXT,                -- 文本内容或文件路径列表(JSON)
    image_path TEXT,                  -- 图片相对路径
    content_hash TEXT UNIQUE NOT NULL,-- SHA256 用于去重
    is_pinned INTEGER DEFAULT 0,      -- 0: 普通, 1: 收藏置顶
    created_at INTEGER NOT NULL,      -- Unix 时间戳(毫秒)
    updated_at INTEGER NOT NULL       -- 重复复制时更新此字段实现置顶
);

CREATE INDEX IF NOT EXISTS idx_clipboard_updated
    ON clipboard_items(is_pinned DESC, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_clipboard_type
    ON clipboard_items(content_type, updated_at DESC);

-- 2. 便签与待办表
CREATE TABLE IF NOT EXISTS notes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT DEFAULT '',
    content TEXT DEFAULT '',
    note_type TEXT DEFAULT 'text',    -- 'text' | 'todo'
    theme_color TEXT DEFAULT '#FFF9C4',
    is_pinned INTEGER DEFAULT 0,
    remind_at INTEGER,                -- 离线提醒时间戳(可为空)
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_notes_updated
    ON notes(is_pinned DESC, updated_at DESC);

-- 3. 常用短语库表
CREATE TABLE IF NOT EXISTS snippets (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    group_name TEXT DEFAULT '默认分组',
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    sort_order INTEGER DEFAULT 0,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_snippets_group
    ON snippets(group_name, sort_order ASC, updated_at DESC);

-- 4. 应用配置表
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"""


class Database:
    """Thread-safe SQLite persistence manager."""

    def __init__(self, data_dir: str | Path) -> None:
        self._lock = threading.RLock()
        self.data_dir = Path(data_dir).expanduser().resolve()
        self.db_path = self.data_dir / DB_FILENAME
        self.images_dir = self.data_dir / IMAGES_DIRNAME
        self._conn: Optional[sqlite3.Connection] = None
        self.open()

    def open(self) -> None:
        with self._lock:
            self.data_dir.mkdir(parents=True, exist_ok=True)
            self.images_dir.mkdir(parents=True, exist_ok=True)
            self._conn = sqlite3.connect(
                str(self.db_path),
                check_same_thread=False,
                timeout=15.0,
            )
            self._conn.row_factory = sqlite3.Row
            self._conn.execute("PRAGMA journal_mode=WAL;")
            self._conn.execute("PRAGMA synchronous=NORMAL;")
            self._conn.execute("PRAGMA foreign_keys=ON;")
            self._conn.executescript(SCHEMA_SQL)
            self._conn.commit()
            self._ensure_default_settings()
            self._seed_initial_data()

    def close(self) -> None:
        with self._lock:
            if self._conn is not None:
                try:
                    self._conn.execute("PRAGMA wal_checkpoint(TRUNCATE);")
                except sqlite3.Error:
                    pass
                self._conn.close()
                self._conn = None

    @property
    def conn(self) -> sqlite3.Connection:
        if self._conn is None:
            self.open()
        assert self._conn is not None
        return self._conn

    def _ensure_default_settings(self) -> None:
        with self._lock:
            cur = self.conn.cursor()
            for key, value in DEFAULT_SETTINGS.items():
                cur.execute(
                    "INSERT OR IGNORE INTO settings (key, value) VALUES (?, ?)",
                    (key, value),
                )
            self.conn.commit()

    def _seed_initial_data(self) -> None:
        """Seed gentle starter notes and snippets once on fresh install."""
        with self._lock:
            if self.get_setting("seeded_defaults", "0") == "1":
                return
            ts = now_ms()
            cur = self.conn.cursor()
            note_count = cur.execute("SELECT COUNT(*) FROM notes").fetchone()[0]
            if note_count == 0:
                cur.execute(
                    """
                    INSERT INTO notes (title, content, note_type, theme_color, is_pinned, remind_at, updated_at)
                    VALUES (?, ?, ?, ?, ?, NULL, ?)
                    """,
                    (
                        "欢迎使用信创便签",
                        "1. 复制文本、图片或文件后自动记录到「剪贴板」历史。\n"
                        "2. 点击文本条目旁的「洗稿」按钮，一键清理 PDF/OFD 复制多余断行。\n"
                        "3. 点击便签右上角「拆出」，可将单条便签独立悬浮在桌面。\n"
                        "4. 纯离线运行，零联网，所有数据安全保存在本地。",
                        "text",
                        "#FFF9C4",
                        1,
                        ts,
                    ),
                )
                cur.execute(
                    """
                    INSERT INTO notes (title, content, note_type, theme_color, is_pinned, remind_at, updated_at)
                    VALUES (?, ?, ?, ?, ?, NULL, ?)
                    """,
                    (
                        "今日办公待办示例",
                        "- [ ] 整理会议纪要并发送相关科室\n"
                        "- [ ] 核对报销凭证与金额大写\n"
                        "- [x] 备份本地便签与短语数据",
                        "todo",
                        "#E8F5E9",
                        0,
                        ts - 1000,
                    ),
                )

            snippet_count = cur.execute("SELECT COUNT(*) FROM snippets").fetchone()[0]
            if snippet_count == 0:
                starter_snippets = [
                    ("审批意见", "拟同意", "拟同意，请按规定程序办理。", 1),
                    ("审批意见", "阅示呈报", "已阅，请分管领导审示。", 2),
                    ("公文落款", "特此通知", "特此通知。", 3),
                    ("公文落款", "请示结尾", "妥否，请批示。", 4),
                    (
                        "单位信息",
                        "单位开票信息模板",
                        "单位全称：请编辑填写\n统一社会信用代码：请编辑填写\n开户行及账号：请编辑填写",
                        5,
                    ),
                ]
                for idx, (group_name, title, content, sort_order) in enumerate(starter_snippets):
                    cur.execute(
                        """
                        INSERT INTO snippets (group_name, title, content, sort_order, updated_at)
                        VALUES (?, ?, ?, ?, ?)
                        """,
                        (group_name, title, content, sort_order, ts - idx * 100),
                    )
            cur.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('seeded_defaults', '1')"
            )
            self.conn.commit()

    # ------------------------------------------------------------------
    # Data directory relocation
    # ------------------------------------------------------------------
    def relocate(self, new_data_dir: str | Path, persist_bootstrap: bool = True) -> Path:
        """Move or switch active data directory safely."""
        target = Path(new_data_dir).expanduser().resolve()
        with self._lock:
            if target == self.data_dir:
                return self.data_dir
            target.mkdir(parents=True, exist_ok=True)
            target_db = target / DB_FILENAME
            target_images = target / IMAGES_DIRNAME

            self.close()
            try:
                if not target_db.exists() and self.db_path.exists():
                    shutil.copy2(self.db_path, target_db)
                    if self.images_dir.exists():
                        target_images.mkdir(parents=True, exist_ok=True)
                        for item in self.images_dir.iterdir():
                            if item.is_file():
                                dst = target_images / item.name
                                if not dst.exists():
                                    shutil.copy2(item, dst)
                self.data_dir = target
                self.db_path = target_db
                self.images_dir = target_images
                self.open()
                if persist_bootstrap:
                    save_configured_data_dir(target)
                return self.data_dir
            except Exception:
                self.open()
                raise

    # ------------------------------------------------------------------
    # Settings CRUD
    # ------------------------------------------------------------------
    def get_setting(self, key: str, default: str = "") -> str:
        with self._lock:
            row = self.conn.execute(
                "SELECT value FROM settings WHERE key = ?", (key,)
            ).fetchone()
            if row is None:
                return DEFAULT_SETTINGS.get(key, default)
            return str(row["value"])

    def get_int_setting(self, key: str, default: int = 0) -> int:
        raw = self.get_setting(key, str(default))
        try:
            return int(raw)
        except ValueError:
            return default

    def get_bool_setting(self, key: str, default: bool = False) -> bool:
        raw = self.get_setting(key, "1" if default else "0").strip().lower()
        return raw in ("1", "true", "yes", "on")

    def set_setting(self, key: str, value: object) -> None:
        with self._lock:
            if isinstance(value, bool):
                str_val = "1" if value else "0"
            else:
                str_val = str(value)
            self.conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
                (key, str_val),
            )
            self.conn.commit()

    def get_all_settings(self) -> Dict[str, str]:
        with self._lock:
            result = dict(DEFAULT_SETTINGS)
            for row in self.conn.execute("SELECT key, value FROM settings").fetchall():
                result[str(row["key"])] = str(row["value"])
            return result

    # ------------------------------------------------------------------
    # Clipboard items CRUD
    # ------------------------------------------------------------------
    @staticmethod
    def _row_to_clipboard(row: sqlite3.Row) -> ClipboardItem:
        return ClipboardItem(
            id=int(row["id"]),
            content_type=str(row["content_type"]),
            text_content=str(row["text_content"] or ""),
            image_path=str(row["image_path"] or ""),
            content_hash=str(row["content_hash"]),
            is_pinned=bool(row["is_pinned"]),
            created_at=int(row["created_at"]),
            updated_at=int(row["updated_at"]),
        )

    def upsert_clipboard_item(
        self,
        content_type: str,
        content_hash: str,
        text_content: str = "",
        image_path: str = "",
        timestamp_ms: Optional[int] = None,
    ) -> ClipboardItem:
        """Insert a new clipboard item or bump updated_at on duplicate content_hash."""
        ts = timestamp_ms if timestamp_ms is not None else now_ms()
        with self._lock:
            existing = self.conn.execute(
                "SELECT * FROM clipboard_items WHERE content_hash = ?",
                (content_hash,),
            ).fetchone()
            if existing is not None:
                self.conn.execute(
                    "UPDATE clipboard_items SET updated_at = ? WHERE id = ?",
                    (ts, existing["id"]),
                )
                self.conn.commit()
                row = self.conn.execute(
                    "SELECT * FROM clipboard_items WHERE id = ?", (existing["id"],)
                ).fetchone()
                return self._row_to_clipboard(row)

            cur = self.conn.execute(
                """
                INSERT INTO clipboard_items
                    (content_type, text_content, image_path, content_hash, is_pinned, created_at, updated_at)
                VALUES (?, ?, ?, ?, 0, ?, ?)
                """,
                (content_type, text_content, image_path, content_hash, ts, ts),
            )
            self.conn.commit()
            row = self.conn.execute(
                "SELECT * FROM clipboard_items WHERE id = ?", (cur.lastrowid,)
            ).fetchone()
            return self._row_to_clipboard(row)

    def list_clipboard_items(
        self,
        search: str = "",
        filter_type: str = "all",
        limit: int = 500,
    ) -> List[ClipboardItem]:
        """Query clipboard items ordered by pinned first, then newest updated_at."""
        clauses: List[str] = []
        params: List[object] = []

        if filter_type == "pinned":
            clauses.append("is_pinned = 1")
        elif filter_type in ("text", "image", "file"):
            clauses.append("content_type = ?")
            params.append(filter_type)

        keyword = search.strip()
        if keyword:
            clauses.append("(text_content LIKE ? OR image_path LIKE ?)")
            like = f"%{keyword}%"
            params.extend([like, like])

        where = f"WHERE {' AND '.join(clauses)}" if clauses else ""
        sql = f"""
            SELECT * FROM clipboard_items
            {where}
            ORDER BY is_pinned DESC, updated_at DESC
            LIMIT ?
        """
        params.append(limit)
        with self._lock:
            rows = self.conn.execute(sql, params).fetchall()
            return [self._row_to_clipboard(r) for r in rows]

    def get_clipboard_item(self, item_id: int) -> Optional[ClipboardItem]:
        with self._lock:
            row = self.conn.execute(
                "SELECT * FROM clipboard_items WHERE id = ?", (item_id,)
            ).fetchone()
            return self._row_to_clipboard(row) if row else None

    def set_clipboard_pinned(self, item_id: int, pinned: bool) -> bool:
        with self._lock:
            cur = self.conn.execute(
                "UPDATE clipboard_items SET is_pinned = ? WHERE id = ?",
                (1 if pinned else 0, item_id),
            )
            self.conn.commit()
            return cur.rowcount > 0

    def delete_clipboard_item(self, item_id: int) -> Optional[str]:
        """Delete item by ID and return its image_path if orphaned."""
        with self._lock:
            row = self.conn.execute(
                "SELECT image_path FROM clipboard_items WHERE id = ?", (item_id,)
            ).fetchone()
            if row is None:
                return None
            img_path = str(row["image_path"] or "")
            self.conn.execute("DELETE FROM clipboard_items WHERE id = ?", (item_id,))
            self.conn.commit()
            return self._check_orphan_image(img_path)

    def clear_unpinned_clipboard(self) -> List[str]:
        """Delete all unpinned items and return list of orphaned image paths."""
        with self._lock:
            rows = self.conn.execute(
                "SELECT image_path FROM clipboard_items WHERE is_pinned = 0 AND image_path != ''"
            ).fetchall()
            candidate_images = [str(r["image_path"]) for r in rows if r["image_path"]]
            self.conn.execute("DELETE FROM clipboard_items WHERE is_pinned = 0")
            self.conn.commit()
            return [p for p in candidate_images if self._check_orphan_image(p)]

    def prune_clipboard_items(
        self,
        max_items: int = 500,
        expire_days: int = 0,
        now_timestamp_ms: Optional[int] = None,
    ) -> List[str]:
        """Prune unpinned items exceeding expire_days or max_items. Never deletes pinned items."""
        removed_images: List[str] = []
        ts = now_timestamp_ms if now_timestamp_ms is not None else now_ms()
        with self._lock:
            if expire_days > 0:
                cutoff = ts - expire_days * 86_400_000
                rows = self.conn.execute(
                    "SELECT id, image_path FROM clipboard_items WHERE is_pinned = 0 AND updated_at < ?",
                    (cutoff,),
                ).fetchall()
                if rows:
                    ids = [(r["id"],) for r in rows]
                    self.conn.executemany("DELETE FROM clipboard_items WHERE id = ?", ids)
                    for r in rows:
                        if r["image_path"]:
                            removed_images.append(str(r["image_path"]))

            if max_items > 0:
                rows = self.conn.execute(
                    """
                    SELECT id, image_path FROM clipboard_items
                    WHERE is_pinned = 0
                    ORDER BY updated_at DESC
                    LIMIT -1 OFFSET ?
                    """,
                    (max_items,),
                ).fetchall()
                if rows:
                    ids = [(r["id"],) for r in rows]
                    self.conn.executemany("DELETE FROM clipboard_items WHERE id = ?", ids)
                    for r in rows:
                        if r["image_path"]:
                            removed_images.append(str(r["image_path"]))

            self.conn.commit()
            orphans: List[str] = []
            for rel_path in dict.fromkeys(removed_images):
                orphan = self._check_orphan_image(rel_path)
                if orphan:
                    orphans.append(orphan)
            return orphans

    def _check_orphan_image(self, image_path: str) -> Optional[str]:
        if not image_path:
            return None
        row = self.conn.execute(
            "SELECT COUNT(*) AS cnt FROM clipboard_items WHERE image_path = ?",
            (image_path,),
        ).fetchone()
        if row and int(row["cnt"]) == 0:
            return image_path
        return None

    def count_clipboard_items(self) -> int:
        with self._lock:
            row = self.conn.execute("SELECT COUNT(*) FROM clipboard_items").fetchone()
            return int(row[0]) if row else 0

    # ------------------------------------------------------------------
    # Notes CRUD
    # ------------------------------------------------------------------
    @staticmethod
    def _row_to_note(row: sqlite3.Row) -> NoteItem:
        return NoteItem(
            id=int(row["id"]),
            title=str(row["title"] or ""),
            content=str(row["content"] or ""),
            note_type=str(row["note_type"] or "text"),
            theme_color=str(row["theme_color"] or "#FFF9C4"),
            is_pinned=bool(row["is_pinned"]),
            remind_at=int(row["remind_at"]) if row["remind_at"] is not None else None,
            updated_at=int(row["updated_at"]),
        )

    def create_note(
        self,
        title: str = "",
        content: str = "",
        note_type: str = "text",
        theme_color: str = "#FFF9C4",
        is_pinned: bool = False,
        remind_at: Optional[int] = None,
    ) -> NoteItem:
        ts = now_ms()
        with self._lock:
            cur = self.conn.execute(
                """
                INSERT INTO notes (title, content, note_type, theme_color, is_pinned, remind_at, updated_at)
                VALUES (?, ?, ?, ?, ?, ?, ?)
                """,
                (title, content, note_type, theme_color, 1 if is_pinned else 0, remind_at, ts),
            )
            self.conn.commit()
            row = self.conn.execute(
                "SELECT * FROM notes WHERE id = ?", (cur.lastrowid,)
            ).fetchone()
            return self._row_to_note(row)

    def list_notes(self, search: str = "", note_type: str = "all") -> List[NoteItem]:
        clauses: List[str] = []
        params: List[object] = []
        if note_type in ("text", "todo"):
            clauses.append("note_type = ?")
            params.append(note_type)
        kw = search.strip()
        if kw:
            clauses.append("(title LIKE ? OR content LIKE ?)")
            like = f"%{kw}%"
            params.extend([like, like])
        where = f"WHERE {' AND '.join(clauses)}" if clauses else ""
        sql = f"SELECT * FROM notes {where} ORDER BY is_pinned DESC, updated_at DESC"
        with self._lock:
            return [self._row_to_note(r) for r in self.conn.execute(sql, params).fetchall()]

    def get_note(self, note_id: int) -> Optional[NoteItem]:
        with self._lock:
            row = self.conn.execute("SELECT * FROM notes WHERE id = ?", (note_id,)).fetchone()
            return self._row_to_note(row) if row else None

    def update_note(
        self,
        note_id: int,
        *,
        title: Optional[str] = None,
        content: Optional[str] = None,
        note_type: Optional[str] = None,
        theme_color: Optional[str] = None,
        is_pinned: Optional[bool] = None,
        remind_at: Optional[int] = None,
        clear_remind: bool = False,
    ) -> Optional[NoteItem]:
        fields: List[str] = []
        params: List[object] = []
        if title is not None:
            fields.append("title = ?")
            params.append(title)
        if content is not None:
            fields.append("content = ?")
            params.append(content)
        if note_type is not None:
            fields.append("note_type = ?")
            params.append(note_type)
        if theme_color is not None:
            fields.append("theme_color = ?")
            params.append(theme_color)
        if is_pinned is not None:
            fields.append("is_pinned = ?")
            params.append(1 if is_pinned else 0)
        if clear_remind:
            fields.append("remind_at = NULL")
        elif remind_at is not None:
            fields.append("remind_at = ?")
            params.append(remind_at)

        if not fields:
            return self.get_note(note_id)

        fields.append("updated_at = ?")
        params.append(now_ms())
        params.append(note_id)

        with self._lock:
            self.conn.execute(
                f"UPDATE notes SET {', '.join(fields)} WHERE id = ?",
                params,
            )
            self.conn.commit()
            return self.get_note(note_id)

    def delete_note(self, note_id: int) -> bool:
        with self._lock:
            cur = self.conn.execute("DELETE FROM notes WHERE id = ?", (note_id,))
            self.conn.commit()
            return cur.rowcount > 0

    def list_due_reminders(self, now_ts_ms: Optional[int] = None) -> List[NoteItem]:
        """Return notes whose scheduled reminder time is due (remind_at <= now_ts_ms)."""
        ts = now_ts_ms if now_ts_ms is not None else now_ms()
        with self._lock:
            rows = self.conn.execute(
                """
                SELECT * FROM notes
                WHERE remind_at IS NOT NULL AND remind_at <= ?
                ORDER BY remind_at ASC
                """,
                (ts,),
            ).fetchall()
            return [self._row_to_note(r) for r in rows]

    # ------------------------------------------------------------------
    # Snippets CRUD
    # ------------------------------------------------------------------
    @staticmethod
    def _row_to_snippet(row: sqlite3.Row) -> SnippetItem:
        return SnippetItem(
            id=int(row["id"]),
            group_name=str(row["group_name"] or "默认分组"),
            title=str(row["title"]),
            content=str(row["content"]),
            sort_order=int(row["sort_order"]),
            updated_at=int(row["updated_at"]),
        )

    def create_snippet(
        self,
        title: str,
        content: str,
        group_name: str = "默认分组",
        sort_order: int = 0,
    ) -> SnippetItem:
        ts = now_ms()
        group = group_name.strip() or "默认分组"
        with self._lock:
            cur = self.conn.execute(
                """
                INSERT INTO snippets (group_name, title, content, sort_order, updated_at)
                VALUES (?, ?, ?, ?, ?)
                """,
                (group, title.strip(), content, sort_order, ts),
            )
            self.conn.commit()
            row = self.conn.execute(
                "SELECT * FROM snippets WHERE id = ?", (cur.lastrowid,)
            ).fetchone()
            return self._row_to_snippet(row)

    def list_snippets(self, group_name: str = "", search: str = "") -> List[SnippetItem]:
        clauses: List[str] = []
        params: List[object] = []
        if group_name and group_name != "全部":
            clauses.append("group_name = ?")
            params.append(group_name)
        where = f"WHERE {' AND '.join(clauses)}" if clauses else ""
        sql = f"SELECT * FROM snippets {where} ORDER BY sort_order ASC, updated_at DESC"
        with self._lock:
            items = [self._row_to_snippet(r) for r in self.conn.execute(sql, params).fetchall()]

        kw = search.strip().lower()
        if not kw:
            return items
        tokens = [t for t in kw.split() if t]
        matched: List[SnippetItem] = []
        for item in items:
            haystack = f"{item.group_name} {item.title} {item.content}".lower()
            if all(tok in haystack for tok in tokens):
                matched.append(item)
        return matched

    def list_snippet_groups(self) -> List[str]:
        with self._lock:
            rows = self.conn.execute(
                "SELECT DISTINCT group_name FROM snippets ORDER BY group_name ASC"
            ).fetchall()
            return [str(r["group_name"]) for r in rows if r["group_name"]]

    def update_snippet(
        self,
        snippet_id: int,
        *,
        group_name: Optional[str] = None,
        title: Optional[str] = None,
        content: Optional[str] = None,
        sort_order: Optional[int] = None,
    ) -> Optional[SnippetItem]:
        fields: List[str] = []
        params: List[object] = []
        if group_name is not None:
            fields.append("group_name = ?")
            params.append(group_name.strip() or "默认分组")
        if title is not None:
            fields.append("title = ?")
            params.append(title.strip())
        if content is not None:
            fields.append("content = ?")
            params.append(content)
        if sort_order is not None:
            fields.append("sort_order = ?")
            params.append(sort_order)

        if not fields:
            return self.get_snippet(snippet_id)

        fields.append("updated_at = ?")
        params.append(now_ms())
        params.append(snippet_id)

        with self._lock:
            self.conn.execute(
                f"UPDATE snippets SET {', '.join(fields)} WHERE id = ?",
                params,
            )
            self.conn.commit()
            return self.get_snippet(snippet_id)

    def get_snippet(self, snippet_id: int) -> Optional[SnippetItem]:
        with self._lock:
            row = self.conn.execute(
                "SELECT * FROM snippets WHERE id = ?", (snippet_id,)
            ).fetchone()
            return self._row_to_snippet(row) if row else None

    def delete_snippet(self, snippet_id: int) -> bool:
        with self._lock:
            cur = self.conn.execute("DELETE FROM snippets WHERE id = ?", (snippet_id,))
            self.conn.commit()
            return cur.rowcount > 0

    def get_counts(self) -> Dict[str, int]:
        with self._lock:
            return {
                "clipboard_items": int(
                    self.conn.execute("SELECT COUNT(*) FROM clipboard_items").fetchone()[0]
                ),
                "notes": int(self.conn.execute("SELECT COUNT(*) FROM notes").fetchone()[0]),
                "snippets": int(self.conn.execute("SELECT COUNT(*) FROM snippets").fetchone()[0]),
            }
