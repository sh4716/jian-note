//! SQLite database management and CRUD layer for jian-note.
//! 100% schema-compatible with the Python/PySide6 xinchuang_note.db format.

use crate::core::app_info::{
    DB_FILENAME, DEFAULT_SETTINGS, IMAGES_DIRNAME, default_setting_value, default_settings_map,
    normalize_path, save_configured_data_dir,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Error)]
pub enum DbError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Message(String),
}

pub type DbResult<T> = Result<T, DbError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardItem {
    pub id: i64,
    pub content_type: String, // "text" | "image" | "file"
    pub text_content: String,
    pub image_path: String,
    pub content_hash: String,
    pub is_pinned: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteItem {
    pub id: i64,
    pub title: String,
    pub content: String,
    pub note_type: String, // "text" | "todo"
    pub theme_color: String,
    pub is_pinned: bool,
    pub remind_at: Option<i64>,
    #[serde(default = "default_repeat_none")]
    pub remind_repeat: String, // "none" | "daily" | "weekdays" | "weekly" | "monthly"
    pub updated_at: i64,
}

fn default_repeat_none() -> String {
    "none".to_string()
}

/// Supported repeat rules for offline reminders.
pub const REMIND_REPEATS: &[(&str, &str)] = &[
    ("none", "单次"),
    ("daily", "每天"),
    ("weekdays", "工作日"),
    ("weekly", "每周"),
    ("monthly", "每月"),
];

pub fn remind_repeat_label(rule: &str) -> &'static str {
    REMIND_REPEATS
        .iter()
        .find(|(k, _)| *k == rule)
        .map(|(_, l)| *l)
        .unwrap_or("单次")
}

