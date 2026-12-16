//! MBTiles 文件创建、批量写入线程、读取器、位图重建与元数据收尾。

use crate::error::StoreError;
use bytes::Bytes;
use roaring::RoaringTreemap;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use smk_geo::RowSpans;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc as tokio_mpsc, oneshot};
use xxhash_rust::xxh3::xxh3_128;

const BATCH_LIMIT: usize = 1000;
const BATCH_INTERVAL: Duration = Duration::from_millis(250);

/// 打开已有 MBTiles 的模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MbtilesMode {
    /// 只读模式（兼容只含标准 `tiles` 表的外部 MBTiles）
    ReadOnly,
    /// 读写模式
    ReadWrite,
}

/// 新建 MBTiles 时的初始元数据。
#[derive(Debug, Clone)]
pub struct InitMeta {
    /// 数据集名称
    pub name: String,
    /// 声明格式（`png` / `jpg` / `webp`）
    pub format: String,
    /// 版权归属
    pub attribution: String,
    /// 图源 ID
    pub source_id: String,
    /// 坐标基准文本
    pub datum: String,
    /// `AreaSpec` JSON
    pub area_json: String,
    /// `TileTaskSpec` JSON
    pub spec_json: String,
    /// 创建时间戳（ms）
    pub created_at: i64,
}

/// 任务收尾写入的汇总元数据。
#[derive(Debug, Clone)]
pub struct FinalMeta {
    /// WGS84 外包框 `[w, s, e, n]`
    pub bounds: Option<[f64; 4]>,
    /// 默认中心 `(lng, lat, z)`
    pub center: Option<(f64, f64, u8)>,
    /// 最小缩放级别
    pub min_zoom: Option<u8>,
    /// 最大缩放级别
    pub max_zoom: Option<u8>,
    /// 主格式（`png` / `jpg` / `webp`）
    pub format: String,
    /// 是否包含多种混合格式
    pub mixed: bool,
}

/// 单个瓦片键（含 `RowSpans` 线性下标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileKey {
    /// 缩放级别
    pub z: u8,
    /// 列号
    pub x: u32,
    /// XYZ 行号
    pub y: u32,
    /// `RowSpans` 中的线性下标
    pub idx: u64,
}

/// 待写入的瓦片数据。
#[derive(Debug, Clone)]
pub struct TileWrite {
    /// 缩放级别
    pub z: u8,
    /// 列号
    pub x: u32,
    /// XYZ 行号
    pub y: u32,
    /// `RowSpans` 中的线性下标
    pub idx: u64,
    /// 原始编码字节
    pub data: Bytes,
    /// xxh3-128 哈希（16 字节大端序）
    pub hash: [u8; 16],
}

/// 写入线程向进度跟踪器反馈的已提交批次。
#[derive(Debug, Clone)]
pub struct Committed {
    /// 已持久化完成的 `(z, idx)` 列表（包含成功瓦片与空瓦片）
    pub done: Vec<(u8, u64)>,
    /// 本批中的空瓦片数量
    pub empty_count: u64,
    /// 本批新写入的瓦片字节数
    pub bytes: u64,
}

/// 发送给 `MbtilesWriter` 的消息。
pub enum WriterMsg {
    /// 写入一批瓦片
    Tiles(Vec<TileWrite>),
    /// 写入一批空瓦片
    Empty(Vec<TileKey>),
    /// 记录一批失败瓦片
    Failed(Vec<(TileKey, u32, String)>),
    /// 刷盘并等待确认
    Flush(oneshot::Sender<()>),
    /// 刷盘并关闭线程
    Close(oneshot::Sender<()>),
}

/// 失败瓦片记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct FailedTileRecord {
    /// 缩放级别
    pub z: u8,
    /// 列号
    pub x: u32,
    /// XYZ 行号
    pub y: u32,
    /// 尝试次数
    pub attempts: u32,
    /// 最近错误描述
    pub last_error: String,
}

/// 计算字节数组的 xxh3-128 大端序 16 字节哈希。
#[must_use]
pub fn xxh3_hash128(data: &[u8]) -> [u8; 16] {
    xxh3_128(data).to_be_bytes()
}

