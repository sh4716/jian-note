//! Clipboard business logic: SHA256 deduplication, image storage, pruning, and search.

use crate::core::app_info::IMAGES_DIRNAME;
use crate::core::database::{ClipboardItem, Database};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardPayload {
    Text(String),
    Image {
        png_bytes: Vec<u8>,
        width: u32,
        height: u32,
    },
    Files(Vec<String>),
}

impl ClipboardPayload {
    pub fn content_hash(&self) -> String {
        match self {
            ClipboardPayload::Text(t) => compute_text_hash(t),
            ClipboardPayload::Image { png_bytes, .. } => compute_image_hash(png_bytes),
            ClipboardPayload::Files(paths) => compute_files_hash(paths),
        }
    }
}

pub fn compute_text_hash(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"text:");
    h.update(text.as_bytes());
    hex::encode(h.finalize())
}

pub fn compute_image_hash(image_bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b"image:");
    h.update(image_bytes);
    hex::encode(h.finalize())
}

pub fn compute_files_hash(file_paths: &[String]) -> String {
    let normalized = serde_json::to_string(file_paths).unwrap_or_else(|_| "[]".to_string());
    let mut h = Sha256::new();
    h.update(b"file:");
    h.update(normalized.as_bytes());
    hex::encode(h.finalize())
}

pub fn parse_png_dimensions(png_bytes: &[u8]) -> (u32, u32) {
    if png_bytes.len() >= 24 && &png_bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes([png_bytes[16], png_bytes[17], png_bytes[18], png_bytes[19]]);
        let h = u32::from_be_bytes([png_bytes[20], png_bytes[21], png_bytes[22], png_bytes[23]]);
        return (w, h);
    }
    (0, 0)
}

#[derive(Default)]
struct ManagerState {
    paused: bool,
    suppressed_hash: Option<String>,
}

/// Core clipboard engine decoupled from UI widgets.
#[derive(Clone)]
pub struct ClipboardManager {
    pub db: Database,
    state: Arc<Mutex<ManagerState>>,
}

impl ClipboardManager {
    pub fn new(db: Database) -> Self {
        Self {
            db,
            state: Arc::new(Mutex::new(ManagerState::default())),
        }
    }

    pub fn is_paused(&self) -> bool {
        self.state.lock().unwrap().paused
    }

    pub fn set_paused(&self, paused: bool) {
        self.state.lock().unwrap().paused = paused;
    }

    /// Avoid redundant processing when our own UI copies an item back.
    pub fn suppress_next_hash(&self, content_hash: String) {
        self.state.lock().unwrap().suppressed_hash = Some(content_hash);
    }

    pub fn ingest_payload(
        &self,
        payload: ClipboardPayload,
        force: bool,
        timestamp_ms: Option<i64>,
    ) -> Option<ClipboardItem> {
        {
            let st = self.state.lock().unwrap();
            if st.paused && !force {
                return None;
            }
        }

        let item = match payload {
            ClipboardPayload::Text(text) => {
                if text.trim().is_empty() {
                    return None;
                }
                let content_hash = compute_text_hash(&text);
                if self.consume_if_suppressed(&content_hash) {
                    return None;
                }
                self.db
                    .upsert_clipboard_item("text", &content_hash, &text, "", timestamp_ms)
                    .ok()?
            }
            ClipboardPayload::Files(raw_paths) => {
                let paths: Vec<String> = raw_paths
                    .into_iter()
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect();
                if paths.is_empty() {
                    return None;
                }
                let json_paths = serde_json::to_string(&paths).ok()?;
                let content_hash = compute_files_hash(&paths);
                if self.consume_if_suppressed(&content_hash) {
                    return None;
                }
                self.db
                    .upsert_clipboard_item("file", &content_hash, &json_paths, "", timestamp_ms)
                    .ok()?
            }
            ClipboardPayload::Image {
                png_bytes,
                width,
                height,
            } => {
                if png_bytes.is_empty() {
                    return None;
                }
                let content_hash = compute_image_hash(&png_bytes);
                if self.consume_if_suppressed(&content_hash) {
                    return None;
                }
                let rel_path = format!("{IMAGES_DIRNAME}/{}.png", &content_hash[..20]);
                let abs_path = self.db.data_dir().join(&rel_path);
                if let Some(parent) = abs_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if !abs_path.exists() {
                    fs::write(&abs_path, &png_bytes).ok()?;
                }
                let (w, h) = if width > 0 && height > 0 {
                    (width, height)
                } else {
                    parse_png_dimensions(&png_bytes)
                };
                let meta_desc = if w > 0 && h > 0 {
                    format!("图片 {w}×{h}")
                } else {
                    "剪贴板图片".to_string()
                };
                self.db
                    .upsert_clipboard_item("image", &content_hash, &meta_desc, &rel_path, timestamp_ms)
                    .ok()?
            }
        };

        self.apply_retention_policy(timestamp_ms);
        Some(item)
    }

