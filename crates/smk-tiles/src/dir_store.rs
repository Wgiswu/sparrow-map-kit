//! 散文件瓦片目录存储（`{z}/{x}/{y}.{ext}`）、图像格式转码与输出路径工具。

use bytes::Bytes;
use image::ImageEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPEncoder;
use parking_lot::Mutex;
use roaring::RoaringTreemap;
use serde::{Deserialize, Serialize};
use smk_core::{AppError, ErrorCode};
use smk_geo::RowSpans;
use smk_net::ImgFmt;
use smk_store::{Committed, TileKey};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc as tokio_mpsc, oneshot};

const FAILED_SIDECAR: &str = ".smk-failed.json";
const COMMIT_BATCH_SIZE: usize = 64;
const COMMIT_INTERVAL: Duration = Duration::from_millis(150);

/// 瓦片输出存储方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum TileStorageMode {
    /// 单文件 MBTiles（SQLite）
    #[default]
    Mbtiles,
    /// 散文件目录 `{z}/{x}/{y}.{ext}`
    Directory,
}

/// 瓦片输出图像格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum TileOutputFormat {
    /// 保持图源原始格式（零重编码）
    #[default]
    Original,
    /// 转为 PNG（无损，支持透明）
    Png,
    /// 转为 JPEG（有损，体积更小）
    Jpeg,
    /// 转为 WebP（无损）
    Webp,
}

/// 散文件目录写入的元数据（`metadata.json`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryMetadata {
    /// 数据集名称
    pub name: String,
    /// 图源 ID
    pub source_id: String,
    /// 大地基准
    pub datum: String,
    /// 输出格式（`png` | `jpg` | `webp` | `mixed`）
    pub format: String,
    /// 路径布局模板
    pub layout: String,
    /// 版权信息
    pub attribution: String,
    /// WGS84 外包框 `[w, s, e, n]`
    pub bounds: Option<[f64; 4]>,
    /// 最小级别
    pub min_zoom: Option<u8>,
    /// 最大级别
    pub max_zoom: Option<u8>,
    /// 创建时间（Unix ms）
    pub created_at: i64,
}

/// 单张散文件瓦片写入条目。
#[derive(Debug, Clone)]
pub struct DirTileWrite {
    /// 缩放级别
    pub z: u8,
    /// 列号
    pub x: u32,
    /// 行号（XYZ，y 轴向下）
    pub y: u32,
    /// 该级别内位图下标
    pub idx: u64,
    /// 文件扩展名（不含 `.`）
    pub ext: &'static str,
    /// 瓦片图像字节
    pub data: Bytes,
}