/// 计算瓦片数据的 `"xxh3:<32位十六进制>"` 格式字符串。
#[must_use]
pub fn format_xxh3_hex(hash: &[u8; 16]) -> String {
    let mut out = String::with_capacity(5 + 32);
    out.push_str("xxh3:");
    for b in hash {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// XYZ 行号转为 MBTiles TMS 行号。
#[must_use]
pub fn xyz_to_tms(z: u8, y: u32) -> u32 {
    let n = 1u32.checked_shl(u32::from(z)).unwrap_or(0);
    n.saturating_sub(1).saturating_sub(y)
}

/// 创建新的 MBTiles 文件并初始化表结构与元数据。
pub fn create_mbtiles(path: &Path, init: &InitMeta) -> Result<(), StoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "
        PRAGMA page_size = 32768;
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA mmap_size = 268435456;
        PRAGMA cache_size = -65536;

        CREATE TABLE IF NOT EXISTS metadata (name TEXT PRIMARY KEY, value TEXT);
        CREATE TABLE IF NOT EXISTS images (
            tile_id BLOB PRIMARY KEY,
            tile_data BLOB NOT NULL
        ) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS map (
            zoom_level INTEGER NOT NULL,
            tile_column INTEGER NOT NULL,
            tile_row INTEGER NOT NULL,
            tile_id BLOB NOT NULL,
            PRIMARY KEY (zoom_level, tile_column, tile_row)
        ) WITHOUT ROWID;
        CREATE VIEW IF NOT EXISTS tiles AS
            SELECT map.zoom_level AS zoom_level,
                   map.tile_column AS tile_column,
                   map.tile_row AS tile_row,
                   images.tile_data AS tile_data
            FROM map JOIN images ON images.tile_id = map.tile_id;
        CREATE TABLE IF NOT EXISTS smk_empty (
            z INTEGER, x INTEGER, y INTEGER,
            PRIMARY KEY (z, x, y)
        ) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS smk_failed (
            z INTEGER, x INTEGER, y INTEGER,
            attempts INTEGER NOT NULL,
            last_error TEXT NOT NULL,
            PRIMARY KEY (z, x, y)
        ) WITHOUT ROWID;
        ",
    )?;

    let mut stmt = conn.prepare("INSERT OR REPLACE INTO metadata(name, value) VALUES (?1, ?2)")?;
    let pairs = [
        ("name", init.name.as_str()),
        ("format", init.format.as_str()),
        ("type", "baselayer"),
        ("version", "1.0"),
        ("attribution", init.attribution.as_str()),
        ("smk:source", init.source_id.as_str()),
        ("smk:datum", init.datum.as_str()),
        ("smk:area", init.area_json.as_str()),
        ("smk:spec", init.spec_json.as_str()),
    ];
    for (k, v) in pairs {
        stmt.execute(params![k, v])?;
    }
    stmt.execute(params!["smk:created", init.created_at.to_string()])?;
    Ok(())
}

/// 异步 MBTiles 批量写入器句柄。
#[derive(Clone)]
pub struct MbtilesWriter {
    tx: mpsc::Sender<WriterMsg>,
}

impl std::fmt::Debug for MbtilesWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MbtilesWriter").finish_non_exhaustive()
    }
}

impl MbtilesWriter {
    /// 发送写入消息。
    pub fn send(&self, msg: WriterMsg) -> Result<(), StoreError> {
        self.tx.send(msg).map_err(|_| StoreError::ChannelClosed)
    }

    /// 刷新已排队的数据并等待事务提交完成。
    pub async fn flush(&self) -> Result<(), StoreError> {
        let (tx, rx) = oneshot::channel();
        self.send(WriterMsg::Flush(tx))?;
        rx.await.map_err(|_| StoreError::ChannelClosed)
    }

    /// 刷盘并关闭写入线程。
    pub async fn close(&self) -> Result<(), StoreError> {
        let (tx, rx) = oneshot::channel();
        self.send(WriterMsg::Close(tx))?;
        rx.await.map_err(|_| StoreError::ChannelClosed)
    }
}