    fn consume_if_suppressed(&self, hash: &str) -> bool {
        let mut st = self.state.lock().unwrap();
        if st.suppressed_hash.as_deref() == Some(hash) {
            st.suppressed_hash = None;
            return true;
        }
        false
    }

    pub fn apply_retention_policy(&self, now_timestamp_ms: Option<i64>) -> usize {
        let max_items = self.db.get_int_setting("max_history_items", 500).max(0) as usize;
        let expire_days = self.db.get_int_setting("expire_days", 0).max(0) as usize;
        match self
            .db
            .prune_clipboard_items(max_items, expire_days, now_timestamp_ms)
        {
            Ok(orphans) => {
                let count = orphans.len();
                self.remove_image_files(&orphans);
                count
            }
            Err(_) => 0,
        }
    }

    pub fn list_items(&self, search: &str, filter_type: &str) -> Vec<ClipboardItem> {
        let max_items = self.db.get_int_setting("max_history_items", 500).max(100) as usize;
        self.db
            .list_clipboard_items(search, filter_type, max_items + 200)
            .unwrap_or_default()
    }

    pub fn toggle_pin(&self, item_id: i64) -> Option<bool> {
        let item = self.db.get_clipboard_item(item_id).ok().flatten()?;
        let new_state = !item.is_pinned;
        self.db.set_clipboard_pinned(item_id, new_state).ok()?;
        Some(new_state)
    }

    pub fn delete_item(&self, item_id: i64) -> bool {
        if let Ok(Some(orphan)) = self.db.delete_clipboard_item(item_id) {
            self.remove_image_files(&[orphan]);
        }
        true
    }

    pub fn clear_unpinned(&self) {
        if let Ok(orphans) = self.db.clear_unpinned_clipboard() {
            self.remove_image_files(&orphans);
        }
    }

    pub fn get_image_abs_path(&self, item: &ClipboardItem) -> Option<PathBuf> {
        if item.image_path.is_empty() {
            return None;
        }
        Some(self.db.data_dir().join(&item.image_path))
    }

    fn remove_image_files(&self, rel_paths: &[String]) {
        let data_dir = self.db.data_dir();
        for rel in rel_paths {
            let p = data_dir.join(rel);
            if let (Ok(canon_p), Ok(canon_root)) = (fs::canonicalize(&p), fs::canonicalize(&data_dir))
                && canon_p.is_file()
                && canon_p.starts_with(&canon_root)
            {
                let _ = fs::remove_file(canon_p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_clipboard_manager_text_image_file_and_cleanup() {
        let tmp = TempDir::new().unwrap();
        let db = Database::open_at(tmp.path().join("data")).unwrap();
        let mgr = ClipboardManager::new(db);

        assert!(mgr
            .ingest_payload(ClipboardPayload::Text("   \n\t ".into()), false, None)
            .is_none());
        let t1 = mgr
            .ingest_payload(
                ClipboardPayload::Text("关于加强信息安全的通知".into()),
                false,
                Some(1000),
            )
            .unwrap();
        let t1_dup = mgr
            .ingest_payload(
                ClipboardPayload::Text("关于加强信息安全的通知".into()),
                false,
                Some(2000),
            )
            .unwrap();
        assert_eq!(t1_dup.id, t1.id);
        assert_eq!(t1_dup.updated_at, 2000);

        let mut png_bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        png_bytes.extend_from_slice(&[0u8; 32]);
        let img_item = mgr
            .ingest_payload(
                ClipboardPayload::Image {
                    png_bytes,
                    width: 800,
                    height: 600,
                },
                false,
                Some(3000),
            )
            .unwrap();
        assert!(img_item.image_path.starts_with("images/"));
        let img_file = mgr.get_image_abs_path(&img_item).unwrap();
        assert!(img_file.is_file());

        let file_item = mgr
            .ingest_payload(
                ClipboardPayload::Files(vec![
                    "/home/kylin/公文.ofd".into(),
                    "/home/kylin/附件.pdf".into(),
                ]),
                false,
                Some(4000),
            )
            .unwrap();
        assert_eq!(file_item.content_type, "file");

        mgr.set_paused(true);
        assert!(mgr
            .ingest_payload(ClipboardPayload::Text("隐私密码123456".into()), false, None)
            .is_none());
        mgr.set_paused(false);

        mgr.suppress_next_hash(t1.content_hash.clone());
        assert!(mgr
            .ingest_payload(
                ClipboardPayload::Text("关于加强信息安全的通知".into()),
                false,
                None,
            )
            .is_none());

        mgr.delete_item(img_item.id);
        assert!(!img_file.exists());
    }
}