/// 发送给散文件写入线程的消息。
pub enum DirWriterMsg {
    /// 写入一张或多张瓦片图片
    Tiles(Vec<DirTileWrite>),
    /// 标记空瓦片（不写出图像文件，仅计入已完成位图）
    Empty(Vec<TileKey>),
    /// 记录失败瓦片
    Failed(Vec<(TileKey, u32, String)>),
    /// 刷盘并等待提交完成
    Flush(oneshot::Sender<Result<(), AppError>>),
    /// 刷盘并关闭写入线程
    Close(oneshot::Sender<Result<(), AppError>>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FailedSidecarEntry {
    z: u8,
    x: u32,
    y: u32,
    attempts: u32,
    reason: String,
}

type FailedMap = HashMap<(u8, u32, u32), (u32, String)>;
type SharedFailedMap = Arc<Mutex<FailedMap>>;

/// 散文件瓦片异步写入句柄（可克隆给多个下载 worker）。
#[derive(Clone)]
pub struct DirectoryWriter {
    tx: SyncSender<DirWriterMsg>,
    failed: SharedFailedMap,
    join: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl DirectoryWriter {
    /// 阻塞式发送写入消息（队列满时提供背压）。
    pub fn send(&self, msg: DirWriterMsg) -> Result<(), AppError> {
        self.tx
            .send(msg)
            .map_err(|_| AppError::new(ErrorCode::Io, "目录瓦片写入线程已关闭"))
    }

    /// 刷出缓冲区并持久化当前失败记录。
    pub async fn flush(&self) -> Result<(), AppError> {
        let (tx, rx) = oneshot::channel();
        self.send(DirWriterMsg::Flush(tx))?;
        rx.await
            .map_err(|_| AppError::new(ErrorCode::Io, "目录瓦片写入线程未响应 flush"))?
    }

    /// 刷盘并关闭写入线程。
    pub async fn close(&self) -> Result<(), AppError> {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send(DirWriterMsg::Close(tx));
        let res = rx
            .await
            .map_err(|_| AppError::new(ErrorCode::Io, "目录瓦片写入线程未响应 close"))?;
        let handle_opt = self.join.lock().take();
        if let Some(handle) = handle_opt {
            let _ = tokio::task::spawn_blocking(move || handle.join()).await;
        }
        res
    }

    /// 获取当前失败瓦片坐标列表（按 `(z, x, y)` 排序）。
    #[must_use]
    pub fn failed_coords(&self) -> Vec<(u8, u32, u32)> {
        let mut out: Vec<(u8, u32, u32)> = self.failed.lock().keys().copied().collect();
        out.sort_unstable();
        out
    }

    /// 当前失败瓦片数量。
    #[must_use]
    pub fn failed_count(&self) -> u64 {
        self.failed.lock().len() as u64
    }
}

/// 打开散文件目录写入器并返回提交回报通道。
pub fn open_directory_writer(
    root: PathBuf,
) -> Result<(DirectoryWriter, tokio_mpsc::UnboundedReceiver<Committed>), AppError> {
    std::fs::create_dir_all(&root).map_err(|e| {
        AppError::new(ErrorCode::Io, "无法创建瓦片保存目录").with_detail(e.to_string())
    })?;

    let initial_failed = load_failed_sidecar(&root);
    let failed = Arc::new(Mutex::new(initial_failed));
    let failed_bg = Arc::clone(&failed);

    let (tx, rx) = mpsc::sync_channel::<DirWriterMsg>(2048);
    let (commit_tx, commit_rx) = tokio_mpsc::unbounded_channel::<Committed>();

    let handle = std::thread::Builder::new()
        .name("smk-dir-writer".to_owned())
        .spawn(move || {
            writer_loop(&root, &rx, &commit_tx, &failed_bg);
        })
        .map_err(|e| AppError::internal(format!("启动目录写入线程失败: {e}")))?;

    Ok((
        DirectoryWriter {
            tx,
            failed,
            join: Arc::new(Mutex::new(Some(handle))),
        },
        commit_rx,
    ))
}

fn writer_loop(
    root: &Path,
    rx: &mpsc::Receiver<DirWriterMsg>,
    commit_tx: &tokio_mpsc::UnboundedSender<Committed>,
    failed: &SharedFailedMap,
) {
    let mut created_dirs: HashSet<(u8, u32)> = HashSet::new();
    let mut pending = Committed {
        done: Vec::with_capacity(COMMIT_BATCH_SIZE),
        empty_count: 0,
        bytes: 0,
    };
    let mut last_flush = Instant::now();

    let flush_pending = |batch: &mut Committed, ts: &mut Instant| {
        if !batch.done.is_empty() || batch.empty_count > 0 || batch.bytes > 0 {
            let out = Committed {
                done: std::mem::take(&mut batch.done),
                empty_count: batch.empty_count,
                bytes: batch.bytes,
            };
            batch.empty_count = 0;
            batch.bytes = 0;
            let _ = commit_tx.send(out);
        }
        *ts = Instant::now();
    };

    loop {
        let msg = match rx.recv_timeout(COMMIT_INTERVAL) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => {
                flush_pending(&mut pending, &mut last_flush);
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => {
                flush_pending(&mut pending, &mut last_flush);
                let _ = save_failed_sidecar(root, &failed.lock());
                break;
            }
        };

        match msg {
            DirWriterMsg::Tiles(tiles) => {
                for tile in tiles {
                    let dir = root.join(tile.z.to_string()).join(tile.x.to_string());
                    if created_dirs.insert((tile.z, tile.x))
                        && let Err(e) = std::fs::create_dir_all(&dir)
                    {
                        created_dirs.remove(&(tile.z, tile.x));
                        failed
                            .lock()
                            .insert((tile.z, tile.x, tile.y), (1, format!("创建目录失败: {e}")));
                        continue;
                    }
                    let file_path = dir.join(format!("{}.{}", tile.y, tile.ext));
                    if let Err(e) = std::fs::write(&file_path, &tile.data) {
                        failed
                            .lock()
                            .insert((tile.z, tile.x, tile.y), (1, format!("写入瓦片失败: {e}")));
                        continue;
                    }
                    failed.lock().remove(&(tile.z, tile.x, tile.y));
                    pending.done.push((tile.z, tile.idx));
                    pending.bytes = pending.bytes.saturating_add(tile.data.len() as u64);
                }
                if pending.done.len() >= COMMIT_BATCH_SIZE
                    || last_flush.elapsed() >= COMMIT_INTERVAL
                {
                    flush_pending(&mut pending, &mut last_flush);
                }
            }
            DirWriterMsg::Empty(keys) => {
                let mut fguard = failed.lock();
                for k in keys {
                    fguard.remove(&(k.z, k.x, k.y));
                    pending.done.push((k.z, k.idx));
                    pending.empty_count = pending.empty_count.saturating_add(1);
                }
                drop(fguard);
                if pending.done.len() >= COMMIT_BATCH_SIZE
                    || last_flush.elapsed() >= COMMIT_INTERVAL
                {
                    flush_pending(&mut pending, &mut last_flush);
                }
            }
            DirWriterMsg::Failed(entries) => {
                let mut fguard = failed.lock();
                for (k, attempts, reason) in entries {
                    fguard.insert((k.z, k.x, k.y), (attempts, reason));
                }
            }
            DirWriterMsg::Flush(ack) => {
                flush_pending(&mut pending, &mut last_flush);
                let res = save_failed_sidecar(root, &failed.lock());
                let _ = ack.send(res);
            }
            DirWriterMsg::Close(ack) => {
                flush_pending(&mut pending, &mut last_flush);
                let res = save_failed_sidecar(root, &failed.lock());
                let _ = ack.send(res);
                break;
            }
        }
    }
}

fn load_failed_sidecar(root: &Path) -> FailedMap {
    let path = root.join(FAILED_SIDECAR);
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(entries) = serde_json::from_str::<Vec<FailedSidecarEntry>>(&text) else {
        return HashMap::new();
    };
    entries
        .into_iter()
        .map(|e| ((e.z, e.x, e.y), (e.attempts, e.reason)))
        .collect()
}

fn save_failed_sidecar(root: &Path, failed: &FailedMap) -> Result<(), AppError> {
    let path = root.join(FAILED_SIDECAR);
    if failed.is_empty() {
        let _ = std::fs::remove_file(path);
        return Ok(());
    }
    let entries: Vec<FailedSidecarEntry> = failed
        .iter()
        .map(|(&(z, x, y), (attempts, reason))| FailedSidecarEntry {
            z,
            x,
            y,
            attempts: *attempts,
            reason: reason.clone(),
        })
        .collect();
    let json = serde_json::to_string_pretty(&entries).map_err(AppError::internal)?;
    std::fs::write(path, json).map_err(|e| {
        AppError::new(ErrorCode::Io, "保存失败瓦片清单出错").with_detail(e.to_string())
    })
}

/// 写出散文件目录的 `metadata.json`。
pub fn write_directory_metadata(root: &Path, meta: &DirectoryMetadata) -> Result<(), AppError> {
    std::fs::create_dir_all(root).map_err(|e| {
        AppError::new(ErrorCode::Io, "无法创建瓦片保存目录").with_detail(e.to_string())
    })?;
    let json = serde_json::to_string_pretty(meta).map_err(AppError::internal)?;
    std::fs::write(root.join("metadata.json"), json).map_err(|e| {
        AppError::new(ErrorCode::Io, "写入目录 metadata.json 失败").with_detail(e.to_string())
    })
}

/// 统计散文件目录下某级别已存在的瓦片位图（用于断点重建）。
#[must_use]
pub fn rebuild_directory_done(root: &Path, spans: &RowSpans) -> RoaringTreemap {
    let mut bm = RoaringTreemap::new();
    let z_dir = root.join(spans.z.to_string());
    if !z_dir.is_dir() {
        return bm;
    }

    let mut x_files: HashMap<u32, HashSet<u32>> = HashMap::new();
    if let Ok(entries) = std::fs::read_dir(&z_dir) {
        for entry in entries.flatten() {
            let Ok(x) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let x_path = entry.path();
            if !x_path.is_dir() {
                continue;
            }
            let mut ys = HashSet::new();
            if let Ok(files) = std::fs::read_dir(&x_path) {
                for f in files.flatten() {
                    let fname = f.file_name();
                    let s = fname.to_string_lossy();
                    if let Some((stem, ext)) = s.rsplit_once('.')
                        && matches!(ext, "jpg" | "jpeg" | "png" | "webp")
                        && let Ok(y) = stem.parse::<u32>()
                    {
                        ys.insert(y);
                    }
                }
            }
            if !ys.is_empty() {
                x_files.insert(x, ys);
            }
        }
    }

    for (i, (x, y)) in spans.iter().enumerate() {
        if x_files.get(&x).is_some_and(|ys| ys.contains(&y)) {
            bm.insert(i as u64);
        }
    }
    bm
}

/// 统计散文件目录下已落盘的瓦片总数与总字节数。
#[must_use]
pub fn count_directory_tiles_and_bytes(root: &Path, zooms: &[u8]) -> (u64, u64) {
    let mut count = 0u64;
    let mut bytes = 0u64;
    for &z in zooms {
        let z_dir = root.join(z.to_string());
        let Ok(x_entries) = std::fs::read_dir(&z_dir) else {
            continue;
        };
        for x_ent in x_entries.flatten() {
            let Ok(y_entries) = std::fs::read_dir(x_ent.path()) else {
                continue;
            };
            for y_ent in y_entries.flatten() {
                let fname = y_ent.file_name();
                let s = fname.to_string_lossy();
                if let Some((_, ext)) = s.rsplit_once('.')
                    && matches!(ext, "jpg" | "jpeg" | "png" | "webp")
                    && let Ok(meta) = y_ent.metadata()
                {
                    count = count.saturating_add(1);
                    bytes = bytes.saturating_add(meta.len());
                }
            }
        }
    }
    (count, bytes)
}

/// 读取目录中暂存的失败瓦片数量。
#[must_use]
pub fn count_directory_failed(root: &Path) -> u64 {
    load_failed_sidecar(root).len() as u64
}

/// 按需将瓦片图像字节转为目标格式；若目标与原格式一致则零拷贝原样返回。
pub fn transcode_tile_bytes(
    bytes: Bytes,
    actual: ImgFmt,
    target: TileOutputFormat,
    jpeg_quality: u8,
) -> Result<(Bytes, ImgFmt), AppError> {
    let desired = match target {
        TileOutputFormat::Original => return Ok((bytes, actual)),
        TileOutputFormat::Png => ImgFmt::Png,
        TileOutputFormat::Jpeg => ImgFmt::Jpeg,
        TileOutputFormat::Webp => ImgFmt::Webp,
    };
    if desired == actual {
        return Ok((bytes, actual));
    }

    let img = image::load_from_memory(&bytes).map_err(|e| {
        AppError::new(ErrorCode::Parse, "解码瓦片图像失败").with_detail(e.to_string())
    })?;

    let mut out = Vec::with_capacity(bytes.len());
    match desired {
        ImgFmt::Png => {
            let rgba = img.to_rgba8();
            let enc =
                PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive);
            enc.write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| {
                AppError::new(ErrorCode::Internal, "PNG 编码失败").with_detail(e.to_string())
            })?;
        }
        ImgFmt::Jpeg => {
            let rgb = rgba_to_rgb_on_white(&img.to_rgba8());
            let q = jpeg_quality.clamp(1, 100);
            let enc = JpegEncoder::new_with_quality(&mut out, q);
            enc.write_image(
                &rgb,
                img.width(),
                img.height(),
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|e| {
                AppError::new(ErrorCode::Internal, "JPEG 编码失败").with_detail(e.to_string())
            })?;
        }
        ImgFmt::Webp => {
            let rgba = img.to_rgba8();
            let enc = WebPEncoder::new_lossless(&mut out);
            enc.write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| {
                AppError::new(ErrorCode::Internal, "WebP 编码失败").with_detail(e.to_string())
            })?;
        }
        ImgFmt::Gif => {
            return Err(AppError::new(
                ErrorCode::Unsupported,
                "不支持输出为 GIF 格式",
            ));
        }
    }