/// 打开可写 MBTiles 并启动专用写入线程，同时返回 `Committed` 通知通道。
pub fn open_mbtiles_writer(
    path: &Path,
) -> Result<(MbtilesWriter, tokio_mpsc::UnboundedReceiver<Committed>), StoreError> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA mmap_size = 268435456;
        PRAGMA cache_size = -65536;
        PRAGMA busy_timeout = 5000;
        ",
    )?;
    ensure_smk_tables(&conn)?;

    let (tx, rx) = mpsc::channel::<WriterMsg>();
    let (commit_tx, commit_rx) = tokio_mpsc::unbounded_channel();

    std::thread::Builder::new()
        .name("smk-mbtiles-writer".to_owned())
        .spawn(move || {
            run_writer_loop(conn, &rx, &commit_tx);
        })?;

    Ok((MbtilesWriter { tx }, commit_rx))
}

fn ensure_smk_tables(conn: &Connection) -> Result<(), StoreError> {
    let has_map: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type IN ('table','view') AND name IN ('map','tiles'))",
        [],
        |r| r.get(0),
    )?;
    if !has_map {
        return Err(StoreError::InvalidMbtiles(
            "缺少 map 或 tiles 表".to_owned(),
        ));
    }
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS smk_empty (
            z INTEGER, x INTEGER, y INTEGER,
            PRIMARY KEY (z, x, y)
        ) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS smk_failed (
            z INTEGER, x INTEGER, y INTEGER,
            attempts INTEGER NOT NULL,
            last_error TEXT NOT NULL,
            PRIMARY KEY (z, x, y)
        ) WITHOUT ROWID;
        ",
    )?;
    Ok(())
}

struct PendingBatch {
    tiles: Vec<TileWrite>,
    empties: Vec<TileKey>,
    failed: Vec<(TileKey, u32, String)>,
    last_flush: Instant,
}

impl PendingBatch {
    fn new() -> Self {
        Self {
            tiles: Vec::with_capacity(BATCH_LIMIT),
            empties: Vec::with_capacity(BATCH_LIMIT),
            failed: Vec::new(),
            last_flush: Instant::now(),
        }
    }

    fn total_len(&self) -> usize {
        self.tiles.len() + self.empties.len() + self.failed.len()
    }
}

