//! One-click ZIP backup export (WAL-safe online SQLite backup) and atomic validated restore
//! with Zip Slip protection and automatic rollback on failure.

use crate::core::app_info::{
    APP_NAME, APP_VERSION, DB_FILENAME, IMAGES_DIRNAME, normalize_path,
};
use crate::core::database::{Database, DbCounts};
use chrono::Utc;
use rusqlite::Connection;
use rusqlite::backup::Backup;
use serde::Serialize;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const REQUIRED_TABLES: &[&str] = &["clipboard_items", "notes", "snippets", "settings"];
const MANIFEST_FILENAME: &str = "manifest.json";
const MAX_ZIP_ENTRY_BYTES: u64 = 128 * 1024 * 1024; // 128 MB per entry
const MAX_ZIP_TOTAL_BYTES: u64 = 512 * 1024 * 1024; // 512 MB total (Zip Bomb defense)

#[derive(Debug, Clone)]
pub struct BackupSummary {
    pub zip_path: PathBuf,
    pub clipboard_count: usize,
    pub notes_count: usize,
    pub snippets_count: usize,
    pub image_files: usize,
}

#[derive(Serialize)]
struct Manifest {
    app: &'static str,
    version: &'static str,
    exported_at: String,
    counts: DbCounts,
}

pub fn export_backup(db: &Database, target_zip: impl AsRef<Path>) -> Result<BackupSummary, String> {
    let zip_path = normalize_path(target_zip.as_ref());
    if let Some(parent) = zip_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建备份目录：{e}"))?;
    }

    let counts = db.get_counts().map_err(|e| format!("读取数据库统计失败：{e}"))?;
    let tmp = TempDir::new().map_err(|e| format!("无法创建临时目录：{e}"))?;
    let snapshot_db = tmp.path().join(DB_FILENAME);

    // Online SQLite backup guarantees consistency even in WAL mode
    db.with_conn(|src_conn, _, _| {
        let mut dst_conn = Connection::open(&snapshot_db)?;
        {
            let backup = Backup::new(src_conn, &mut dst_conn)?;
            backup.run_to_completion(100, Duration::from_millis(5), None)?;
        }
        Ok(())
    })
    .map_err(|e| format!("数据库在线快照失败：{e}"))?;

    let manifest = Manifest {
        app: APP_NAME,
        version: APP_VERSION,
        exported_at: Utc::now().to_rfc3339(),
        counts,
    };
    let manifest_json =
        serde_json::to_string_pretty(&manifest).map_err(|e| format!("序列化清单失败：{e}"))?;

    let file = File::create(&zip_path).map_err(|e| format!("无法创建备份文件：{e}"))?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    zip.start_file(MANIFEST_FILENAME, options)
        .map_err(|e| format!("写入备份清单失败：{e}"))?;
    zip.write_all(manifest_json.as_bytes())
        .map_err(|e| format!("写入备份清单失败：{e}"))?;

    zip.start_file(DB_FILENAME, options)
        .map_err(|e| format!("写入数据库文件失败：{e}"))?;
    let mut db_f = File::open(&snapshot_db).map_err(|e| format!("读取快照失败：{e}"))?;
    io::copy(&mut db_f, &mut zip).map_err(|e| format!("写入数据库文件失败：{e}"))?;

    let mut image_count = 0usize;
    let images_dir = db.images_dir();
    if images_dir.is_dir() {
        let mut entries: Vec<PathBuf> = fs::read_dir(&images_dir)
            .map_err(|e| format!("读取图片目录失败：{e}"))?
            .filter_map(|e| e.ok().map(|de| de.path()))
            .filter(|p| p.is_file())
            .collect();
        entries.sort();

        for img_file in entries {
            if let Some(name) = img_file.file_name().and_then(|n| n.to_str()) {
                zip.start_file(format!("{IMAGES_DIRNAME}/{name}"), options)
                    .map_err(|e| format!("写入图片失败：{e}"))?;
                let mut f = File::open(&img_file).map_err(|e| format!("打开图片失败：{e}"))?;
                io::copy(&mut f, &mut zip).map_err(|e| format!("复制图片失败：{e}"))?;
                image_count += 1;
            }
        }
    }

    zip.finish().map_err(|e| format!("完成压缩包写入失败：{e}"))?;

    Ok(BackupSummary {
        zip_path,
        clipboard_count: counts.clipboard_items,
        notes_count: counts.notes,
        snippets_count: counts.snippets,
        image_files: image_count,
    })
}