    Ok((Bytes::from(out), desired))
}

fn rgba_to_rgb_on_white(rgba: &image::RgbaImage) -> Vec<u8> {
    let raw = rgba.as_raw();
    let mut rgb = Vec::with_capacity((raw.len() / 4) * 3);
    for px in raw.as_chunks::<4>().0 {
        let a = u16::from(px[3]);
        if a == 255 {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
        } else {
            let inv = 255 - a;
            let r = (u16::from(px[0]) * a + 255 * inv + 127) / 255;
            let g = (u16::from(px[1]) * a + 255 * inv + 127) / 255;
            let b = (u16::from(px[2]) * a + 255 * inv + 127) / 255;
            rgb.push(u8::try_from(r).unwrap_or(255));
            rgb.push(u8::try_from(g).unwrap_or(255));
            rgb.push(u8::try_from(b).unwrap_or(255));
        }
    }
    rgb
}

/// 将任务名清洗为 Windows 安全的目录/文件主名。
#[must_use]
pub fn sanitize_output_name(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(80));
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        let mapped = match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c if c.is_whitespace() => ' ',
            c => c,
        };
        if mapped == ' ' {
            if prev_space {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        out.push(mapped);
        if out.chars().count() >= 80 {
            break;
        }
    }

    let cleaned = out.trim_matches(|c| c == ' ' || c == '.');
    if cleaned.is_empty() || is_windows_reserved(cleaned) {
        fallback.to_owned()
    } else {
        cleaned.to_owned()
    }
}