fn run_writer_loop(
    mut conn: Connection,
    rx: &mpsc::Receiver<WriterMsg>,
    commit_tx: &tokio_mpsc::UnboundedSender<Committed>,
) {
    let mut batch = PendingBatch::new();

    loop {
        let timeout = BATCH_INTERVAL.saturating_sub(batch.last_flush.elapsed());
        match rx.recv_timeout(timeout) {
            Ok(WriterMsg::Tiles(v)) => {
                batch.tiles.extend(v);
                if batch.total_len() >= BATCH_LIMIT {
                    flush_batch(&mut conn, &mut batch, commit_tx);
                }
            }
            Ok(WriterMsg::Empty(v)) => {
                batch.empties.extend(v);
                if batch.total_len() >= BATCH_LIMIT {
                    flush_batch(&mut conn, &mut batch, commit_tx);
                }
            }
            Ok(WriterMsg::Failed(v)) => {
                batch.failed.extend(v);
                if batch.total_len() >= BATCH_LIMIT {
                    flush_batch(&mut conn, &mut batch, commit_tx);
                }
            }
            Ok(WriterMsg::Flush(ack)) => {
                flush_batch(&mut conn, &mut batch, commit_tx);
                let _ = ack.send(());
            }
            Ok(WriterMsg::Close(ack)) => {
                flush_batch(&mut conn, &mut batch, commit_tx);
                let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
                let _ = ack.send(());
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if batch.total_len() > 0 {
                    flush_batch(&mut conn, &mut batch, commit_tx);
                } else {
                    batch.last_flush = Instant::now();
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                flush_batch(&mut conn, &mut batch, commit_tx);
                break;
            }
        }
    }
}

fn flush_batch(
    conn: &mut Connection,
    batch: &mut PendingBatch,
    commit_tx: &tokio_mpsc::UnboundedSender<Committed>,
) {
    if batch.total_len() == 0 {
        batch.last_flush = Instant::now();
        return;
    }

    let mut committed_done = Vec::with_capacity(batch.tiles.len() + batch.empties.len());
    let mut committed_bytes = 0u64;
    let empty_count = batch.empties.len() as u64;

    let res: Result<(), rusqlite::Error> = (|| {
        let tx = conn.transaction()?;
        {
            let mut stmt_img = tx.prepare_cached(
                "INSERT OR IGNORE INTO images(tile_id, tile_data) VALUES (?1, ?2)",
            )?;
            let mut stmt_map = tx.prepare_cached(
                "INSERT OR REPLACE INTO map(zoom_level, tile_column, tile_row, tile_id) VALUES (?1, ?2, ?3, ?4)",
            )?;
            let mut stmt_del_fail =
                tx.prepare_cached("DELETE FROM smk_failed WHERE z=?1 AND x=?2 AND y=?3")?;
            let mut stmt_empty =
                tx.prepare_cached("INSERT OR IGNORE INTO smk_empty(z, x, y) VALUES (?1, ?2, ?3)")?;
            let mut stmt_fail = tx.prepare_cached(
                "INSERT OR REPLACE INTO smk_failed(z, x, y, attempts, last_error) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;

            for t in &batch.tiles {
                let tms_y = xyz_to_tms(t.z, t.y);
                stmt_img.execute(params![&t.hash[..], t.data.as_ref()])?;
                stmt_map.execute(params![t.z, t.x, tms_y, &t.hash[..]])?;
                stmt_del_fail.execute(params![t.z, t.x, t.y])?;
                committed_done.push((t.z, t.idx));
                committed_bytes += t.data.len() as u64;
            }

            for k in &batch.empties {
                stmt_empty.execute(params![k.z, k.x, k.y])?;
                stmt_del_fail.execute(params![k.z, k.x, k.y])?;
                committed_done.push((k.z, k.idx));
            }

            for (k, attempts, err) in &batch.failed {
                stmt_fail.execute(params![k.z, k.x, k.y, attempts, err])?;
            }
        }
        tx.commit()?;
        Ok(())
    })();

    match res {
        Ok(()) => {
            if !committed_done.is_empty() || empty_count > 0 {
                let _ = commit_tx.send(Committed {
                    done: committed_done,
                    empty_count,
                    bytes: committed_bytes,
                });
            }
        }
        Err(e) => {
            tracing::error!(error = %e, "MBTiles 批量事务提交失败");
        }
    }

    batch.tiles.clear();
    batch.empties.clear();
    batch.failed.clear();
    batch.last_flush = Instant::now();
}

/// 同步 MBTiles 读取器（支持只读外部标准 MBTiles）。
pub struct MbtilesReader {
    conn: Connection,
    has_smk_empty: bool,
    has_smk_failed: bool,
    has_map_images: bool,
}

impl std::fmt::Debug for MbtilesReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MbtilesReader").finish_non_exhaustive()
    }
}

/// 打开 [`MbtilesReader`]。
pub fn open_mbtiles_reader(path: &Path, mode: MbtilesMode) -> Result<MbtilesReader, StoreError> {
    let conn = match mode {
        MbtilesMode::ReadOnly => Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?,
        MbtilesMode::ReadWrite => Connection::open(path)?,
    };
    conn.execute_batch("PRAGMA busy_timeout = 5000;")?;

    let has_tiles: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type IN ('table','view') AND name='tiles')",
        [],
        |r| r.get(0),
    )?;
    let has_map: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='map')",
        [],
        |r| r.get(0),
    )?;
    let has_images: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='images')",
        [],
        |r| r.get(0),
    )?;
    if !(has_tiles || (has_map && has_images)) {
        return Err(StoreError::InvalidMbtiles(
            "文件不包含 tiles 或 map/images 表".to_owned(),
        ));
    }

    let has_smk_empty: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='smk_empty')",
        [],
        |r| r.get(0),
    )?;
    let has_smk_failed: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='smk_failed')",
        [],
        |r| r.get(0),
    )?;

    Ok(MbtilesReader {
        conn,
        has_smk_empty,
        has_smk_failed,
        has_map_images: has_map && has_images,
    })
}

