use crate::config::AppConfig;
use crate::model::CachedClip;
use rusqlite::{params, Connection};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct CacheManager {
    conn: Mutex<Connection>,
    max_cache_bytes: u64,
}

impl CacheManager {
    pub fn open(max_cache_mb: u64) -> Result<Self, String> {
        fs::create_dir_all(AppConfig::clips_cache_dir()).map_err(|e| e.to_string())?;
        fs::create_dir_all(AppConfig::pinned_clips_dir()).map_err(|e| e.to_string())?;
        fs::create_dir_all(AppConfig::thumbs_cache_dir()).map_err(|e| e.to_string())?;

        let conn = Connection::open(AppConfig::db_path()).map_err(|e| e.to_string())?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            CREATE TABLE IF NOT EXISTS cached_clips (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                source_name TEXT NOT NULL,
                category TEXT NOT NULL,
                file_path TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                start_secs REAL NOT NULL,
                end_secs REAL NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS search_history (
                query TEXT PRIMARY KEY,
                category TEXT NOT NULL,
                last_used INTEGER NOT NULL
            );
            ",
        )
        .map_err(|e| e.to_string())?;

        Ok(Self {
            conn: Mutex::new(conn),
            max_cache_bytes: max_cache_mb.saturating_mul(1024 * 1024),
        })
    }

    pub fn record_search(&self, query: &str, category: &str) {
        let now = unix_now();
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT INTO search_history (query, category, last_used) VALUES (?1, ?2, ?3)
                 ON CONFLICT(query) DO UPDATE SET category = excluded.category, last_used = excluded.last_used",
                params![query, category, now],
            );
        }
    }

    #[allow(dead_code)]
    pub fn recent_searches(&self, limit: usize) -> Vec<(String, String)> {
        let Ok(conn) = self.conn.lock() else {
            return vec![];
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT query, category FROM search_history ORDER BY last_used DESC LIMIT ?1",
        ) else {
            return vec![];
        };
        let Ok(rows) = stmt.query_map(params![limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) else {
            return vec![];
        };
        rows.flatten().collect()
    }

    pub fn register_clip(&self, clip: CachedClip) -> Result<(), String> {
        {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT OR REPLACE INTO cached_clips
                 (id, title, source_name, category, file_path, size_bytes, start_secs, end_secs, pinned, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    clip.id,
                    clip.title,
                    clip.source_name,
                    clip.category,
                    clip.file_path.to_string_lossy().to_string(),
                    clip.size_bytes as i64,
                    clip.start_secs,
                    clip.end_secs,
                    if clip.pinned { 1 } else { 0 },
                    clip.created_at
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        self.prune_if_needed();
        Ok(())
    }

    pub fn list_clips(&self) -> Vec<CachedClip> {
        let Ok(conn) = self.conn.lock() else {
            return vec![];
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, title, source_name, category, file_path, size_bytes, start_secs, end_secs, pinned, created_at
             FROM cached_clips
             ORDER BY pinned DESC, created_at DESC",
        ) else {
            return vec![];
        };
        let Ok(rows) = stmt.query_map([], |r| {
            let path = PathBuf::from(r.get::<_, String>(4)?);
            Ok(CachedClip {
                id: r.get(0)?,
                title: r.get(1)?,
                source_name: r.get(2)?,
                category: r.get(3)?,
                file_path: path,
                size_bytes: r.get::<_, i64>(5)?.max(0) as u64,
                start_secs: r.get(6)?,
                end_secs: r.get(7)?,
                pinned: r.get::<_, i64>(8)? != 0,
                created_at: r.get(9)?,
            })
        }) else {
            return vec![];
        };
        rows.flatten().filter(|c| c.file_path.exists()).collect()
    }

    #[allow(dead_code)]
    pub fn toggle_pin(&self, id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let row: (String, i64) = conn
            .query_row(
                "SELECT file_path, pinned FROM cached_clips WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| e.to_string())?;

        let old_path = PathBuf::from(&row.0);
        let new_pinned = row.1 == 0;
        let fname = old_path
            .file_name()
            .ok_or_else(|| "invalid path".to_string())?;
        let target_dir = if new_pinned {
            AppConfig::pinned_clips_dir()
        } else {
            AppConfig::clips_cache_dir()
        };
        let _ = fs::create_dir_all(&target_dir);
        let new_path = target_dir.join(fname);

        let final_path = if old_path.exists() && old_path != new_path {
            if fs::rename(&old_path, &new_path).is_ok() {
                new_path
            } else if fs::copy(&old_path, &new_path).is_ok() {
                let _ = fs::remove_file(&old_path);
                new_path
            } else {
                old_path
            }
        } else {
            old_path
        };

        conn.execute(
            "UPDATE cached_clips SET pinned = ?1, file_path = ?2 WHERE id = ?3",
            params![
                if new_pinned { 1 } else { 0 },
                final_path.to_string_lossy().to_string(),
                id
            ],
        )
        .map_err(|e| e.to_string())?;

        Ok(new_pinned)
    }

    pub fn delete_clip(&self, id: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        if let Ok(path_str) = conn.query_row::<String, _, _>(
            "SELECT file_path FROM cached_clips WHERE id = ?1",
            params![id],
            |r| r.get(0),
        ) {
            let _ = fs::remove_file(path_str);
        }
        conn.execute("DELETE FROM cached_clips WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn cache_usage_bytes(&self) -> (u64, u64) {
        let clips = self.list_clips();
        let temp_bytes: u64 = clips.iter().filter(|c| !c.pinned).map(|c| c.size_bytes).sum();
        let pinned_bytes: u64 = clips.iter().filter(|c| c.pinned).map(|c| c.size_bytes).sum();
        (temp_bytes, pinned_bytes)
    }

    pub fn prune_if_needed(&self) {
        let Ok(conn) = self.conn.lock() else {
            return;
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, file_path, size_bytes FROM cached_clips WHERE pinned = 0 ORDER BY created_at ASC",
        ) else {
            return;
        };
        let items: Vec<(String, String, u64)> = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?.max(0) as u64,
                ))
            })
            .ok()
            .map(|iter| iter.flatten().collect())
            .unwrap_or_default();

        let mut total: u64 = items.iter().map(|x| x.2).sum();
        for (id, path, size) in items {
            if total <= self.max_cache_bytes {
                break;
            }
            let _ = fs::remove_file(&path);
            let _ = conn.execute("DELETE FROM cached_clips WHERE id = ?1", params![id]);
            total = total.saturating_sub(size);
        }
    }
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