fn is_windows_reserved(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// 在 `base_dir` 下挑选既不与磁盘冲突、也不与 `reserved_paths` 冲突的输出路径（文件带 `ext`，目录传 `None`）。
#[must_use]
pub fn pick_unique_output_path(base_dir: &Path, stem: &str, ext: Option<&str>) -> PathBuf {
    pick_unique_output_path_excluding(base_dir, stem, ext, &HashSet::new())
}

/// 在 `base_dir` 下挑选不与磁盘和已登记路径集合冲突的输出路径（Windows 下按小写路径比较）。
#[must_use]
pub fn pick_unique_output_path_excluding<S: std::hash::BuildHasher>(
    base_dir: &Path,
    stem: &str,
    ext: Option<&str>,
    reserved_lower: &HashSet<String, S>,
) -> PathBuf {
    let make = |suffix: Option<u32>| -> PathBuf {
        let name = match (suffix, ext) {
            (None, Some(e)) => format!("{stem}.{e}"),
            (Some(n), Some(e)) => format!("{stem}-{n}.{e}"),
            (None, None) => stem.to_owned(),
            (Some(n), None) => format!("{stem}-{n}"),
        };
        base_dir.join(name)
    };

    let is_taken = |p: &Path| -> bool {
        if p.exists() {
            return true;
        }
        reserved_lower.contains(&p.to_string_lossy().to_ascii_lowercase())
    };

    let first = make(None);
    if !is_taken(&first) {
        return first;
    }
    for n in 2..10_000 {
        let candidate = make(Some(n));
        if !is_taken(&candidate) {
            return candidate;
        }
    }
    make(Some(10_000))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    use smk_net::sniff;

    fn make_sample_png() -> Bytes {
        let img = RgbaImage::from_pixel(16, 16, Rgba([20, 120, 220, 128]));
        let mut buf = Vec::new();
        let enc = PngEncoder::new(&mut buf);
        enc.write_image(img.as_raw(), 16, 16, image::ExtendedColorType::Rgba8)
            .expect("encode png");
        Bytes::from(buf)
    }

    #[test]
    fn transcode_png_to_jpeg_and_back_to_png() {
        let png = make_sample_png();
        let (same, fmt0) =
            transcode_tile_bytes(png.clone(), ImgFmt::Png, TileOutputFormat::Original, 85)
                .expect("original");
        assert_eq!(fmt0, ImgFmt::Png);
        assert_eq!(same, png);

        let (jpg, fmt1) =
            transcode_tile_bytes(png.clone(), ImgFmt::Png, TileOutputFormat::Jpeg, 90)
                .expect("to jpeg");
        assert_eq!(fmt1, ImgFmt::Jpeg);
        assert_eq!(sniff(&jpg), Some(ImgFmt::Jpeg));
        let dec = image::load_from_memory(&jpg).expect("decode jpeg");
        assert_eq!((dec.width(), dec.height()), (16, 16));

        let (png2, fmt2) =
            transcode_tile_bytes(jpg, ImgFmt::Jpeg, TileOutputFormat::Png, 85).expect("to png");
        assert_eq!(fmt2, ImgFmt::Png);
        assert_eq!(sniff(&png2), Some(ImgFmt::Png));

        let (webp, fmt3) =
            transcode_tile_bytes(png, ImgFmt::Png, TileOutputFormat::Webp, 85).expect("to webp");
        assert_eq!(fmt3, ImgFmt::Webp);
        assert_eq!(sniff(&webp), Some(ImgFmt::Webp));
    }

    #[test]
    fn sanitize_handles_windows_forbidden_chars_and_reserved() {
        assert_eq!(
            sanitize_output_name("谷歌 影像:中国/全境*2026...", "fb"),
            "谷歌 影像_中国_全境_2026"
        );
        assert_eq!(sanitize_output_name("CON", "fallback"), "fallback");
        assert_eq!(sanitize_output_name("   ", "fallback"), "fallback");
    }
}