impl MbtilesReader {
    /// 读取指定 XYZ 瓦片数据。
    pub fn get(&self, z: u8, x: u32, y: u32) -> Result<Option<Bytes>, StoreError> {
        let tms_y = xyz_to_tms(z, y);
        let sql = if self.has_map_images {
            "SELECT images.tile_data FROM map JOIN images ON images.tile_id = map.tile_id WHERE map.zoom_level=?1 AND map.tile_column=?2 AND map.tile_row=?3"
        } else {
            "SELECT tile_data FROM tiles WHERE zoom_level=?1 AND tile_column=?2 AND tile_row=?3"
        };
        let data: Option<Vec<u8>> = self
            .conn
            .query_row(sql, params![z, x, tms_y], |r| r.get(0))
            .optional()?;
        Ok(data.map(Bytes::from))
    }

    /// 判断瓦片是否已被标记为空瓦片。
    pub fn is_empty(&self, z: u8, x: u32, y: u32) -> Result<bool, StoreError> {
        if !self.has_smk_empty {
            return Ok(false);
        }
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM smk_empty WHERE z=?1 AND x=?2 AND y=?3)",
            params![z, x, y],
            |r| r.get(0),
        )?;
        Ok(exists)
    }

    /// 列出已存在瓦片的全部缩放级别（升序）。
    pub fn zooms(&self) -> Result<Vec<u8>, StoreError> {
        let sql = if self.has_map_images {
            "SELECT DISTINCT zoom_level FROM map ORDER BY zoom_level ASC"
        } else {
            "SELECT DISTINCT zoom_level FROM tiles ORDER BY zoom_level ASC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| r.get::<_, u8>(0))?;
        let mut out = Vec::new();
        for z in rows {
            out.push(z?);
        }
        Ok(out)
    }

    /// 统计某级别的非空瓦片总数。
    pub fn count(&self, z: u8) -> Result<u64, StoreError> {
        let sql = if self.has_map_images {
            "SELECT COUNT(*) FROM map WHERE zoom_level=?1"
        } else {
            "SELECT COUNT(*) FROM tiles WHERE zoom_level=?1"
        };
        let c: i64 = self.conn.query_row(sql, params![z], |r| r.get(0))?;
        Ok(u64::try_from(c).unwrap_or(0))
    }

    /// 统计各级别存在 `map` 记录中的不重复瓦片数及整体 `images` 行数（测试与收尾用）。
    pub fn unique_images_count(&self) -> Result<u64, StoreError> {
        if !self.has_map_images {
            return Ok(0);
        }
        let c: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM images", [], |r| r.get(0))?;
        Ok(u64::try_from(c).unwrap_or(0))
    }

    /// 读取 `y0..=y1`（XYZ 闭区间）内所有瓦片，按 `(y 升序, x 升序)` 返回。
    pub fn rows(&self, z: u8, y0: u32, y1: u32) -> Result<Vec<(u32, u32, Bytes)>, StoreError> {
        if y0 > y1 {
            return Ok(Vec::new());
        }
        let tms_min = xyz_to_tms(z, y1);
        let tms_max = xyz_to_tms(z, y0);
        let sql = if self.has_map_images {
            "SELECT map.tile_column, map.tile_row, images.tile_data
             FROM map JOIN images ON images.tile_id = map.tile_id
             WHERE map.zoom_level=?1 AND map.tile_row BETWEEN ?2 AND ?3
             ORDER BY map.tile_row DESC, map.tile_column ASC"
        } else {
            "SELECT tile_column, tile_row, tile_data
             FROM tiles
             WHERE zoom_level=?1 AND tile_row BETWEEN ?2 AND ?3
             ORDER BY tile_row DESC, tile_column ASC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![z, tms_min, tms_max], |r| {
            let x: u32 = r.get(0)?;
            let tms_y: u32 = r.get(1)?;
            let data: Vec<u8> = r.get(2)?;
            Ok((x, xyz_to_tms(z, tms_y), Bytes::from(data)))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (x, y, data) = item?;
            out.push((y, x, data));
        }
        Ok(out)
    }

    /// 读取最多 `limit` 条失败瓦片样例。
    pub fn failed(&self, limit: usize) -> Result<Vec<FailedTileRecord>, StoreError> {
        if !self.has_smk_failed {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT z, x, y, attempts, last_error FROM smk_failed ORDER BY z ASC, y ASC, x ASC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![i64::try_from(limit).unwrap_or(100)], |r| {
            Ok(FailedTileRecord {
                z: r.get(0)?,
                x: r.get(1)?,
                y: r.get(2)?,
                attempts: r.get(3)?,
                last_error: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// 读取全部失败瓦片坐标（用于失败重跑）。
    pub fn failed_all(&self) -> Result<Vec<(u8, u32, u32)>, StoreError> {
        if !self.has_smk_failed {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare("SELECT z, x, y FROM smk_failed ORDER BY z ASC, y ASC, x ASC")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// 统计当前 `smk_failed` 行数。
    pub fn failed_count(&self) -> Result<u64, StoreError> {
        if !self.has_smk_failed {
            return Ok(0);
        }
        let c: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM smk_failed", [], |r| r.get(0))?;
        Ok(u64::try_from(c).unwrap_or(0))
    }

    /// 统计当前 `smk_empty` 行数。
    pub fn empty_count(&self) -> Result<u64, StoreError> {
        if !self.has_smk_empty {
            return Ok(0);
        }
        let c: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM smk_empty", [], |r| r.get(0))?;
        Ok(u64::try_from(c).unwrap_or(0))
    }

    /// 扫描 `map` 与 `smk_empty`，按 `spans` 重建某级别的已完成位图。
    pub fn rebuild_done(&self, z: u8, spans: &RowSpans) -> Result<RoaringTreemap, StoreError> {
        let mut bitmap = RoaringTreemap::new();
        let sql = if self.has_map_images {
            "SELECT tile_column, tile_row FROM map WHERE zoom_level=?1"
        } else {
            "SELECT tile_column, tile_row FROM tiles WHERE zoom_level=?1"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![z], |r| {
            Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?))
        })?;
        for item in rows {
            let (x, tms_y) = item?;
            let y = xyz_to_tms(z, tms_y);
            if let Some(idx) = spans.index_of(x, y) {
                bitmap.insert(idx);
            }
        }

        if self.has_smk_empty {
            let mut estmt = self.conn.prepare("SELECT x, y FROM smk_empty WHERE z=?1")?;
            let erows = estmt.query_map(params![z], |r| {
                Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?))
            })?;
            for item in erows {
                let (x, y) = item?;
                if let Some(idx) = spans.index_of(x, y) {
                    bitmap.insert(idx);
                }
            }
        }

        Ok(bitmap)
    }

    /// 验证某级别（测试用）：返回 `map` 与 `smk_empty` 与 `smk_failed` 的 XYZ 坐标集合。
    pub fn tile_sets_for_zoom(&self, z: u8) -> Result<[HashSet<(u32, u32)>; 3], StoreError> {
        let mut mapped = HashSet::new();
        let mut empties = HashSet::new();
        let mut failed = HashSet::new();

        let sql = if self.has_map_images {
            "SELECT tile_column, tile_row FROM map WHERE zoom_level=?1"
        } else {
            "SELECT tile_column, tile_row FROM tiles WHERE zoom_level=?1"
        };
        let mut stmt = self.conn.prepare(sql)?;
        for item in stmt.query_map(params![z], |r| {
            Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?))
        })? {
            let (x, tms_y) = item?;
            mapped.insert((x, xyz_to_tms(z, tms_y)));
        }

        if self.has_smk_empty {
            let mut stmt = self.conn.prepare("SELECT x, y FROM smk_empty WHERE z=?1")?;
            for item in stmt.query_map(params![z], |r| {
                Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?))
            })? {
                empties.insert(item?);
            }
        }

        if self.has_smk_failed {
            let mut stmt = self
                .conn
                .prepare("SELECT x, y FROM smk_failed WHERE z=?1")?;
            for item in stmt.query_map(params![z], |r| {
                Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?))
            })? {
                failed.insert(item?);
            }
        }

        Ok([mapped, empties, failed])
    }

    /// 查询某级别实际存在瓦片的 XYZ 行列外包范围 `(x0, y0, x1, y1)`。
    pub fn tile_bbox(&self, z: u8) -> Result<Option<(u32, u32, u32, u32)>, StoreError> {
        let sql = if self.has_map_images {
            "SELECT MIN(tile_column), MAX(tile_column), MIN(tile_row), MAX(tile_row) FROM map WHERE zoom_level=?1"
        } else {
            "SELECT MIN(tile_column), MAX(tile_column), MIN(tile_row), MAX(tile_row) FROM tiles WHERE zoom_level=?1"
        };
        let row: (Option<u32>, Option<u32>, Option<u32>, Option<u32>) =
            self.conn.query_row(sql, params![z], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
        match row {
            (Some(x0), Some(x1), Some(tms_min), Some(tms_max)) => {
                // TMS 行号反向映射到 XYZ 行号：tms_max 对应 y0（最北），tms_min 对应 y1（最南）
                let y0 = xyz_to_tms(z, tms_max);
                let y1 = xyz_to_tms(z, tms_min);
                Ok(Some((x0, y0, x1, y1)))
            }
            _ => Ok(None),
        }
    }

    /// 读取任意一张样本瓦片（用于探测未知 MBTiles 的图像格式）。
    pub fn sample_tile(&self) -> Result<Option<Bytes>, StoreError> {
        let sql = if self.has_map_images {
            "SELECT tile_data FROM images LIMIT 1"
        } else {
            "SELECT tile_data FROM tiles LIMIT 1"
        };
        let data: Option<Vec<u8>> = self.conn.query_row(sql, [], |r| r.get(0)).optional()?;
        Ok(data.map(Bytes::from))
    }

    /// 读取全部 `metadata` 键值。
    pub fn metadata(&self) -> Result<HashMap<String, String>, StoreError> {
        let has_meta: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type IN ('table','view') AND name='metadata')",
            [],
            |r| r.get(0),
        )?;
        if !has_meta {
            return Ok(HashMap::new());
        }
        let mut stmt = self.conn.prepare("SELECT name, value FROM metadata")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut map = HashMap::new();
        for item in rows {
            let (k, v) = item?;
            map.insert(k, v);
        }
        Ok(map)
    }

    /// 读取 `page_size` pragma（用于测试验证）。
    pub fn page_size(&self) -> Result<i64, StoreError> {
        let ps: i64 = self.conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
        Ok(ps)
    }
}

