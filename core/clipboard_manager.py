"""Clipboard business logic: SHA256 deduplication, image storage, pruning, and search."""

from __future__ import annotations

import hashlib
import json
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, List, Optional

from core.app_info import IMAGES_DIRNAME
from core.database import ClipboardItem, Database


@dataclass
class ClipboardPayload:
    """Platform-agnostic clipboard payload captured from OS or Qt."""

    content_type: str  # 'text' | 'image' | 'file'
    text: str = ""
    image_bytes: bytes = b""
    image_width: int = 0
    image_height: int = 0
    file_paths: Optional[List[str]] = None


def compute_text_hash(text: str) -> str:
    return hashlib.sha256(f"text:{text}".encode("utf-8")).hexdigest()


def compute_image_hash(image_bytes: bytes) -> str:
    return hashlib.sha256(b"image:" + image_bytes).hexdigest()


def compute_files_hash(file_paths: List[str]) -> str:
    normalized = json.dumps(file_paths, ensure_ascii=False)
    return hashlib.sha256(f"file:{normalized}".encode("utf-8")).hexdigest()


class ClipboardManager:
    """Core clipboard engine decoupled from UI widgets."""

    def __init__(self, db: Database) -> None:
        self.db = db
        self._paused: bool = False
        self._suppressed_hash: Optional[str] = None
        self._listeners: List[Callable[[], None]] = []

    def add_change_listener(self, callback: Callable[[], None]) -> None:
        if callback not in self._listeners:
            self._listeners.append(callback)

    def remove_change_listener(self, callback: Callable[[], None]) -> None:
        if callback in self._listeners:
            self._listeners.remove(callback)

    def _notify(self) -> None:
        for cb in list(self._listeners):
            try:
                cb()
            except Exception:
                pass

    @property
    def is_paused(self) -> bool:
        return self._paused

    def set_paused(self, paused: bool) -> None:
        if self._paused != paused:
            self._paused = paused
            self._notify()

    def suppress_next_hash(self, content_hash: str) -> None:
        """Avoid redundant processing when our own UI copies an item back."""
        self._suppressed_hash = content_hash

    def ingest_payload(
        self,
        payload: ClipboardPayload,
        *,
        force: bool = False,
        timestamp_ms: Optional[int] = None,
    ) -> Optional[ClipboardItem]:
        """Validate, deduplicate, persist, and prune an incoming clipboard payload."""
        if self._paused and not force:
            return None

        if payload.content_type == "text":
            text = payload.text
            if not text or not text.strip():
                return None
            content_hash = compute_text_hash(text)
            if self._suppressed_hash == content_hash:
                self._suppressed_hash = None
                return None
            item = self.db.upsert_clipboard_item(
                content_type="text",
                content_hash=content_hash,
                text_content=text,
                image_path="",
                timestamp_ms=timestamp_ms,
            )

        elif payload.content_type == "file":
            paths = [p.strip() for p in (payload.file_paths or []) if p and p.strip()]
            if not paths:
                return None
            json_paths = json.dumps(paths, ensure_ascii=False)
            content_hash = compute_files_hash(paths)
            if self._suppressed_hash == content_hash:
                self._suppressed_hash = None
                return None
            item = self.db.upsert_clipboard_item(
                content_type="file",
                content_hash=content_hash,
                text_content=json_paths,
                image_path="",
                timestamp_ms=timestamp_ms,
            )

        elif payload.content_type == "image":
            raw_bytes = payload.image_bytes
            if not raw_bytes:
                return None
            content_hash = compute_image_hash(raw_bytes)
            if self._suppressed_hash == content_hash:
                self._suppressed_hash = None
                return None
            rel_path = f"{IMAGES_DIRNAME}/{content_hash[:20]}.png"
            abs_path = self.db.data_dir / rel_path
            abs_path.parent.mkdir(parents=True, exist_ok=True)
            if not abs_path.exists():
                abs_path.write_bytes(raw_bytes)
            meta_desc = (
                f"图片 {payload.image_width}×{payload.image_height}"
                if payload.image_width and payload.image_height
                else "剪贴板图片"
            )
            item = self.db.upsert_clipboard_item(
                content_type="image",
                content_hash=content_hash,
                text_content=meta_desc,
                image_path=rel_path,
                timestamp_ms=timestamp_ms,
            )
        else:
            return None

        self.apply_retention_policy(now_timestamp_ms=timestamp_ms)
        self._notify()
        return item

    def apply_retention_policy(self, now_timestamp_ms: Optional[int] = None) -> int:
        """Enforce max_history_items & expire_days and delete orphaned image files."""
        max_items = self.db.get_int_setting("max_history_items", 500)
        expire_days = self.db.get_int_setting("expire_days", 0)
        orphans = self.db.prune_clipboard_items(
            max_items=max_items,
            expire_days=expire_days,
            now_timestamp_ms=now_timestamp_ms,
        )
        self._remove_image_files(orphans)
        return len(orphans)

    def list_items(self, search: str = "", filter_type: str = "all") -> List[ClipboardItem]:
        max_items = max(self.db.get_int_setting("max_history_items", 500), 100)
        return self.db.list_clipboard_items(
            search=search,
            filter_type=filter_type,
            limit=max_items + 200,
        )

    def toggle_pin(self, item_id: int) -> Optional[bool]:
        item = self.db.get_clipboard_item(item_id)
        if item is None:
            return None
        new_state = not item.is_pinned
        self.db.set_clipboard_pinned(item_id, new_state)
        self._notify()
        return new_state

    def delete_item(self, item_id: int) -> bool:
        orphan = self.db.delete_clipboard_item(item_id)
        if orphan:
            self._remove_image_files([orphan])
        self._notify()
        return True

    def clear_unpinned(self) -> None:
        orphans = self.db.clear_unpinned_clipboard()
        self._remove_image_files(orphans)
        self._notify()

    def get_image_abs_path(self, item: ClipboardItem) -> Optional[Path]:
        if not item.image_path:
            return None
        return (self.db.data_dir / item.image_path).resolve()

    def _remove_image_files(self, rel_paths: List[str]) -> None:
        for rel in rel_paths:
            try:
                p = (self.db.data_dir / rel).resolve()
                if p.is_file() and str(p).startswith(str(self.db.data_dir.resolve())):
                    p.unlink(missing_ok=True)
            except OSError:
                pass