fn validate_sqlite_file(db_file: &Path) -> Result<DbCounts, String> {
    let conn = Connection::open(db_file)
        .map_err(|e| format!("备份中的数据库文件已损坏或格式无效：{e}"))?;
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table'")
        .map_err(|e| format!("备份中的数据库文件已损坏或格式无效：{e}"))?;
    let tables: HashSet<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| format!("备份中的数据库文件已损坏或格式无效：{e}"))?
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|e| format!("备份中的数据库文件已损坏或格式无效：{e}"))?;

    let missing: Vec<&str> = REQUIRED_TABLES
        .iter()
        .copied()
        .filter(|t| !tables.contains(*t))
        .collect();
    if !missing.is_empty() {
        return Err(format!("备份数据库缺少必要数据表：{}", missing.join(", ")));
    }

    let clipboard_items: i64 = conn
        .query_row("SELECT COUNT(*) FROM clipboard_items", [], |r| r.get(0))
        .map_err(|e| format!("校验剪贴板表失败：{e}"))?;
    let notes: i64 = conn
        .query_row("SELECT COUNT(*) FROM notes", [], |r| r.get(0))
        .map_err(|e| format!("校验便签表失败：{e}"))?;
    let snippets: i64 = conn
        .query_row("SELECT COUNT(*) FROM snippets", [], |r| r.get(0))
        .map_err(|e| format!("校验短语表失败：{e}"))?;

    Ok(DbCounts {
        clipboard_items: clipboard_items.max(0) as usize,
        notes: notes.max(0) as usize,
        snippets: snippets.max(0) as usize,
    })
}

fn safe_extract_zip(archive: &mut ZipArchive<File>, dest_dir: &Path) -> Result<(), String> {
    let mut total_written: u64 = 0;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩包条目失败：{e}"))?;
        let raw_name = entry
            .name()
            .map_err(|e| format!("读取压缩包条目路径失败：{e}"))?
            .into_owned();
        if entry.is_dir() {
            continue;
        }
        // Reject symlinks inside ZIP archives (Unix S_IFLNK = 0o120000)
        if let Some(mode) = entry.unix_mode()
            && (mode & 0o170000) == 0o120000
        {
            return Err(format!("检测到非法压缩包符号链接条目：{raw_name}"));
        }

        // Strict Zip Slip protection
        let rel = Path::new(&raw_name);
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(format!("检测到非法压缩包路径：{raw_name}"));
        }

        let target_path = dest_dir.join(rel);
        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("解压目录创建失败：{e}"))?;
        }
        let mut out_file =
            File::create(&target_path).map_err(|e| format!("解压文件创建失败：{e}"))?;

        // Bounded read prevents Zip Bomb exhaustion even when zip header size is spoofed
        let remaining_budget = MAX_ZIP_TOTAL_BYTES.saturating_sub(total_written);
        let limit = MAX_ZIP_ENTRY_BYTES.min(remaining_budget);
        let mut limited = (&mut entry).take(limit.saturating_add(1));
        let copied = io::copy(&mut limited, &mut out_file)
            .map_err(|e| format!("解压文件内容失败：{e}"))?;
        if copied > limit {
            return Err("备份包解压体积超过安全上限（可能存在异常压缩包）".to_string());
        }
        total_written = total_written.saturating_add(copied);
    }
    Ok(())
}

fn copy_dir_files(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    if src.is_dir() {
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                fs::copy(&path, dst.join(entry.file_name()))?;
            }
        }
    }
    Ok(())
}