/// 在任务收尾阶段更新 MBTiles `metadata`。
pub fn finalize_mbtiles_metadata(path: &Path, meta: &FinalMeta) -> Result<(), StoreError> {
    let conn = Connection::open(path)?;
    let mut stmt = conn.prepare("INSERT OR REPLACE INTO metadata(name, value) VALUES (?1, ?2)")?;
    stmt.execute(params!["format", meta.format])?;
    if meta.mixed {
        stmt.execute(params!["smk:mixed", "true"])?;
    }
    if let Some([w, s, e, n]) = meta.bounds {
        stmt.execute(params!["bounds", format!("{w:.6},{s:.6},{e:.6},{n:.6}")])?;
    }
    if let Some((lng, lat, z)) = meta.center {
        stmt.execute(params!["center", format!("{lng:.6},{lat:.6},{z}")])?;
    }
    if let Some(minz) = meta.min_zoom {
        stmt.execute(params!["minzoom", minz.to_string()])?;
    }
    if let Some(maxz) = meta.max_zoom {
        stmt.execute(params!["maxzoom", maxz.to_string()])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use smk_core::Datum;
    use smk_geo::types::{AreaSpec, MultiPolygonDto};
    use smk_geo::{TileMatrixSet, TmsId, cover_area};

    fn dummy_init() -> InitMeta {
        InitMeta {
            name: "test".to_owned(),
            format: "png".to_owned(),
            attribution: "test".to_owned(),
            source_id: "mock".to_owned(),
            datum: "WGS84".to_owned(),
            area_json: "{}".to_owned(),
            spec_json: "{}".to_owned(),
            created_at: 1_700_000_000_000,
        }
    }

    #[tokio::test]
    async fn mbtiles_roundtrip_dedup_tms_and_rebuild() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("test.mbtiles");
        create_mbtiles(&path, &dummy_init()).expect("create");

        let reader = open_mbtiles_reader(&path, MbtilesMode::ReadOnly).expect("open ro");
        assert_eq!(reader.page_size().expect("page_size"), 32768);
        drop(reader);

        let (writer, mut commit_rx) = open_mbtiles_writer(&path).expect("writer");
        let payload = Bytes::from_static(b"\x89PNG\r\n\x1a\npayload");
        let hash = xxh3_hash128(&payload);

        let mut writes = Vec::new();
        for i in 0..1000u32 {
            let x = i % 32;
            let y = i / 32;
            writes.push(TileWrite {
                z: 10,
                x,
                y,
                idx: u64::from(i),
                data: payload.clone(),
                hash,
            });
        }
        writer.send(WriterMsg::Tiles(writes)).expect("send tiles");
        writer.close().await.expect("close");

        let mut total_done = 0usize;
        while let Ok(c) = commit_rx.try_recv() {
            total_done += c.done.len();
        }
        assert_eq!(total_done, 1000);

        let reader = open_mbtiles_reader(&path, MbtilesMode::ReadOnly).expect("reopen");
        assert_eq!(reader.count(10).expect("count"), 1000);
        // 1000 个内容相同的瓦片在 images 中只占 1 行
        assert_eq!(reader.unique_images_count().expect("unique"), 1);

        // 验证 TMS 视图按 TMS 行号能查到
        let tms_y = xyz_to_tms(10, 0);
        let raw: Vec<u8> = reader
            .conn
            .query_row(
                "SELECT tile_data FROM tiles WHERE zoom_level=10 AND tile_column=0 AND tile_row=?1",
                params![tms_y],
                |r| r.get(0),
            )
            .expect("query tiles view");
        assert_eq!(raw, payload.as_ref());
    }

    #[tokio::test]
    async fn mbtiles_rebuild_done_matches_written_tiles() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("rebuild.mbtiles");
        create_mbtiles(&path, &dummy_init()).expect("create");

        let area = AreaSpec {
            geometry: MultiPolygonDto {
                polygons: vec![vec![vec![
                    [116.3, 39.8],
                    [116.4, 39.8],
                    [116.4, 39.9],
                    [116.3, 39.9],
                    [116.3, 39.8],
                ]]],
            },
            datum: Datum::Wgs84,
            buffer_tiles: 0,
            label: None,
        };
        let spans = cover_area(
            &area,
            TileMatrixSet::get(TmsId::WebMercatorQuad),
            Datum::Wgs84,
            12,
        )
        .expect("cover");

        let (writer, _) = open_mbtiles_writer(&path).expect("writer");
        let data = Bytes::from_static(b"\x89PNG\r\n\x1a\nabc");
        let hash = xxh3_hash128(&data);
        let mut tiles = Vec::new();
        let mut empties = Vec::new();

        for (idx, (x, y)) in spans.iter().enumerate() {
            if idx % 3 == 0 {
                tiles.push(TileWrite {
                    z: 12,
                    x,
                    y,
                    idx: idx as u64,
                    data: data.clone(),
                    hash,
                });
            } else if idx % 3 == 1 {
                empties.push(TileKey {
                    z: 12,
                    x,
                    y,
                    idx: idx as u64,
                });
            }
        }
        let expected_count = (tiles.len() + empties.len()) as u64;
        writer.send(WriterMsg::Tiles(tiles)).expect("send tiles");
        writer.send(WriterMsg::Empty(empties)).expect("send empty");
        // 不调用 close，直接 flush 后模拟异常退出（WAL 恢复）
        writer.flush().await.expect("flush");
        drop(writer);

        let reader = open_mbtiles_reader(&path, MbtilesMode::ReadOnly).expect("reopen");
        let bm = reader.rebuild_done(12, &spans).expect("rebuild");
        assert_eq!(bm.len(), expected_count);
    }
}