/// Compute the next local-time trigger timestamp (ms) strictly after `now_ts_ms` for repeating reminders.
pub fn compute_next_repeat_ms(current_ts_ms: i64, repeat_rule: &str, now_ts_ms: i64) -> Option<i64> {
    use chrono::{Datelike, Duration as ChronoDur, Local, NaiveDate, TimeZone};
    if repeat_rule.is_empty() || repeat_rule == "none" {
        return None;
    }
    let base = chrono::DateTime::from_timestamp_millis(current_ts_ms)?
        .with_timezone(&Local);
    let mut next_naive = base.naive_local();
    let now_naive = chrono::DateTime::from_timestamp_millis(now_ts_ms)?
        .with_timezone(&Local)
        .naive_local();

    for _ in 0..400 {
        next_naive = match repeat_rule {
            "daily" => next_naive + ChronoDur::days(1),
            "weekdays" => {
                let mut cand = next_naive + ChronoDur::days(1);
                while matches!(cand.weekday(), chrono::Weekday::Sat | chrono::Weekday::Sun) {
                    cand += ChronoDur::days(1);
                }
                cand
            }
            "weekly" => next_naive + ChronoDur::days(7),
            "monthly" => {
                let (y, m) = if next_naive.month() == 12 {
                    (next_naive.year() + 1, 1u32)
                } else {
                    (next_naive.year(), next_naive.month() + 1)
                };
                let mut d = next_naive.day();
                let target_date = loop {
                    if let Some(dt) = NaiveDate::from_ymd_opt(y, m, d) {
                        break dt;
                    }
                    d = d.saturating_sub(1).max(1);
                };
                target_date.and_time(next_naive.time())
            }
            _ => return None,
        };
        if next_naive > now_naive {
            let local_dt = Local
                .from_local_datetime(&next_naive)
                .earliest()
                .or_else(|| Local.from_local_datetime(&next_naive).latest())?;
            return Some(local_dt.timestamp_millis());
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetItem {
    pub id: i64,
    pub group_name: String,
    pub title: String,
    pub content: String,
    pub sort_order: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct NoteUpdate {
    pub title: Option<String>,
    pub content: Option<String>,
    pub note_type: Option<String>,
    pub theme_color: Option<String>,
    pub is_pinned: Option<bool>,
    pub remind_at: Option<i64>,
    pub remind_repeat: Option<String>,
    pub clear_remind: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SnippetUpdate {
    pub group_name: Option<String>,
    pub title: Option<String>,
    pub content: Option<String>,
    pub sort_order: Option<i64>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DbCounts {
    pub clipboard_items: usize,
    pub notes: usize,
    pub snippets: usize,
}

const SCHEMA_SQL: &str = r#"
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
"#;

struct DbInner {
    data_dir: PathBuf,
    db_path: PathBuf,
    images_dir: PathBuf,
    conn: Option<Connection>,
}

/// Thread-safe SQLite persistence manager (clonable Arc handle).
#[derive(Clone)]
pub struct Database {
    inner: Arc<Mutex<DbInner>>,
}

impl Database {
    pub fn open_at(data_dir: impl AsRef<Path>) -> DbResult<Self> {
        let dir = normalize_path(data_dir.as_ref());
        let db = Self {
            inner: Arc::new(Mutex::new(DbInner {
                db_path: dir.join(DB_FILENAME),
                images_dir: dir.join(IMAGES_DIRNAME),
                data_dir: dir,
                conn: None,
            })),
        };
        db.open()?;
        Ok(db)
    }

    pub fn data_dir(&self) -> PathBuf {
        self.inner.lock().unwrap().data_dir.clone()
    }

    pub fn db_path(&self) -> PathBuf {
        self.inner.lock().unwrap().db_path.clone()
    }

    pub fn images_dir(&self) -> PathBuf {
        self.inner.lock().unwrap().images_dir.clone()
    }

    pub fn open(&self) -> DbResult<()> {
        let mut guard = self.inner.lock().unwrap();
        Self::open_inner(&mut guard)
    }

    fn open_inner(inner: &mut DbInner) -> DbResult<()> {
        fs::create_dir_all(&inner.data_dir)?;
        fs::create_dir_all(&inner.images_dir)?;
        Self::harden_unix_permissions(&inner.data_dir, &inner.db_path, &inner.images_dir);
        let conn = Connection::open(&inner.db_path)?;
        conn.busy_timeout(Duration::from_secs(15))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA foreign_keys=ON;",
        )?;
        conn.execute_batch(SCHEMA_SQL)?;
        Self::migrate_schema_conn(&conn)?;
        Self::ensure_default_settings_conn(&conn)?;
        Self::seed_initial_data_conn(&conn)?;
        Self::harden_unix_permissions(&inner.data_dir, &inner.db_path, &inner.images_dir);
        inner.conn = Some(conn);
        Ok(())
    }

    fn harden_unix_permissions(data_dir: &Path, db_path: &Path, images_dir: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(data_dir, fs::Permissions::from_mode(0o700));
            let _ = fs::set_permissions(images_dir, fs::Permissions::from_mode(0o700));
            for suffix in ["", "-wal", "-shm"] {
                let p = data_dir.join(format!("{DB_FILENAME}{suffix}"));
                if p.is_file() {
                    let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o600));
                }
            }
            let _ = db_path;
        }
        #[cfg(not(unix))]
        {
            let _ = (data_dir, db_path, images_dir);
        }
    }

    /// Safe forward-compatible schema migration (100% compatible with existing Python/Rust DBs).
    fn migrate_schema_conn(conn: &Connection) -> DbResult<()> {
        let mut stmt = conn.prepare("PRAGMA table_info(notes)")?;
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .collect();
        if !cols.iter().any(|c| c == "remind_repeat") {
            conn.execute(
                "ALTER TABLE notes ADD COLUMN remind_repeat TEXT DEFAULT 'none'",
                [],
            )?;
        }
        Ok(())
    }

    pub fn close(&self) {
        let mut guard = self.inner.lock().unwrap();
        Self::close_inner(&mut guard);
    }

    fn close_inner(inner: &mut DbInner) {
        if let Some(conn) = inner.conn.take() {
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
            let _ = conn.close();
        }
    }

    pub(crate) fn with_conn<F, T>(&self, f: F) -> DbResult<T>
    where
        F: FnOnce(&mut Connection, &Path, &Path) -> DbResult<T>,
    {
        let mut guard = self.inner.lock().unwrap();
        if guard.conn.is_none() {
            Self::open_inner(&mut guard)?;
        }
        let data_dir = guard.data_dir.clone();
        let images_dir = guard.images_dir.clone();
        let conn = guard.conn.as_mut().expect("connection opened");
        f(conn, &data_dir, &images_dir)
    }

    /// Execute exclusive work while closing and reopening the connection (for backup restore).
    pub(crate) fn with_exclusive_closed<F, T>(&self, f: F) -> DbResult<T>
    where
        F: FnOnce(&Path, &Path, &Path) -> DbResult<T>,
    {
        let mut guard = self.inner.lock().unwrap();
        Self::close_inner(&mut guard);
        let data_dir = guard.data_dir.clone();
        let db_path = guard.db_path.clone();
        let images_dir = guard.images_dir.clone();
        let res = f(&data_dir, &db_path, &images_dir);
        let reopen = Self::open_inner(&mut guard);
        match (res, reopen) {
            (Ok(v), Ok(())) => Ok(v),
            (Err(e), _) => Err(e),
            (Ok(_), Err(e)) => Err(e),
        }
    }

    fn ensure_default_settings_conn(conn: &Connection) -> DbResult<()> {
        for (key, value) in DEFAULT_SETTINGS {
            conn.execute(
                "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, ?2)",
                params![key, value],
            )?;
        }
        Ok(())
    }

    fn seed_initial_data_conn(conn: &Connection) -> DbResult<()> {
        let seeded: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'seeded_defaults'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if seeded.as_deref() == Some("1") {
            return Ok(());
        }

        let ts = now_ms();
        let note_count: i64 = conn.query_row("SELECT COUNT(*) FROM notes", [], |r| r.get(0))?;
        if note_count == 0 {
            conn.execute(
                "INSERT INTO notes (title, content, note_type, theme_color, is_pinned, remind_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
                params![
                    "欢迎使用剪笺",
                    "1. 复制文本、图片或文件后自动记录到「剪贴板」历史。\n\
                     2. 点击文本条目旁的「洗稿」按钮，一键清理 PDF/OFD 复制多余断行。\n\
                     3. 点击便签右上角「拆出」，可将单条便签独立悬浮在桌面。\n\
                     4. 纯离线运行，零联网，所有数据安全保存在本地。",
                    "text",
                    "#FFF9C4",
                    1i64,
                    ts
                ],
            )?;
            conn.execute(
                "INSERT INTO notes (title, content, note_type, theme_color, is_pinned, remind_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
                params![
                    "今日办公待办示例",
                    "- [ ] 整理会议纪要并发送相关科室\n\
                     - [ ] 核对报销凭证与金额大写\n\
                     - [x] 备份本地便签与短语数据",
                    "todo",
                    "#E8F5E9",
                    0i64,
                    ts - 1000
                ],
            )?;
        }

        let snippet_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM snippets", [], |r| r.get(0))?;
        if snippet_count == 0 {
            let starter_snippets = [
                ("审批意见", "拟同意", "拟同意，请按规定程序办理。", 1i64),
                ("审批意见", "阅示呈报", "已阅，请分管领导审示。", 2),
                ("公文落款", "特此通知", "特此通知。", 3),
                ("公文落款", "请示结尾", "妥否，请批示。", 4),
                (
                    "单位信息",
                    "单位开票信息模板",
                    "单位全称：请编辑填写\n统一社会信用代码：请编辑填写\n开户行及账号：请编辑填写",
                    5,
                ),
            ];
            for (idx, (group_name, title, content, sort_order)) in
                starter_snippets.iter().enumerate()
            {
                conn.execute(
                    "INSERT INTO snippets (group_name, title, content, sort_order, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![group_name, title, content, sort_order, ts - (idx as i64) * 100],
                )?;
            }
        }

        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('seeded_defaults', '1')",
            [],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------------
    // Data directory relocation
    // ------------------------------------------------------------------
    pub fn relocate(
        &self,
        new_data_dir: impl AsRef<Path>,
        persist_bootstrap: bool,
    ) -> DbResult<PathBuf> {
        let target = normalize_path(new_data_dir.as_ref());
        let mut guard = self.inner.lock().unwrap();
        if target == guard.data_dir {
            return Ok(guard.data_dir.clone());
        }
        fs::create_dir_all(&target)?;
        let target_db = target.join(DB_FILENAME);
        let target_images = target.join(IMAGES_DIRNAME);

        let old_db = guard.db_path.clone();
        let old_images = guard.images_dir.clone();

        Self::close_inner(&mut guard);

        let copy_res = (|| -> DbResult<()> {
            if !target_db.exists() && old_db.exists() {
                fs::copy(&old_db, &target_db)?;
                if old_images.is_dir() {
                    fs::create_dir_all(&target_images)?;
                    for entry in fs::read_dir(&old_images)? {
                        let entry = entry?;
                        let path = entry.path();
                        if path.is_file() {
                            let dst = target_images.join(entry.file_name());
                            if !dst.exists() {
                                fs::copy(&path, &dst)?;
                            }
                        }
                    }
                }
            }
            Ok(())
        })();

        if let Err(err) = copy_res {
            let _ = Self::open_inner(&mut guard);
            return Err(err);
        }

        let prev_dir = guard.data_dir.clone();
        let prev_db = guard.db_path.clone();
        let prev_images = guard.images_dir.clone();

        guard.data_dir = target.clone();
        guard.db_path = target_db;
        guard.images_dir = target_images;

        if let Err(err) = Self::open_inner(&mut guard) {
            guard.data_dir = prev_dir;
            guard.db_path = prev_db;
            guard.images_dir = prev_images;
            let _ = Self::open_inner(&mut guard);
            return Err(err);
        }

        if persist_bootstrap {
            save_configured_data_dir(&target)?;
        }
        Ok(target)
    }

    // ------------------------------------------------------------------
    // Settings CRUD
    // ------------------------------------------------------------------
    pub fn get_setting(&self, key: &str, default: &str) -> String {
        let res = self.with_conn(|conn, _, _| {
            let val: Option<String> = conn
                .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| {
                    r.get(0)
                })
                .optional()?;
            Ok(val)
        });
        match res {
            Ok(Some(v)) => v,
            _ => default_setting_value(key)
                .unwrap_or(default)
                .to_string(),
        }
    }

    pub fn get_int_setting(&self, key: &str, default: i64) -> i64 {
        let raw = self.get_setting(key, &default.to_string());
        raw.trim().parse::<i64>().unwrap_or(default)
    }

    pub fn get_bool_setting(&self, key: &str, default: bool) -> bool {
        let raw = self.get_setting(key, if default { "1" } else { "0" });
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    }

    pub fn set_setting(&self, key: &str, value: &str) -> DbResult<()> {
        self.with_conn(|conn, _, _| {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                params![key, value],
            )?;
            Ok(())
        })
    }

    pub fn set_bool_setting(&self, key: &str, value: bool) -> DbResult<()> {
        self.set_setting(key, if value { "1" } else { "0" })
    }

    pub fn set_int_setting(&self, key: &str, value: i64) -> DbResult<()> {
        self.set_setting(key, &value.to_string())
    }

    pub fn get_all_settings(&self) -> DbResult<HashMap<String, String>> {
        self.with_conn(|conn, _, _| {
            let mut result = default_settings_map();
            let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (k, v) = row?;
                result.insert(k, v);
            }
            Ok(result)
        })
    }

    // ------------------------------------------------------------------
    // Clipboard items CRUD
    // ------------------------------------------------------------------
    fn row_to_clipboard(row: &Row<'_>) -> rusqlite::Result<ClipboardItem> {
        Ok(ClipboardItem {
            id: row.get("id")?,
            content_type: row.get("content_type")?,
            text_content: row.get::<_, Option<String>>("text_content")?.unwrap_or_default(),
            image_path: row.get::<_, Option<String>>("image_path")?.unwrap_or_default(),
            content_hash: row.get("content_hash")?,
            is_pinned: row.get::<_, i64>("is_pinned")? != 0,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
        })
    }

    pub fn upsert_clipboard_item(
        &self,
        content_type: &str,
        content_hash: &str,
        text_content: &str,
        image_path: &str,
        timestamp_ms: Option<i64>,
    ) -> DbResult<ClipboardItem> {
        let ts = timestamp_ms.unwrap_or_else(now_ms);
        self.with_conn(|conn, _, _| {
            let existing_id: Option<i64> = conn
                .query_row(
                    "SELECT id FROM clipboard_items WHERE content_hash = ?1",
                    params![content_hash],
                    |r| r.get(0),
                )
                .optional()?;

            let id = if let Some(eid) = existing_id {
                conn.execute(
                    "UPDATE clipboard_items SET updated_at = ?1 WHERE id = ?2",
                    params![ts, eid],
                )?;
                eid
            } else {
                conn.execute(
                    "INSERT INTO clipboard_items
                        (content_type, text_content, image_path, content_hash, is_pinned, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)",
                    params![content_type, text_content, image_path, content_hash, ts, ts],
                )?;
                conn.last_insert_rowid()
            };

            let item = conn.query_row(
                "SELECT * FROM clipboard_items WHERE id = ?1",
                params![id],
                Self::row_to_clipboard,
            )?;
            Ok(item)
        })
    }

    pub fn list_clipboard_items(
        &self,
        search: &str,
        filter_type: &str,
        limit: usize,
    ) -> DbResult<Vec<ClipboardItem>> {
        self.with_conn(|conn, _, _| {
            let mut clauses: Vec<String> = Vec::new();
            let mut bind_vals: Vec<rusqlite::types::Value> = Vec::new();

            if filter_type == "pinned" {
                clauses.push("is_pinned = 1".to_string());
            } else if matches!(filter_type, "text" | "image" | "file") {
                clauses.push("content_type = ?".to_string());
                bind_vals.push(rusqlite::types::Value::Text(filter_type.to_string()));
            }

            let kw = search.trim();
            if !kw.is_empty() {
                clauses.push("(text_content LIKE ? OR image_path LIKE ?)".to_string());
                let like = format!("%{kw}%");
                bind_vals.push(rusqlite::types::Value::Text(like.clone()));
                bind_vals.push(rusqlite::types::Value::Text(like));
            }

            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", clauses.join(" AND "))
            };
            let sql = format!(
                "SELECT * FROM clipboard_items {where_sql} ORDER BY is_pinned DESC, updated_at DESC LIMIT ?"
            );
            bind_vals.push(rusqlite::types::Value::Integer(limit as i64));

            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(bind_vals), Self::row_to_clipboard)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    pub fn get_clipboard_item(&self, item_id: i64) -> DbResult<Option<ClipboardItem>> {
        self.with_conn(|conn, _, _| {
            let item = conn
                .query_row(
                    "SELECT * FROM clipboard_items WHERE id = ?1",
                    params![item_id],
                    Self::row_to_clipboard,
                )
                .optional()?;
            Ok(item)
        })
    }

    pub fn set_clipboard_pinned(&self, item_id: i64, pinned: bool) -> DbResult<bool> {
        self.with_conn(|conn, _, _| {
            let changed = conn.execute(
                "UPDATE clipboard_items SET is_pinned = ?1 WHERE id = ?2",
                params![if pinned { 1i64 } else { 0i64 }, item_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn delete_clipboard_item(&self, item_id: i64) -> DbResult<Option<String>> {
        self.with_conn(|conn, _, _| {
            let img_path: Option<String> = conn
                .query_row(
                    "SELECT image_path FROM clipboard_items WHERE id = ?1",
                    params![item_id],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten();
            if img_path.is_none() {
                // Check if row exists even with empty image_path
                let exists: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM clipboard_items WHERE id = ?1",
                        params![item_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if exists.is_none() {
                    return Ok(None);
                }
            }
            conn.execute("DELETE FROM clipboard_items WHERE id = ?1", params![item_id])?;
            let path = img_path.unwrap_or_default();
            Self::check_orphan_image_conn(conn, &path)
        })
    }

    pub fn clear_unpinned_clipboard(&self) -> DbResult<Vec<String>> {
        self.with_conn(|conn, _, _| {
            let mut stmt = conn.prepare(
                "SELECT image_path FROM clipboard_items WHERE is_pinned = 0 AND image_path != ''",
            )?;
            let candidates: Vec<String> = stmt
                .query_map([], |r| r.get::<_, Option<String>>(0))?
                .filter_map(|r| r.ok().flatten())
                .filter(|s| !s.is_empty())
                .collect();
            drop(stmt);

            conn.execute("DELETE FROM clipboard_items WHERE is_pinned = 0", [])?;

            let mut orphans = Vec::new();
            let mut seen = HashSet::new();
            for p in candidates {
                if seen.insert(p.clone())
                    && let Some(o) = Self::check_orphan_image_conn(conn, &p)?
                {
                    orphans.push(o);
                }
            }
            Ok(orphans)
        })
    }

    pub fn prune_clipboard_items(
        &self,
        max_items: usize,
        expire_days: usize,
        now_timestamp_ms: Option<i64>,
    ) -> DbResult<Vec<String>> {
        let ts = now_timestamp_ms.unwrap_or_else(now_ms);
        self.with_conn(|conn, _, _| {
            let mut removed_images: Vec<String> = Vec::new();

            if expire_days > 0 {
                let cutoff = ts - (expire_days as i64) * 86_400_000;
                let mut stmt = conn.prepare(
                    "SELECT id, image_path FROM clipboard_items WHERE is_pinned = 0 AND updated_at < ?1",
                )?;
                let rows: Vec<(i64, String)> = stmt
                    .query_map(params![cutoff], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);

                for (id, img) in rows {
                    conn.execute("DELETE FROM clipboard_items WHERE id = ?1", params![id])?;
                    if !img.is_empty() {
                        removed_images.push(img);
                    }
                }
            }

            if max_items > 0 {
                let mut stmt = conn.prepare(
                    "SELECT id, image_path FROM clipboard_items
                     WHERE is_pinned = 0
                     ORDER BY updated_at DESC
                     LIMIT -1 OFFSET ?1",
                )?;
                let rows: Vec<(i64, String)> = stmt
                    .query_map(params![max_items as i64], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);

                for (id, img) in rows {
                    conn.execute("DELETE FROM clipboard_items WHERE id = ?1", params![id])?;
                    if !img.is_empty() {
                        removed_images.push(img);
                    }
                }
            }

            let mut orphans = Vec::new();
            let mut seen = HashSet::new();
            for p in removed_images {
                if seen.insert(p.clone())
                    && let Some(o) = Self::check_orphan_image_conn(conn, &p)?
                {
                    orphans.push(o);
                }
            }
            Ok(orphans)
        })
    }

    fn check_orphan_image_conn(conn: &Connection, image_path: &str) -> DbResult<Option<String>> {
        if image_path.is_empty() {
            return Ok(None);
        }
        let cnt: i64 = conn.query_row(
            "SELECT COUNT(*) FROM clipboard_items WHERE image_path = ?1",
            params![image_path],
            |r| r.get(0),
        )?;
        if cnt == 0 {
            Ok(Some(image_path.to_string()))
        } else {
            Ok(None)
        }
    }

    pub fn count_clipboard_items(&self) -> usize {
        self.with_conn(|conn, _, _| {
            let cnt: i64 =
                conn.query_row("SELECT COUNT(*) FROM clipboard_items", [], |r| r.get(0))?;
            Ok(cnt.max(0) as usize)
        })
        .unwrap_or(0)
    }

    // ------------------------------------------------------------------
    // Notes CRUD
    // ------------------------------------------------------------------
    fn row_to_note(row: &Row<'_>) -> rusqlite::Result<NoteItem> {
        let remind_repeat = row
            .get::<_, Option<String>>("remind_repeat")
            .ok()
            .flatten()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "none".to_string());
        Ok(NoteItem {
            id: row.get("id")?,
            title: row.get::<_, Option<String>>("title")?.unwrap_or_default(),
            content: row.get::<_, Option<String>>("content")?.unwrap_or_default(),
            note_type: row
                .get::<_, Option<String>>("note_type")?
                .unwrap_or_else(|| "text".to_string()),
            theme_color: row
                .get::<_, Option<String>>("theme_color")?
                .unwrap_or_else(|| "#FFF9C4".to_string()),
            is_pinned: row.get::<_, i64>("is_pinned")? != 0,
            remind_at: row.get::<_, Option<i64>>("remind_at")?,
            remind_repeat,
            updated_at: row.get("updated_at")?,
        })
    }

    pub fn restore_note(&self, note: &NoteItem) -> DbResult<NoteItem> {
        let ts = now_ms();
        let rep = if note.remind_repeat.is_empty() {
            "none"
        } else {
            note.remind_repeat.as_str()
        };
        self.with_conn(|conn, _, _| {
            conn.execute(
                "INSERT INTO notes (title, content, note_type, theme_color, is_pinned, remind_at, remind_repeat, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    note.title,
                    note.content,
                    note.note_type,
                    note.theme_color,
                    if note.is_pinned { 1i64 } else { 0i64 },
                    note.remind_at,
                    rep,
                    ts
                ],
            )?;
            let id = conn.last_insert_rowid();
            let restored =
                conn.query_row("SELECT * FROM notes WHERE id = ?1", params![id], Self::row_to_note)?;
            Ok(restored)
        })
    }

    pub fn create_note(
        &self,
        title: &str,
        content: &str,
        note_type: &str,
        theme_color: &str,
        is_pinned: bool,
        remind_at: Option<i64>,
    ) -> DbResult<NoteItem> {
        let ts = now_ms();
        self.with_conn(|conn, _, _| {
            conn.execute(
                "INSERT INTO notes (title, content, note_type, theme_color, is_pinned, remind_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    title,
                    content,
                    note_type,
                    theme_color,
                    if is_pinned { 1i64 } else { 0i64 },
                    remind_at,
                    ts
                ],
            )?;
            let id = conn.last_insert_rowid();
            let note = conn.query_row("SELECT * FROM notes WHERE id = ?1", params![id], Self::row_to_note)?;
            Ok(note)
        })
    }

    pub fn list_notes(&self, search: &str, note_type: &str) -> DbResult<Vec<NoteItem>> {
        self.with_conn(|conn, _, _| {
            let mut clauses: Vec<String> = Vec::new();
            let mut bind_vals: Vec<rusqlite::types::Value> = Vec::new();

            if matches!(note_type, "text" | "todo") {
                clauses.push("note_type = ?".to_string());
                bind_vals.push(rusqlite::types::Value::Text(note_type.to_string()));
            }
            let kw = search.trim();
            if !kw.is_empty() {
                clauses.push("(title LIKE ? OR content LIKE ?)".to_string());
                let like = format!("%{kw}%");
                bind_vals.push(rusqlite::types::Value::Text(like.clone()));
                bind_vals.push(rusqlite::types::Value::Text(like));
            }
            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", clauses.join(" AND "))
            };
            let sql = format!("SELECT * FROM notes {where_sql} ORDER BY is_pinned DESC, updated_at DESC");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(bind_vals), Self::row_to_note)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn get_note(&self, note_id: i64) -> DbResult<Option<NoteItem>> {
        self.with_conn(|conn, _, _| {
            let note = conn
                .query_row("SELECT * FROM notes WHERE id = ?1", params![note_id], Self::row_to_note)
                .optional()?;
            Ok(note)
        })
    }

    pub fn update_note(&self, note_id: i64, upd: NoteUpdate) -> DbResult<Option<NoteItem>> {
        self.with_conn(|conn, _, _| {
            let mut fields: Vec<String> = Vec::new();
            let mut bind_vals: Vec<rusqlite::types::Value> = Vec::new();

            if let Some(t) = upd.title {
                fields.push("title = ?".to_string());
                bind_vals.push(rusqlite::types::Value::Text(t));
            }
            if let Some(c) = upd.content {
                fields.push("content = ?".to_string());
                bind_vals.push(rusqlite::types::Value::Text(c));
            }
            if let Some(nt) = upd.note_type {
                fields.push("note_type = ?".to_string());
                bind_vals.push(rusqlite::types::Value::Text(nt));
            }
            if let Some(tc) = upd.theme_color {
                fields.push("theme_color = ?".to_string());
                bind_vals.push(rusqlite::types::Value::Text(tc));
            }
            if let Some(p) = upd.is_pinned {
                fields.push("is_pinned = ?".to_string());
                bind_vals.push(rusqlite::types::Value::Integer(if p { 1 } else { 0 }));
            }
            if upd.clear_remind {
                fields.push("remind_at = NULL".to_string());
                fields.push("remind_repeat = 'none'".to_string());
            } else {
                if let Some(ra) = upd.remind_at {
                    fields.push("remind_at = ?".to_string());
                    bind_vals.push(rusqlite::types::Value::Integer(ra));
                }
                if let Some(rr) = upd.remind_repeat {
                    let clean = if rr.is_empty() { "none".to_string() } else { rr };
                    fields.push("remind_repeat = ?".to_string());
                    bind_vals.push(rusqlite::types::Value::Text(clean));
                }
            }

            if fields.is_empty() {
                return Ok(conn
                    .query_row("SELECT * FROM notes WHERE id = ?1", params![note_id], Self::row_to_note)
                    .optional()?);
            }

            fields.push("updated_at = ?".to_string());
            bind_vals.push(rusqlite::types::Value::Integer(now_ms()));
            bind_vals.push(rusqlite::types::Value::Integer(note_id));

            let sql = format!("UPDATE notes SET {} WHERE id = ?", fields.join(", "));
            conn.execute(&sql, rusqlite::params_from_iter(bind_vals))?;
            let note = conn
                .query_row("SELECT * FROM notes WHERE id = ?1", params![note_id], Self::row_to_note)
                .optional()?;
            Ok(note)
        })
    }

    pub fn delete_note(&self, note_id: i64) -> DbResult<bool> {
        self.with_conn(|conn, _, _| {
            let changed = conn.execute("DELETE FROM notes WHERE id = ?1", params![note_id])?;
            Ok(changed > 0)
        })
    }

    pub fn list_due_reminders(&self, now_ts_ms: Option<i64>) -> DbResult<Vec<NoteItem>> {
        let ts = now_ts_ms.unwrap_or_else(now_ms);
        self.with_conn(|conn, _, _| {
            let mut stmt = conn.prepare(
                "SELECT * FROM notes
                 WHERE remind_at IS NOT NULL AND remind_at <= ?1
                 ORDER BY remind_at ASC",
            )?;
            let rows = stmt.query_map(params![ts], Self::row_to_note)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    // ------------------------------------------------------------------
    // Snippets CRUD
    // ------------------------------------------------------------------
    fn row_to_snippet(row: &Row<'_>) -> rusqlite::Result<SnippetItem> {
        Ok(SnippetItem {
            id: row.get("id")?,
            group_name: row
                .get::<_, Option<String>>("group_name")?
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "默认分组".to_string()),
            title: row.get("title")?,
            content: row.get("content")?,
            sort_order: row.get("sort_order")?,
            updated_at: row.get("updated_at")?,
        })
    }

    pub fn create_snippet(
        &self,
        title: &str,
        content: &str,
        group_name: &str,
        sort_order: i64,
    ) -> DbResult<SnippetItem> {
        let ts = now_ms();
        let group = {
            let g = group_name.trim();
            if g.is_empty() { "默认分组" } else { g }
        };
        let clean_title = title.trim();
        self.with_conn(|conn, _, _| {
            conn.execute(
                "INSERT INTO snippets (group_name, title, content, sort_order, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![group, clean_title, content, sort_order, ts],
            )?;
            let id = conn.last_insert_rowid();
            let item = conn.query_row(
                "SELECT * FROM snippets WHERE id = ?1",
                params![id],
                Self::row_to_snippet,
            )?;
            Ok(item)
        })
    }

    pub fn list_snippets(&self, group_name: &str, search: &str) -> DbResult<Vec<SnippetItem>> {
        let items = self.with_conn(|conn, _, _| {
            let (sql, bind_vals) = if !group_name.is_empty() && group_name != "全部" {
                (
                    "SELECT * FROM snippets WHERE group_name = ?1 ORDER BY sort_order ASC, updated_at DESC",
                    vec![rusqlite::types::Value::Text(group_name.to_string())],
                )
            } else {
                (
                    "SELECT * FROM snippets ORDER BY sort_order ASC, updated_at DESC",
                    vec![],
                )
            };
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(bind_vals), Self::row_to_snippet)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })?;

        let kw = search.trim().to_lowercase();
        if kw.is_empty() {
            return Ok(items);
        }
        let tokens: Vec<&str> = kw.split_whitespace().collect();
        Ok(items
            .into_iter()
            .filter(|item| {
                let hay = format!("{} {} {}", item.group_name, item.title, item.content).to_lowercase();
                tokens.iter().all(|tok| hay.contains(tok))
            })
            .collect())
    }

    pub fn list_snippet_groups(&self) -> DbResult<Vec<String>> {
        self.with_conn(|conn, _, _| {
            let mut stmt =
                conn.prepare("SELECT DISTINCT group_name FROM snippets ORDER BY group_name ASC")?;
            let rows = stmt.query_map([], |r| r.get::<_, Option<String>>(0))?;
            let mut out = Vec::new();
            for r in rows {
                if let Some(g) = r?
                    && !g.is_empty()
                {
                    out.push(g);
                }
            }
            Ok(out)
        })
    }

    pub fn get_snippet(&self, snippet_id: i64) -> DbResult<Option<SnippetItem>> {
        self.with_conn(|conn, _, _| {
            let item = conn
                .query_row(
                    "SELECT * FROM snippets WHERE id = ?1",
                    params![snippet_id],
                    Self::row_to_snippet,
                )
                .optional()?;
            Ok(item)
        })
    }

    pub fn update_snippet(
        &self,
        snippet_id: i64,
        upd: SnippetUpdate,
    ) -> DbResult<Option<SnippetItem>> {
        self.with_conn(|conn, _, _| {
            let mut fields: Vec<String> = Vec::new();
            let mut bind_vals: Vec<rusqlite::types::Value> = Vec::new();

            if let Some(g) = upd.group_name {
                let g_trim = g.trim();
                let val = if g_trim.is_empty() {
                    "默认分组".to_string()
                } else {
                    g_trim.to_string()
                };
                fields.push("group_name = ?".to_string());
                bind_vals.push(rusqlite::types::Value::Text(val));
            }
            if let Some(t) = upd.title {
                fields.push("title = ?".to_string());
                bind_vals.push(rusqlite::types::Value::Text(t.trim().to_string()));
            }
            if let Some(c) = upd.content {
                fields.push("content = ?".to_string());
                bind_vals.push(rusqlite::types::Value::Text(c));
            }
            if let Some(so) = upd.sort_order {
                fields.push("sort_order = ?".to_string());
                bind_vals.push(rusqlite::types::Value::Integer(so));
            }

            if fields.is_empty() {
                return Ok(conn
                    .query_row(
                        "SELECT * FROM snippets WHERE id = ?1",
                        params![snippet_id],
                        Self::row_to_snippet,
                    )
                    .optional()?);
            }

            fields.push("updated_at = ?".to_string());
            bind_vals.push(rusqlite::types::Value::Integer(now_ms()));
            bind_vals.push(rusqlite::types::Value::Integer(snippet_id));

            let sql = format!("UPDATE snippets SET {} WHERE id = ?", fields.join(", "));
            conn.execute(&sql, rusqlite::params_from_iter(bind_vals))?;
            let item = conn
                .query_row(
                    "SELECT * FROM snippets WHERE id = ?1",
                    params![snippet_id],
                    Self::row_to_snippet,
                )
                .optional()?;
            Ok(item)
        })
    }

    pub fn delete_snippet(&self, snippet_id: i64) -> DbResult<bool> {
        self.with_conn(|conn, _, _| {
            let changed = conn.execute("DELETE FROM snippets WHERE id = ?1", params![snippet_id])?;
            Ok(changed > 0)
        })
    }

    pub fn get_counts(&self) -> DbResult<DbCounts> {
        self.with_conn(|conn, _, _| {
            let clipboard_items: i64 =
                conn.query_row("SELECT COUNT(*) FROM clipboard_items", [], |r| r.get(0))?;
            let notes: i64 = conn.query_row("SELECT COUNT(*) FROM notes", [], |r| r.get(0))?;
            let snippets: i64 =
                conn.query_row("SELECT COUNT(*) FROM snippets", [], |r| r.get(0))?;
            Ok(DbCounts {
                clipboard_items: clipboard_items.max(0) as usize,
                notes: notes.max(0) as usize,
                snippets: snippets.max(0) as usize,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_schema_tables_and_seeding() {
        let tmp = TempDir::new().unwrap();
        let db = Database::open_at(tmp.path().join("data")).unwrap();
        let notes = db.list_notes("", "all").unwrap();
        assert!(notes.len() >= 2);
        let snippets = db.list_snippets("", "").unwrap();
        assert!(snippets.len() >= 4);
    }

    #[test]
    fn test_clipboard_dedup_and_pruning_protects_pinned() {
        let tmp = TempDir::new().unwrap();
        let db = Database::open_at(tmp.path().join("data")).unwrap();

        let a = db
            .upsert_clipboard_item("text", "hash_a", "Alpha", "", Some(1000))
            .unwrap();
        let b = db
            .upsert_clipboard_item("text", "hash_b", "Beta", "", Some(2000))
            .unwrap();
        let c = db
            .upsert_clipboard_item("text", "hash_c", "Gamma", "", Some(3000))
            .unwrap();
        assert_ne!(a.id, b.id);
        assert_ne!(b.id, c.id);

        let a2 = db
            .upsert_clipboard_item("text", "hash_a", "Alpha", "", Some(4000))
            .unwrap();
        assert_eq!(a2.id, a.id);
        assert_eq!(a2.updated_at, 4000);
        assert_eq!(db.count_clipboard_items(), 3);

        db.set_clipboard_pinned(b.id, true).unwrap();
        db.prune_clipboard_items(1, 0, Some(5000)).unwrap();
        let remaining = db.list_clipboard_items("", "all", 500).unwrap();
        let ids: HashSet<i64> = remaining.iter().map(|it| it.id).collect();
        assert!(ids.contains(&b.id));
        assert!(ids.contains(&a.id));
        assert!(!ids.contains(&c.id));

        db.prune_clipboard_items(500, 7, Some(4000 + 10 * 86_400_000))
            .unwrap();
        let remaining2 = db.list_clipboard_items("", "all", 500).unwrap();
        assert_eq!(remaining2.iter().map(|i| i.id).collect::<Vec<_>>(), vec![b.id]);
    }

    #[test]
    fn test_notes_snippets_crud_and_relocate() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("data_old");
        let dst = tmp.path().join("data_new");
        let db = Database::open_at(&src).unwrap();

        let note = db
            .create_note("会议纪要", "讨论信创适配方案", "text", "#FFF9C4", false, None)
            .unwrap();
        let updated = db
            .update_note(
                note.id,
                NoteUpdate {
                    content: Some("已确定方案".to_string()),
                    is_pinned: Some(true),
                    ..Default::default()
                },
            )
            .unwrap()
            .unwrap();
        assert!(updated.is_pinned);
        assert_eq!(updated.content, "已确定方案");

        let snip = db
            .create_snippet("统一社会信用代码", "91110000100000000X", "单位信息", 0)
            .unwrap();
        let found = db.list_snippets("", "单位信息 信用代码").unwrap();
        assert!(found.iter().any(|s| s.id == snip.id));

        fs::write(db.images_dir().join("sample.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();
        db.relocate(&dst, false).unwrap();
        assert_eq!(normalize_path(&db.data_dir()), normalize_path(&dst));
        assert!(dst.join("images").join("sample.png").is_file());
        assert!(db.get_note(note.id).unwrap().is_some());
        assert!(db.get_snippet(snip.id).unwrap().is_some());
    }
}