pub fn import_backup(db: &Database, source_zip: impl AsRef<Path>) -> Result<BackupSummary, String> {
    let zip_path = normalize_path(source_zip.as_ref());
    if !zip_path.is_file() {
        return Err(format!("备份文件不存在：{}", zip_path.display()));
    }

    let tmp = TempDir::new().map_err(|e| format!("无法创建临时目录：{e}"))?;
    let extract_dir = tmp.path().join("extracted");
    let rollback_dir = tmp.path().join("rollback");
    fs::create_dir_all(&extract_dir).map_err(|e| format!("创建临时解压目录失败：{e}"))?;
    fs::create_dir_all(&rollback_dir).map_err(|e| format!("创建回滚目录失败：{e}"))?;

    let zip_file = File::open(&zip_path).map_err(|e| format!("打开备份文件失败：{e}"))?;
    let mut archive =
        ZipArchive::new(zip_file).map_err(|_| "所选文件不是有效的 ZIP 备份包".to_string())?;
    safe_extract_zip(&mut archive, &extract_dir)?;

    let extracted_db = extract_dir.join(DB_FILENAME);
    if !extracted_db.is_file() {
        return Err(format!("备份包中未找到数据库文件 {DB_FILENAME}"));
    }

    let counts = validate_sqlite_file(&extracted_db)?;
    let extracted_images = extract_dir.join(IMAGES_DIRNAME);
    let image_count = if extracted_images.is_dir() {
        fs::read_dir(&extracted_images)
            .map(|rd| rd.filter_map(|e| e.ok()).filter(|e| e.path().is_file()).count())
            .unwrap_or(0)
    } else {
        0
    };

    db.with_exclusive_closed(|data_dir, db_path, images_dir| {
        // Snapshot existing state for rollback
        for suffix in ["", "-wal", "-shm"] {
            let existing = data_dir.join(format!("{DB_FILENAME}{suffix}"));
            if existing.is_file() {
                let _ = fs::copy(&existing, rollback_dir.join(format!("{DB_FILENAME}{suffix}")));
            }
        }
        if images_dir.is_dir() {
            let _ = copy_dir_files(images_dir, &rollback_dir.join(IMAGES_DIRNAME));
        }

        let swap_res = (|| -> io::Result<()> {
            for suffix in ["-wal", "-shm"] {
                let stale = data_dir.join(format!("{DB_FILENAME}{suffix}"));
                if stale.exists() {
                    let _ = fs::remove_file(stale);
                }
            }
            fs::copy(&extracted_db, db_path)?;
            if images_dir.exists() {
                fs::remove_dir_all(images_dir)?;
            }
            fs::create_dir_all(images_dir)?;
            if extracted_images.is_dir() {
                copy_dir_files(&extracted_images, images_dir)?;
            }
            Ok(())
        })();

        if let Err(err) = swap_res {
            // Rollback
            for suffix in ["", "-wal", "-shm"] {
                let cur = data_dir.join(format!("{DB_FILENAME}{suffix}"));
                if cur.exists() {
                    let _ = fs::remove_file(&cur);
                }
                let rb = rollback_dir.join(format!("{DB_FILENAME}{suffix}"));
                if rb.is_file() {
                    let _ = fs::copy(&rb, &cur);
                }
            }
            let _ = fs::remove_dir_all(images_dir);
            let rb_imgs = rollback_dir.join(IMAGES_DIRNAME);
            if rb_imgs.is_dir() {
                let _ = copy_dir_files(&rb_imgs, images_dir);
            } else {
                let _ = fs::create_dir_all(images_dir);
            }
            return Err(err.into());
        }

        Ok(())
    })
    .map_err(|e| format!("导入备份失败（已自动回滚原数据）：{e}"))?;

    Ok(BackupSummary {
        zip_path,
        clipboard_count: counts.clipboard_items,
        notes_count: counts.notes,
        snippets_count: counts.snippets,
        image_files: image_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::clipboard_manager::{ClipboardManager, ClipboardPayload};

    #[test]
    fn test_export_and_import_backup_roundtrip() {
        let tmp = TempDir::new().unwrap();
        let src_db = Database::open_at(tmp.path().join("src_data")).unwrap();
        let src_mgr = ClipboardManager::new(src_db.clone());

        src_mgr.ingest_payload(
            ClipboardPayload::Text("公文备份测试内容".into()),
            false,
            None,
        );
        src_mgr.ingest_payload(
            ClipboardPayload::Image {
                png_bytes: b"\x89PNG\r\n\x1a\nimgdata".to_vec(),
                width: 10,
                height: 10,
            },
            false,
            None,
        );
        src_db
            .create_note("重要备忘", "离线备份不可丢", "text", "#FFF9C4", false, None)
            .unwrap();
        src_db
            .create_snippet("测试短语", "批准执行", "测试组", 0)
            .unwrap();

        let backup_zip = tmp.path().join("out").join("backup.zip");
        let exp = export_backup(&src_db, &backup_zip).unwrap();
        assert!(backup_zip.is_file());
        assert_eq!(exp.clipboard_count, 2);
        assert_eq!(exp.image_files, 1);

        let dst_db = Database::open_at(tmp.path().join("dst_data")).unwrap();
        let imp = import_backup(&dst_db, &backup_zip).unwrap();
        assert_eq!(imp.clipboard_count, 2);
        assert_eq!(imp.image_files, 1);

        let texts: Vec<String> = dst_db
            .list_clipboard_items("", "all", 100)
            .unwrap()
            .into_iter()
            .map(|it| it.text_content)
            .collect();
        assert!(texts.contains(&"公文备份测试内容".to_string()));
        assert!(dst_db
            .list_notes("", "all")
            .unwrap()
            .iter()
            .any(|n| n.title == "重要备忘"));
        assert!(dst_db
            .list_snippets("", "")
            .unwrap()
            .iter()
            .any(|s| s.title == "测试短语"));
    }

    #[test]
    fn test_import_rejects_zip_slip_and_corrupt_db() {
        let tmp = TempDir::new().unwrap();
        let db = Database::open_at(tmp.path().join("safe_data")).unwrap();
        db.create_note("保留便签", "不能损坏", "text", "#FFF9C4", false, None)
            .unwrap();

        // Zip Slip attempt
        let evil_zip = tmp.path().join("evil.zip");
        {
            let f = File::create(&evil_zip).unwrap();
            let mut zw = ZipWriter::new(f);
            zw.start_file("../../escaped.txt", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"bad").unwrap();
            zw.finish().unwrap();
        }
        let err = import_backup(&db, &evil_zip).unwrap_err();
        assert!(err.contains("非法压缩包路径"), "got: {err}");

        // Corrupt SQLite
        let bad_zip = tmp.path().join("bad_db.zip");
        {
            let f = File::create(&bad_zip).unwrap();
            let mut zw = ZipWriter::new(f);
            zw.start_file(DB_FILENAME, SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"not a sqlite file").unwrap();
            zw.finish().unwrap();
        }
        assert!(import_backup(&db, &bad_zip).is_err());

        assert!(db
            .list_notes("", "all")
            .unwrap()
            .iter()
            .any(|n| n.title == "保留便签"));
    }
}
