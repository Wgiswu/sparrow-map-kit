//! `catalog.sqlite` 连接管理、数据库迁移与设置读写。

use crate::error::StoreError;
use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags, Transaction, params};
use rusqlite_migration::{M, Migrations};
use serde_json::Value;
use smk_core::Settings;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;
use tokio::sync::{Semaphore, oneshot};

const READER_POOL_SIZE: usize = 4;

type WriteTask = Box<dyn FnOnce(&mut Connection) + Send + 'static>;

/// Catalog 数据库连接句柄（1 个专用写线程 + 4 个只读连接池）。
#[derive(Clone)]
pub struct Catalog {
    writer: Arc<CatalogWriter>,
    readers: Arc<ReaderPool>,
}

impl std::fmt::Debug for Catalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Catalog").finish_non_exhaustive()
    }
}

struct CatalogWriter {
    tx: mpsc::Sender<WriteTask>,
}

struct ReaderPool {
    conns: Mutex<Vec<Connection>>,
    sem: Semaphore,
}

fn migrations() -> Migrations<'static> {
    Migrations::new(vec![
        M::up(
            "
            CREATE TABLE settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        ),
        M::up(
            "
            CREATE TABLE tasks (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                name TEXT NOT NULL,
                spec_json TEXT NOT NULL,
                state TEXT NOT NULL,
                total INTEGER NOT NULL DEFAULT 0,
                done INTEGER NOT NULL DEFAULT 0,
                empty INTEGER NOT NULL DEFAULT 0,
                failed INTEGER NOT NULL DEFAULT 0,
                bytes INTEGER NOT NULL DEFAULT 0,
                dataset_id TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX idx_tasks_state ON tasks(state);

            CREATE TABLE task_progress (
                task_id TEXT NOT NULL,
                z INTEGER NOT NULL,
                total INTEGER NOT NULL,
                done INTEGER NOT NULL,
                bitmap BLOB NOT NULL,
                PRIMARY KEY (task_id, z)
            ) WITHOUT ROWID;

            CREATE TABLE task_logs (
                task_id TEXT NOT NULL,
                ts INTEGER NOT NULL,
                level TEXT NOT NULL,
                msg TEXT NOT NULL
            );
            CREATE INDEX idx_task_logs ON task_logs(task_id, ts);

            CREATE TABLE datasets (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                title TEXT NOT NULL,
                path TEXT NOT NULL,
                meta_json TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE sources_user (
                id TEXT PRIMARY KEY,
                toml TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE source_favorites (
                id TEXT PRIMARY KEY
            );
            ",
        ),
    ])
}

fn configure_write_conn(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA busy_timeout = 5000;
        ",
    )?;
    Ok(())
}

fn configure_read_conn(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch(
        "
        PRAGMA foreign_keys = ON;
        PRAGMA busy_timeout = 5000;
        ",
    )?;
    Ok(())
}

impl Catalog {
    /// 打开或创建 `catalog.sqlite`，执行幂等迁移并初始化读写连接池。
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let mut write_conn = Connection::open(path)?;
        configure_write_conn(&write_conn)?;
        migrations().to_latest(&mut write_conn)?;

        let mut read_conns = Vec::with_capacity(READER_POOL_SIZE);
        for _ in 0..READER_POOL_SIZE {
            let conn = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            configure_read_conn(&conn)?;
            read_conns.push(conn);
        }

        let (tx, rx) = mpsc::channel::<WriteTask>();
        std::thread::Builder::new()
            .name("smk-catalog-writer".to_owned())
            .spawn(move || {
                let mut conn = write_conn;
                while let Ok(task) = rx.recv() {
                    task(&mut conn);
                }
            })?;

        Ok(Self {
            writer: Arc::new(CatalogWriter { tx }),
            readers: Arc::new(ReaderPool {
                conns: Mutex::new(read_conns),
                sem: Semaphore::new(READER_POOL_SIZE),
            }),
        })
    }

    /// 在专用写线程的事务中执行写入操作。
    pub async fn write<F, T>(&self, f: F) -> Result<T, StoreError>
    where
        F: FnOnce(&mut Transaction<'_>) -> Result<T, StoreError> + Send + 'static,
        T: Send + 'static,
    {
        let (resp_tx, resp_rx) = oneshot::channel();
        let boxed: WriteTask = Box::new(move |conn: &mut Connection| {
            let res = (|| {
                let mut tx = conn.transaction()?;
                let out = f(&mut tx)?;
                tx.commit()?;
                Ok(out)
            })();
            let _ = resp_tx.send(res);
        });
        self.writer
            .tx
            .send(boxed)
            .map_err(|_| StoreError::ChannelClosed)?;
        resp_rx.await.map_err(|_| StoreError::ChannelClosed)?
    }

    /// 从只读连接池借用连接并在 `spawn_blocking` 中执行读取操作。
    pub async fn read<F, T>(&self, f: F) -> Result<T, StoreError>
    where
        F: FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
        T: Send + 'static,
    {
        let permit = self
            .readers
            .sem
            .acquire()
            .await
            .map_err(|_| StoreError::ChannelClosed)?;
        let pool = Arc::clone(&self.readers);

        let res = tokio::task::spawn_blocking(move || {
            let conn = {
                let mut guard = pool.conns.lock();
                guard.pop().ok_or(StoreError::ChannelClosed)?
            };
            let out = f(&conn);
            pool.conns.lock().push(conn);
            out
        })
        .await
        .map_err(|_| StoreError::ChannelClosed)?;

        drop(permit);
        res
    }

    /// 从 `settings` 表读取并还原完整的 [`Settings`]。
    pub async fn load_settings(&self) -> Result<Settings, StoreError> {
        let rows = self
            .read(|conn| {
                let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
                let mut iter = stmt.query_map([], |row| {
                    let k: String = row.get(0)?;
                    let v: String = row.get(1)?;
                    Ok((k, v))
                })?;
                let mut out = Vec::new();
                for item in &mut iter {
                    let (k, raw) = item?;
                    if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                        out.push((k, val));
                    }
                }
                Ok(out)
            })
            .await?;

        Ok(Settings::from_flat(rows))
    }

    /// 将完整 [`Settings`] 展平并覆盖写入 `settings` 表。
    pub async fn save_settings(&self, settings: &Settings) -> Result<(), StoreError> {
        let entries = settings.flatten()?;
        self.write(move |tx| {
            tx.execute("DELETE FROM settings", [])?;
            let mut stmt = tx.prepare("INSERT INTO settings(key, value) VALUES (?1, ?2)")?;
            for (k, v) in entries {
                let json = serde_json::to_string(&v)?;
                stmt.execute(params![k, json])?;
            }
            Ok(())
        })
        .await
    }

    /// 增量修改设置：读取当前设置 → 深度合并 → 校验 → 持久化 → 返回最新设置。
    pub async fn patch_settings(&self, patch: Value) -> Result<Settings, StoreError> {
        let mut current = self.load_settings().await?;
        current.apply_patch(patch)?;
        self.save_settings(&current).await?;
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use smk_core::{ErrorCode, ThemeMode};

    #[tokio::test]
    async fn migration_is_idempotent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("catalog.sqlite");
        let c1 = Catalog::open(&db).expect("open 1");
        drop(c1);
        let c2 = Catalog::open(&db).expect("open 2");
        let settings = c2.load_settings().await.expect("load default");
        assert_eq!(settings, Settings::default());
    }

    #[tokio::test]
    async fn settings_roundtrip_and_patch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("catalog.sqlite");
        let cat = Catalog::open(&db).expect("open");

        let updated = cat
            .patch_settings(json!({
                "ui": { "theme": "dark" },
                "download": { "globalConcurrency": 64 }
            }))
            .await
            .expect("patch");
        assert_eq!(updated.ui.theme, ThemeMode::Dark);
        assert_eq!(updated.download.global_concurrency, 64);

        let reloaded = cat.load_settings().await.expect("reload");
        assert_eq!(reloaded, updated);

        let err = cat
            .patch_settings(json!({ "download": { "globalConcurrency": 1000 } }))
            .await
            .expect_err("invalid");
        let app_err: smk_core::AppError = err.into();
        assert_eq!(app_err.code, ErrorCode::InvalidArgument);
    }
}
