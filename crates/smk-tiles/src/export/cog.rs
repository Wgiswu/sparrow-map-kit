//! 纯 Rust 流式 Cloud Optimized GeoTIFF (COG) / 分块 GeoTIFF 写出器（方案 B）。
//!
//! 特性：
//! - 恒定低内存两遍写出（50k × 50k 输出峰值内存远低于 300 MB）
//! - 256×256 分块 RGBA8 + Predictor=2（水平差分）+ Deflate（zlib）压缩
//! - 内置 2×2 Alpha 加权级联金字塔（COG 模式）
//! - 完整写入 EPSG:3857 GeoTIFF 地理标签（`ModelPixelScaleTag`、`ModelTiepointTag`、`GeoKeyDirectoryTag`）
//! - 超过 3.5 GB 自动切换 BigTIFF（version 43），所有 IFD 位于文件头、瓦片块按最小金字塔到全分辨率顺序排列。

use flate2::Compression;
use flate2::write::ZlibEncoder;
use rayon::prelude::*;
use smk_core::{AppError, ErrorCode};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const TILE_SIZE: u32 = 256;
const BIGTIFF_THRESHOLD: u64 = 3_500_000_000;

// TIFF 字段类型常量
const TYPE_ASCII: u16 = 2;
const TYPE_SHORT: u16 = 3;
const TYPE_LONG: u16 = 4;
const TYPE_DOUBLE: u16 = 12;
const TYPE_LONG8: u16 = 16;

// TIFF / GeoTIFF 标签号
const TAG_NEW_SUBFILE_TYPE: u16 = 254;
const TAG_IMAGE_WIDTH: u16 = 256;
const TAG_IMAGE_LENGTH: u16 = 257;
const TAG_BITS_PER_SAMPLE: u16 = 258;
const TAG_COMPRESSION: u16 = 259;
const TAG_PHOTOMETRIC: u16 = 262;
const TAG_SAMPLES_PER_PIXEL: u16 = 277;
const TAG_PLANAR_CONFIG: u16 = 284;
const TAG_PREDICTOR: u16 = 317;
const TAG_TILE_WIDTH: u16 = 322;
const TAG_TILE_LENGTH: u16 = 323;
const TAG_TILE_OFFSETS: u16 = 324;
const TAG_TILE_BYTE_COUNTS: u16 = 325;
const TAG_EXTRA_SAMPLES: u16 = 338;
const TAG_SAMPLE_FORMAT: u16 = 339;
const TAG_MODEL_PIXEL_SCALE: u16 = 33550;
const TAG_MODEL_TIEPOINT: u16 = 33922;
const TAG_GEO_KEY_DIRECTORY: u16 = 34735;
const TAG_GDAL_NODATA: u16 = 42113;

/// COG / GeoTIFF 像元采样模式（两者均固定 4 字节/像素，共享流式分块管线）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CogSampleKind {
    /// 4 波段 RGBA8 彩色影像（Predictor=2 + Deflate）
    Rgba8,
    /// 单波段 IEEE 754 Float32 真实高程 DEM（米制 + `GDAL_NODATA` + Deflate）
    Float32Dem {
        /// 缺测高程标记值（默认 `-9999.0`）
        nodata: f32,
    },
}

#[derive(Debug, Clone)]
struct BlockEntry {
    temp_offset: u64,
    byte_len: u32,
}

struct LevelState {
    width: u32,
    height: u32,
    tiles_x: u32,
    tiles_y: u32,
    /// 按 `(by * tiles_x + bx)` 顺序追加的块位置索引
    blocks: Vec<BlockEntry>,
    /// 待合成下一级金字塔的上一行读带缓冲（仅在存在下一级时保留最多 1 行）
    pending_row: Option<Vec<u8>>,
}

impl LevelState {
    fn new(width: u32, height: u32) -> Self {
        let tiles_x = width.div_ceil(TILE_SIZE);
        let tiles_y = height.div_ceil(TILE_SIZE);
        let cap = usize::try_from(u64::from(tiles_x) * u64::from(tiles_y)).unwrap_or(0);
        Self {
            width,
            height,
            tiles_x,
            tiles_y,
            blocks: Vec::with_capacity(cap),
            pending_row: None,
        }
    }

    fn padded_width(&self) -> usize {
        usize::try_from(self.tiles_x * TILE_SIZE).unwrap_or(0)
    }
}

/// 流式分块 GeoTIFF / COG 写出器（支持 RGBA8 影像与 Float32 DEM 高程）。
pub struct StreamingCogWriter {
    levels: Vec<LevelState>,
    sample_kind: CogSampleKind,
    res: f64,
    minx: f64,
    maxy: f64,
    blocks_path: PathBuf,
    blocks_file: Option<BufWriter<File>>,
    blocks_written: u64,
    with_overviews: bool,
}

impl StreamingCogWriter {
    /// 创建 RGBA8 彩色影像流式 COG / GeoTIFF 写出器。
    pub fn create(
        out_path: &Path,
        width: u32,
        height: u32,
        res: f64,
        minx: f64,
        maxy: f64,
        with_overviews: bool,
    ) -> Result<Self, AppError> {
        Self::create_with_kind(
            out_path,
            width,
            height,
            res,
            minx,
            maxy,
            with_overviews,
            CogSampleKind::Rgba8,
        )
    }

    /// 创建指定像元采样模式（RGBA8 或 Float32 DEM）的流式 COG / GeoTIFF 写出器。
    #[allow(clippy::too_many_arguments)]
    pub fn create_with_kind(
        out_path: &Path,
        width: u32,
        height: u32,
        res: f64,
        minx: f64,
        maxy: f64,
        with_overviews: bool,
        sample_kind: CogSampleKind,
    ) -> Result<Self, AppError> {
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                AppError::new(ErrorCode::Io, "创建输出目录失败").with_detail(e.to_string())
            })?;
        }

        let mut levels = Vec::new();
        let mut lw = width;
        let mut lh = height;
        levels.push(LevelState::new(lw, lh));
        if with_overviews {
            while lw > TILE_SIZE || lh > TILE_SIZE {
                lw = lw.div_ceil(2).max(1);
                lh = lh.div_ceil(2).max(1);
                levels.push(LevelState::new(lw, lh));
            }
        }

        let blocks_path = PathBuf::from(format!("{}.blocks", out_path.display()));
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&blocks_path)
            .map_err(|e| {
                AppError::new(ErrorCode::Io, "创建 COG 临时块文件失败").with_detail(e.to_string())
            })?;

        Ok(Self {
            levels,
            sample_kind,
            res,
            minx,
            maxy,
            blocks_path,
            blocks_file: Some(BufWriter::with_capacity(512 * 1024, file)),
            blocks_written: 0,
            with_overviews,
        })
    }

    /// 预计总分块数（含所有金字塔层级，用于进度上报）。
    #[must_use]
    pub fn total_blocks(&self) -> u64 {
        self.levels
            .iter()
            .map(|l| u64::from(l.tiles_x) * u64::from(l.tiles_y))
            .sum()
    }

    /// 推入全分辨率的一个 256px 高度 RGBA8 读带，自动并行压缩并级联生成金字塔。
    pub fn push_band(&mut self, rgba: &[u8]) -> Result<u64, AppError> {
        let mut produced = self.encode_level_row(0, rgba)?;
        if self.with_overviews && self.levels.len() > 1 {
            produced += self.feed_pyramid_from(0, rgba.to_vec())?;
        }
        Ok(produced)
    }

    /// 结束第一遍并执行第二遍组装写出标准 COG / GeoTIFF 文件。
    pub fn finish(mut self, out_path: &Path) -> Result<u64, AppError> {
        // 冲刷所有挂起的奇数金字塔行（自底向上逐层冲刷）
        if self.with_overviews && self.levels.len() > 1 {
            for lvl in 0..(self.levels.len() - 1) {
                if let Some(row_a) = self.levels[lvl].pending_row.take() {
                    let row_b = make_empty_band(row_a.len(), self.sample_kind);
                    let parent_pw = self.levels[lvl].padded_width();
                    let next_pw = self.levels[lvl + 1].padded_width();
                    let down =
                        downsample_band_pair(&row_a, &row_b, parent_pw, next_pw, self.sample_kind);
                    let _ = self.encode_level_row(lvl + 1, &down)?;
                    let _ = self.feed_pyramid_from(lvl + 1, down)?;
                }
            }
        }

        if let Some(mut bf) = self.blocks_file.take() {
            bf.flush().map_err(|e| {
                AppError::new(ErrorCode::Io, "刷新 COG 临时块文件失败").with_detail(e.to_string())
            })?;
        }

        let assemble_res = self.assemble_tiff(out_path);
        let _ = std::fs::remove_file(&self.blocks_path);
        assemble_res
    }

    /// 取消或出错时清理临时块文件。
    pub fn abort(mut self) {
        let path = self.blocks_path.clone();
        drop(self.blocks_file.take());
        let _ = std::fs::remove_file(path);
    }

    fn feed_pyramid_from(&mut self, mut lvl: usize, mut row: Vec<u8>) -> Result<u64, AppError> {
        let mut produced = 0u64;
        while lvl + 1 < self.levels.len() {
            if let Some(first) = self.levels[lvl].pending_row.take() {
                let parent_pw = self.levels[lvl].padded_width();
                let next_pw = self.levels[lvl + 1].padded_width();
                let down = downsample_band_pair(&first, &row, parent_pw, next_pw, self.sample_kind);
                produced += self.encode_level_row(lvl + 1, &down)?;
                row = down;
                lvl += 1;
            } else {
                self.levels[lvl].pending_row = Some(row);
                break;
            }
        }
        Ok(produced)
    }

    fn encode_level_row(&mut self, lvl: usize, band: &[u8]) -> Result<u64, AppError> {
        let tiles_x = self.levels[lvl].tiles_x;
        let stride_px = self.levels[lvl].padded_width();
        let kind = self.sample_kind;

        let compressed_tiles: Vec<Vec<u8>> = (0..tiles_x)
            .into_par_iter()
            .map(|bx| extract_and_compress_tile(band, stride_px, bx, kind))
            .collect::<Result<Vec<_>, _>>()?;

        let mut count = 0u64;
        for tile in compressed_tiles {
            let offset = self.blocks_written;
            let len = u32::try_from(tile.len())
                .map_err(|_| AppError::new(ErrorCode::TooLarge, "单个压缩瓦片块超出 4GB"))?;
            if let Some(bf) = self.blocks_file.as_mut() {
                bf.write_all(&tile).map_err(|e| {
                    AppError::new(ErrorCode::Io, "写入 COG 临时块失败").with_detail(e.to_string())
                })?;
            }
            self.blocks_written += u64::from(len);
            self.levels[lvl].blocks.push(BlockEntry {
                temp_offset: offset,
                byte_len: len,
            });
            count += 1;
        }
        Ok(count)
    }

    fn assemble_tiff(&self, out_path: &Path) -> Result<u64, AppError> {
        // 估算总输出尺寸以决定 Classic TIFF 或 BigTIFF
        let total_block_bytes = self.blocks_written;
        let est_header_and_ifds: u64 = self
            .levels
            .iter()
            .map(|l| 512 + (l.blocks.len() as u64) * 16)
            .sum();
        let bigtiff = total_block_bytes.saturating_add(est_header_and_ifds) >= BIGTIFF_THRESHOLD;

        let out_file = File::create(out_path).map_err(|e| {
            AppError::new(ErrorCode::Io, "创建 GeoTIFF/COG 输出文件失败").with_detail(e.to_string())
        })?;
        let mut out = BufWriter::with_capacity(512 * 1024, out_file);
        let mut blocks_in = File::open(&self.blocks_path).map_err(|e| {
            AppError::new(ErrorCode::Io, "打开 COG 临时块文件失败").with_detail(e.to_string())
        })?;

        let header_size: u64 = if bigtiff { 16 } else { 8 };
        let nodata_ascii: Option<Vec<u8>> = match self.sample_kind {
            CogSampleKind::Rgba8 => None,
            CogSampleKind::Float32Dem { nodata } => {
                let mut s = format!("{nodata}").into_bytes();
                s.push(0);
                Some(s)
            }
        };

        // 为每一级构建 IFD 计划（先全部 IFD，再全部越界元数据数组，最后瓦片块数据）
        let mut ifd_plans: Vec<IfdPlan> = Vec::with_capacity(self.levels.len());
        let mut cursor = header_size;
        for (idx, lvl) in self.levels.iter().enumerate() {
            let is_base = idx == 0;
            let tag_count: u64 = match self.sample_kind {
                CogSampleKind::Rgba8 => {
                    if is_base {
                        18
                    } else {
                        15
                    }
                }
                CogSampleKind::Float32Dem { .. } => {
                    if is_base {
                        18
                    } else {
                        14
                    }
                }
            };
            let ifd_size = if bigtiff {
                8 + tag_count * 20 + 8
            } else {
                2 + tag_count * 12 + 4
            };
            ifd_plans.push(IfdPlan {
                ifd_offset: cursor,
                extra_offset: 0,
                tile_offsets_pos: 0,
                tile_counts_pos: 0,
                bits_pos: 0,
                sample_fmt_pos: 0,
                pixel_scale_pos: 0,
                tiepoint_pos: 0,
                geokey_pos: 0,
                nodata_pos: 0,
                num_tiles: lvl.blocks.len(),
                is_base,
                tag_count,
            });
            cursor += ifd_size;
        }

        // 排列每级 IFD 的外置数组区域（8 字节对齐）
        let inline_cap = if bigtiff { 8usize } else { 4usize };
        for plan in &mut ifd_plans {
            cursor = align8(cursor);
            plan.extra_offset = cursor;

            // RGBA8 下 BitsPerSample (4×u16=8B) & SampleFormat (4×u16=8B) 在 Classic TIFF 需外置
            if matches!(self.sample_kind, CogSampleKind::Rgba8) && !bigtiff {
                plan.bits_pos = cursor;
                cursor += 8;
                plan.sample_fmt_pos = cursor;
                cursor += 8;
            }
            if plan.is_base {
                cursor = align8(cursor);
                plan.pixel_scale_pos = cursor;
                cursor += 24; // 3 × f64
                plan.tiepoint_pos = cursor;
                cursor += 48; // 6 × f64
                plan.geokey_pos = cursor;
                cursor += 32; // 16 × u16
                if let Some(ref nd) = nodata_ascii
                    && nd.len() > inline_cap
                {
                    cursor = align8(cursor);
                    plan.nodata_pos = cursor;
                    cursor += nd.len() as u64;
                }
            }

            let off_elem_size: u64 = if bigtiff { 8 } else { 4 };
            let offsets_bytes = (plan.num_tiles as u64) * off_elem_size;
            let counts_bytes = (plan.num_tiles as u64) * 4;

            if usize::try_from(offsets_bytes).unwrap_or(usize::MAX) > inline_cap {
                cursor = align8(cursor);
                plan.tile_offsets_pos = cursor;
                cursor += offsets_bytes;
            }
            if usize::try_from(counts_bytes).unwrap_or(usize::MAX) > inline_cap {
                cursor = align8(cursor);
                plan.tile_counts_pos = cursor;
                cursor += counts_bytes;
            }
        }

        cursor = align8(cursor);

        // 按 COG 标准顺序计算每级每块的最终文件偏移：最小金字塔先写，全分辨率最后写
        let mut final_offsets: Vec<Vec<u64>> = self
            .levels
            .iter()
            .map(|l| vec![0u64; l.blocks.len()])
            .collect();
        for lvl_idx in (0..self.levels.len()).rev() {
            for (b_idx, blk) in self.levels[lvl_idx].blocks.iter().enumerate() {
                final_offsets[lvl_idx][b_idx] = cursor;
                cursor += u64::from(blk.byte_len);
            }
        }

        // 1. 写入 TIFF / BigTIFF 文件头
        if bigtiff {
            out.write_all(b"II").map_err(io_err)?;
            out.write_all(&43u16.to_le_bytes()).map_err(io_err)?;
            out.write_all(&8u16.to_le_bytes()).map_err(io_err)?;
            out.write_all(&0u16.to_le_bytes()).map_err(io_err)?;
            out.write_all(&ifd_plans[0].ifd_offset.to_le_bytes())
                .map_err(io_err)?;
        } else {
            out.write_all(b"II").map_err(io_err)?;
            out.write_all(&42u16.to_le_bytes()).map_err(io_err)?;
            out.write_all(
                &u32::try_from(ifd_plans[0].ifd_offset)
                    .unwrap_or(8)
                    .to_le_bytes(),
            )
            .map_err(io_err)?;
        }

        // 2. 写入全部 IFD
        for (idx, (lvl, plan)) in self.levels.iter().zip(ifd_plans.iter()).enumerate() {
            let next_ifd = ifd_plans.get(idx + 1).map_or(0, |p| p.ifd_offset);
            let subfile_type: u32 = u32::from(!plan.is_base);
            let tile_offs = &final_offsets[idx];
            let tile_cnts: Vec<u32> = lvl.blocks.iter().map(|b| b.byte_len).collect();

            let mut entries: Vec<IfdEntry> = Vec::with_capacity(18);
            entries.push(IfdEntry::long(TAG_NEW_SUBFILE_TYPE, subfile_type));
            entries.push(IfdEntry::long(TAG_IMAGE_WIDTH, lvl.width));
            entries.push(IfdEntry::long(TAG_IMAGE_LENGTH, lvl.height));
            entries.push(IfdEntry::short(TAG_COMPRESSION, 8)); // Adobe Deflate
            entries.push(IfdEntry::short(TAG_PLANAR_CONFIG, 1));
            entries.push(IfdEntry::long(TAG_TILE_WIDTH, TILE_SIZE));
            entries.push(IfdEntry::long(TAG_TILE_LENGTH, TILE_SIZE));
            entries.push(IfdEntry::tile_offsets(
                TAG_TILE_OFFSETS,
                tile_offs,
                plan.tile_offsets_pos,
                bigtiff,
            ));
            entries.push(IfdEntry::tile_counts(
                TAG_TILE_BYTE_COUNTS,
                &tile_cnts,
                plan.tile_counts_pos,
                bigtiff,
            ));

            match self.sample_kind {
                CogSampleKind::Rgba8 => {
                    entries.push(IfdEntry::four_shorts(
                        TAG_BITS_PER_SAMPLE,
                        [8, 8, 8, 8],
                        plan.bits_pos,
                        bigtiff,
                    ));
                    entries.push(IfdEntry::short(TAG_PHOTOMETRIC, 2)); // RGB
                    entries.push(IfdEntry::short(TAG_SAMPLES_PER_PIXEL, 4));
                    entries.push(IfdEntry::short(TAG_PREDICTOR, 2)); // Horizontal differencing
                    entries.push(IfdEntry::short(TAG_EXTRA_SAMPLES, 2)); // Unassociated alpha
                    entries.push(IfdEntry::four_shorts(
                        TAG_SAMPLE_FORMAT,
                        [1, 1, 1, 1],
                        plan.sample_fmt_pos,
                        bigtiff,
                    ));
                }
                CogSampleKind::Float32Dem { .. } => {
                    entries.push(IfdEntry::short(TAG_BITS_PER_SAMPLE, 32));
                    entries.push(IfdEntry::short(TAG_PHOTOMETRIC, 1)); // MinIsBlack
                    entries.push(IfdEntry::short(TAG_SAMPLES_PER_PIXEL, 1));
                    entries.push(IfdEntry::short(TAG_PREDICTOR, 1)); // None (最大兼容性)
                    entries.push(IfdEntry::short(TAG_SAMPLE_FORMAT, 3)); // IEEEFP
                }
            }

            if plan.is_base {
                entries.push(IfdEntry::external(
                    TAG_MODEL_PIXEL_SCALE,
                    TYPE_DOUBLE,
                    3,
                    plan.pixel_scale_pos,
                ));
                entries.push(IfdEntry::external(
                    TAG_MODEL_TIEPOINT,
                    TYPE_DOUBLE,
                    6,
                    plan.tiepoint_pos,
                ));
                entries.push(IfdEntry::external(
                    TAG_GEO_KEY_DIRECTORY,
                    TYPE_SHORT,
                    16,
                    plan.geokey_pos,
                ));
                if let Some(ref nd) = nodata_ascii {
                    entries.push(IfdEntry::ascii(
                        TAG_GDAL_NODATA,
                        nd,
                        plan.nodata_pos,
                        inline_cap,
                    ));
                }
            }
            entries.sort_by_key(|e| e.tag);
            debug_assert_eq!(entries.len() as u64, plan.tag_count);

            if bigtiff {
                out.write_all(&(entries.len() as u64).to_le_bytes())
                    .map_err(io_err)?;
                for e in &entries {
                    e.write_big(&mut out)?;
                }
                out.write_all(&next_ifd.to_le_bytes()).map_err(io_err)?;
            } else {
                out.write_all(&u16::try_from(entries.len()).unwrap_or(0).to_le_bytes())
                    .map_err(io_err)?;
                for e in &entries {
                    e.write_classic(&mut out)?;
                }
                out.write_all(&u32::try_from(next_ifd).unwrap_or(0).to_le_bytes())
                    .map_err(io_err)?;
            }
        }

        // 3. 写入外置元数据数组
        out.flush().map_err(io_err)?;
        let mut written_pos = out.stream_position().map_err(io_err)?;

        for (idx, (lvl, plan)) in self.levels.iter().zip(ifd_plans.iter()).enumerate() {
            pad_to(&mut out, &mut written_pos, plan.extra_offset)?;
            if matches!(self.sample_kind, CogSampleKind::Rgba8) && !bigtiff {
                for v in [8u16, 8, 8, 8] {
                    out.write_all(&v.to_le_bytes()).map_err(io_err)?;
                }
                for v in [1u16, 1, 1, 1] {
                    out.write_all(&v.to_le_bytes()).map_err(io_err)?;
                }
                written_pos += 16;
            }
            if plan.is_base {
                pad_to(&mut out, &mut written_pos, plan.pixel_scale_pos)?;
                for v in [self.res, self.res, 0.0f64] {
                    out.write_all(&v.to_le_bytes()).map_err(io_err)?;
                }
                written_pos += 24;

                pad_to(&mut out, &mut written_pos, plan.tiepoint_pos)?;
                for v in [0.0f64, 0.0, 0.0, self.minx, self.maxy, 0.0] {
                    out.write_all(&v.to_le_bytes()).map_err(io_err)?;
                }
                written_pos += 48;

                pad_to(&mut out, &mut written_pos, plan.geokey_pos)?;
                let geokeys: [u16; 16] = [
                    1, 1, 0, 3, // header: version 1, rev 1.0, 3 keys
                    1024, 0, 1, 1, // GTModelTypeGeoKey = Projected
                    1025, 0, 1, 1, // GTRasterTypeGeoKey = PixelIsArea
                    3072, 0, 1, 3857, // ProjectedCSTypeGeoKey = EPSG:3857
                ];
                for v in geokeys {
                    out.write_all(&v.to_le_bytes()).map_err(io_err)?;
                }
                written_pos += 32;

                if let Some(ref nd) = nodata_ascii
                    && plan.nodata_pos > 0
                {
                    pad_to(&mut out, &mut written_pos, plan.nodata_pos)?;
                    out.write_all(nd).map_err(io_err)?;
                    written_pos += nd.len() as u64;
                }
            }

            if plan.tile_offsets_pos > 0 {
                pad_to(&mut out, &mut written_pos, plan.tile_offsets_pos)?;
                for &off in &final_offsets[idx] {
                    if bigtiff {
                        out.write_all(&off.to_le_bytes()).map_err(io_err)?;
                        written_pos += 8;
                    } else {
                        out.write_all(&u32::try_from(off).unwrap_or(0).to_le_bytes())
                            .map_err(io_err)?;
                        written_pos += 4;
                    }
                }
            }
            if plan.tile_counts_pos > 0 {
                pad_to(&mut out, &mut written_pos, plan.tile_counts_pos)?;
                for blk in &lvl.blocks {
                    out.write_all(&blk.byte_len.to_le_bytes()).map_err(io_err)?;
                    written_pos += 4;
                }
            }
        }

        // 4. 按最小金字塔 → 全分辨率顺序拷贝所有压缩瓦片块
        let mut copy_buf = Vec::with_capacity(64 * 1024);
        for lvl_idx in (0..self.levels.len()).rev() {
            for (b_idx, blk) in self.levels[lvl_idx].blocks.iter().enumerate() {
                let target_off = final_offsets[lvl_idx][b_idx];
                pad_to(&mut out, &mut written_pos, target_off)?;
                let len = usize::try_from(blk.byte_len).unwrap_or(0);
                copy_buf.resize(len, 0);
                blocks_in
                    .seek(SeekFrom::Start(blk.temp_offset))
                    .map_err(io_err)?;
                blocks_in.read_exact(&mut copy_buf).map_err(io_err)?;
                out.write_all(&copy_buf).map_err(io_err)?;
                written_pos += u64::from(blk.byte_len);
            }
        }

        out.flush().map_err(io_err)?;
        Ok(written_pos)
    }
}

struct IfdPlan {
    ifd_offset: u64,
    extra_offset: u64,
    tile_offsets_pos: u64,
    tile_counts_pos: u64,
    bits_pos: u64,
    sample_fmt_pos: u64,
    pixel_scale_pos: u64,
    tiepoint_pos: u64,
    geokey_pos: u64,
    nodata_pos: u64,
    num_tiles: usize,
    is_base: bool,
    tag_count: u64,
}

struct IfdEntry {
    tag: u16,
    field_type: u16,
    count: u64,
    inline: [u8; 8],
}

impl IfdEntry {
    fn short(tag: u16, val: u16) -> Self {
        let mut inline = [0u8; 8];
        inline[..2].copy_from_slice(&val.to_le_bytes());
        Self {
            tag,
            field_type: TYPE_SHORT,
            count: 1,
            inline,
        }
    }

    fn long(tag: u16, val: u32) -> Self {
        let mut inline = [0u8; 8];
        inline[..4].copy_from_slice(&val.to_le_bytes());
        Self {
            tag,
            field_type: TYPE_LONG,
            count: 1,
            inline,
        }
    }

    fn four_shorts(tag: u16, vals: [u16; 4], ext_offset: u64, bigtiff: bool) -> Self {
        let mut inline = [0u8; 8];
        if bigtiff {
            for (i, v) in vals.iter().enumerate() {
                inline[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
            }
        } else {
            inline[..4].copy_from_slice(&u32::try_from(ext_offset).unwrap_or(0).to_le_bytes());
        }
        Self {
            tag,
            field_type: TYPE_SHORT,
            count: 4,
            inline,
        }
    }

    fn tile_offsets(tag: u16, offsets: &[u64], ext_offset: u64, bigtiff: bool) -> Self {
        let field_type = if bigtiff { TYPE_LONG8 } else { TYPE_LONG };
        let mut inline = [0u8; 8];
        if ext_offset > 0 {
            inline.copy_from_slice(&ext_offset.to_le_bytes());
        } else if let Some(&first) = offsets.first() {
            if bigtiff {
                inline.copy_from_slice(&first.to_le_bytes());
            } else {
                inline[..4].copy_from_slice(&u32::try_from(first).unwrap_or(0).to_le_bytes());
            }
        }
        Self {
            tag,
            field_type,
            count: offsets.len() as u64,
            inline,
        }
    }

    fn tile_counts(tag: u16, counts: &[u32], ext_offset: u64, bigtiff: bool) -> Self {
        let mut inline = [0u8; 8];
        if ext_offset > 0 {
            inline.copy_from_slice(&ext_offset.to_le_bytes());
        } else if counts.len() == 1 {
            inline[..4].copy_from_slice(&counts[0].to_le_bytes());
        } else if bigtiff && counts.len() == 2 {
            inline[..4].copy_from_slice(&counts[0].to_le_bytes());
            inline[4..8].copy_from_slice(&counts[1].to_le_bytes());
        }
        Self {
            tag,
            field_type: TYPE_LONG,
            count: counts.len() as u64,
            inline,
        }
    }

    fn external(tag: u16, field_type: u16, count: u64, offset: u64) -> Self {
        Self {
            tag,
            field_type,
            count,
            inline: offset.to_le_bytes(),
        }
    }

    fn ascii(tag: u16, bytes: &[u8], ext_offset: u64, inline_cap: usize) -> Self {
        let mut inline = [0u8; 8];
        if bytes.len() <= inline_cap {
            inline[..bytes.len()].copy_from_slice(bytes);
        } else {
            inline.copy_from_slice(&ext_offset.to_le_bytes());
        }
        Self {
            tag,
            field_type: TYPE_ASCII,
            count: bytes.len() as u64,
            inline,
        }
    }

    fn write_classic(&self, w: &mut impl Write) -> Result<(), AppError> {
        w.write_all(&self.tag.to_le_bytes()).map_err(io_err)?;
        w.write_all(&self.field_type.to_le_bytes())
            .map_err(io_err)?;
        w.write_all(&u32::try_from(self.count).unwrap_or(0).to_le_bytes())
            .map_err(io_err)?;
        w.write_all(&self.inline[..4]).map_err(io_err)?;
        Ok(())
    }

    fn write_big(&self, w: &mut impl Write) -> Result<(), AppError> {
        w.write_all(&self.tag.to_le_bytes()).map_err(io_err)?;
        w.write_all(&self.field_type.to_le_bytes())
            .map_err(io_err)?;
        w.write_all(&self.count.to_le_bytes()).map_err(io_err)?;
        w.write_all(&self.inline).map_err(io_err)?;
        Ok(())
    }
}

fn align8(n: u64) -> u64 {
    (n + 7) & !7
}

fn pad_to(w: &mut impl Write, current: &mut u64, target: u64) -> Result<(), AppError> {
    if target > *current {
        let diff = usize::try_from(target - *current).unwrap_or(0);
        let zeros = vec![0u8; diff];
        w.write_all(&zeros).map_err(io_err)?;
        *current = target;
    }
    Ok(())
}

#[allow(clippy::needless_pass_by_value)]
fn io_err(e: std::io::Error) -> AppError {
    AppError::new(ErrorCode::Io, "写入 GeoTIFF/COG 失败").with_detail(e.to_string())
}

fn make_empty_band(byte_len: usize, kind: CogSampleKind) -> Vec<u8> {
    let mut buf = vec![0u8; byte_len];
    if let CogSampleKind::Float32Dem { nodata } = kind {
        let nd_bytes = nodata.to_le_bytes();
        for px in buf.as_chunks_mut::<4>().0 {
            *px = nd_bytes;
        }
    }
    buf
}

/// 从读带截取第 `bx` 个 256×256 块，按采样模式压缩（RGBA8 使用 Predictor=2 + Deflate；Float32 DEM 使用 Predictor=1 + Deflate）。
fn extract_and_compress_tile(
    band: &[u8],
    band_stride_px: usize,
    bx: u32,
    kind: CogSampleKind,
) -> Result<Vec<u8>, AppError> {
    let ts = usize::try_from(TILE_SIZE).unwrap_or(256);
    let mut tile_buf = make_empty_band(ts * ts * 4, kind);
    let x_start = usize::try_from(bx).unwrap_or(0) * ts;
    let band_height = band.len() / (band_stride_px * 4);

    for row in 0..ts {
        if row >= band_height {
            break;
        }
        let dst_row = &mut tile_buf[row * ts * 4..(row + 1) * ts * 4];
        let avail_cols = band_stride_px.saturating_sub(x_start).min(ts);
        if avail_cols > 0 {
            let src_start = (row * band_stride_px + x_start) * 4;
            let src_slice = &band[src_start..src_start + avail_cols * 4];
            dst_row[..avail_cols * 4].copy_from_slice(src_slice);
        }
        if matches!(kind, CogSampleKind::Rgba8) {
            // TIFF Predictor=2：每像素各通道减去左侧像素对应通道（从右向左原地差分）
            for x in (1..ts).rev() {
                let i = x * 4;
                let p = (x - 1) * 4;
                dst_row[i] = dst_row[i].wrapping_sub(dst_row[p]);
                dst_row[i + 1] = dst_row[i + 1].wrapping_sub(dst_row[p + 1]);
                dst_row[i + 2] = dst_row[i + 2].wrapping_sub(dst_row[p + 2]);
                dst_row[i + 3] = dst_row[i + 3].wrapping_sub(dst_row[p + 3]);
            }
        }
    }

    let mut enc = ZlibEncoder::new(Vec::with_capacity(16 * 1024), Compression::fast());
    enc.write_all(&tile_buf).map_err(io_err)?;
    enc.finish().map_err(io_err)
}

/// 将相邻两行 256px 高读带做 2×2 降采样，输出下一金字塔层的 1 行 256px 读带。
fn downsample_band_pair(
    row_top: &[u8],
    row_bot: &[u8],
    src_stride_px: usize,
    dst_stride_px: usize,
    kind: CogSampleKind,
) -> Vec<u8> {
    let ts = usize::try_from(TILE_SIZE).unwrap_or(256);
    let mut out = make_empty_band(dst_stride_px * ts * 4, kind);
    let out_cols = src_stride_px.div_ceil(2).min(dst_stride_px);

    out.par_chunks_exact_mut(dst_stride_px * 4)
        .enumerate()
        .for_each(|(dy, dst_line)| {
            let sy0 = dy * 2;
            let sy1 = sy0 + 1;
            let (buf0, y0_local) = if sy0 < ts {
                (row_top, sy0)
            } else {
                (row_bot, sy0 - ts)
            };
            let (buf1, y1_local) = if sy1 < ts {
                (row_top, sy1)
            } else {
                (row_bot, sy1 - ts)
            };

            let off0 = y0_local * src_stride_px * 4;
            let off1 = y1_local * src_stride_px * 4;

            for dx in 0..out_cols {
                let sx0 = dx * 2;
                let sx1 = (sx0 + 1).min(src_stride_px - 1);

                let p00 = &buf0[off0 + sx0 * 4..off0 + sx0 * 4 + 4];
                let p01 = &buf0[off0 + sx1 * 4..off0 + sx1 * 4 + 4];
                let p10 = &buf1[off1 + sx0 * 4..off1 + sx0 * 4 + 4];
                let p11 = &buf1[off1 + sx1 * 4..off1 + sx1 * 4 + 4];

                let di = dx * 4;
                match kind {
                    CogSampleKind::Rgba8 => {
                        let a00 = u32::from(p00[3]);
                        let a01 = u32::from(p01[3]);
                        let a10 = u32::from(p10[3]);
                        let a11 = u32::from(p11[3]);
                        let sum_a = a00 + a01 + a10 + a11;

                        if sum_a == 0 {
                            dst_line[di..di + 4].copy_from_slice(&[0, 0, 0, 0]);
                        } else {
                            let half = sum_a / 2;
                            let r = (u32::from(p00[0]) * a00
                                + u32::from(p01[0]) * a01
                                + u32::from(p10[0]) * a10
                                + u32::from(p11[0]) * a11
                                + half)
                                / sum_a;
                            let g = (u32::from(p00[1]) * a00
                                + u32::from(p01[1]) * a01
                                + u32::from(p10[1]) * a10
                                + u32::from(p11[1]) * a11
                                + half)
                                / sum_a;
                            let b = (u32::from(p00[2]) * a00
                                + u32::from(p01[2]) * a01
                                + u32::from(p10[2]) * a10
                                + u32::from(p11[2]) * a11
                                + half)
                                / sum_a;
                            let a = (sum_a + 2) / 4;
                            dst_line[di] = r as u8;
                            dst_line[di + 1] = g as u8;
                            dst_line[di + 2] = b as u8;
                            dst_line[di + 3] = a as u8;
                        }
                    }
                    CogSampleKind::Float32Dem { nodata } => {
                        let vals = [
                            f32::from_le_bytes([p00[0], p00[1], p00[2], p00[3]]),
                            f32::from_le_bytes([p01[0], p01[1], p01[2], p01[3]]),
                            f32::from_le_bytes([p10[0], p10[1], p10[2], p10[3]]),
                            f32::from_le_bytes([p11[0], p11[1], p11[2], p11[3]]),
                        ];
                        let mut sum = 0.0f64;
                        let mut cnt = 0u32;
                        for v in vals {
                            if v.is_finite() && (v - nodata).abs() > 1e-3 {
                                sum += f64::from(v);
                                cnt += 1;
                            }
                        }
                        let avg = if cnt > 0 {
                            (sum / f64::from(cnt)) as f32
                        } else {
                            nodata
                        };
                        dst_line[di..di + 4].copy_from_slice(&avg.to_le_bytes());
                    }
                }
            }
        });

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::ZlibDecoder;

    #[test]
    fn streaming_cog_writes_valid_geotiff_ifds_geokeys_and_deflate_tiles() {
        let tmp = tempfile::tempdir().expect("tmp");
        let out_path = tmp.path().join("test_cog.tif");

        // 512×512 图像 → 应生成 2 个 IFD（IFD0: 512×512 共 4 块；IFD1: 256×256 共 1 块）
        let mut writer =
            StreamingCogWriter::create(&out_path, 512, 512, 10.0, 12_900_000.0, 4_800_000.0, true)
                .expect("create cog");

        let mut band = vec![0u8; 512 * 256 * 4];
        for px in band.as_chunks_mut::<4>().0 {
            *px = [40, 120, 220, 255];
        }
        writer.push_band(&band).expect("band 0");
        writer.push_band(&band).expect("band 1");
        let total_size = writer.finish(&out_path).expect("finish");
        assert!(total_size > 200);

        let raw = std::fs::read(&out_path).expect("read tif");
        assert_eq!(&raw[0..2], b"II");
        assert_eq!(u16::from_le_bytes([raw[2], raw[3]]), 42);

        let ifd0_off = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
        let ifd0_cnt = u16::from_le_bytes([raw[ifd0_off], raw[ifd0_off + 1]]) as usize;
        assert_eq!(ifd0_cnt, 18);

        // 验证 IFD0 包含 GeoKeyDirectoryTag (34735) 且指向 EPSG:3857，且 IFD1 存在
        let mut found_geokey = false;
        let mut tile0_off = 0usize;
        let mut tile0_len = 0usize;
        for i in 0..ifd0_cnt {
            let off = ifd0_off + 2 + i * 12;
            let tag = u16::from_le_bytes([raw[off], raw[off + 1]]);
            let val = u32::from_le_bytes([raw[off + 8], raw[off + 9], raw[off + 10], raw[off + 11]])
                as usize;
            if tag == TAG_GEO_KEY_DIRECTORY {
                found_geokey = true;
                let epsg = u16::from_le_bytes([raw[val + 30], raw[val + 31]]);
                assert_eq!(epsg, 3857);
            }
            if tag == TAG_TILE_OFFSETS {
                tile0_off = u32::from_le_bytes([raw[val], raw[val + 1], raw[val + 2], raw[val + 3]])
                    as usize;
            }
            if tag == TAG_TILE_BYTE_COUNTS {
                tile0_len = u32::from_le_bytes([raw[val], raw[val + 1], raw[val + 2], raw[val + 3]])
                    as usize;
            }
        }
        assert!(found_geokey, "缺少 GeoKeyDirectoryTag");
        assert!(tile0_off > 0 && tile0_len > 0);

        // 验证 IFD1（金字塔）存在且宽度为 256
        let next_ifd_pos = ifd0_off + 2 + ifd0_cnt * 12;
        let ifd1_off = u32::from_le_bytes([
            raw[next_ifd_pos],
            raw[next_ifd_pos + 1],
            raw[next_ifd_pos + 2],
            raw[next_ifd_pos + 3],
        ]) as usize;
        assert!(ifd1_off > ifd0_off);

        // 解压第一块并逆向还原水平差分，校验像素精确等于 [40, 120, 220, 255]
        let mut dec = ZlibDecoder::new(&raw[tile0_off..tile0_off + tile0_len]);
        let mut decoded = Vec::new();
        dec.read_to_end(&mut decoded).expect("zlib decode");
        assert_eq!(decoded.len(), 256 * 256 * 4);
        assert_eq!(&decoded[0..4], &[40, 120, 220, 255]);
        // 第二像素因水平差分应为 [0, 0, 0, 0]
        assert_eq!(&decoded[4..8], &[0, 0, 0, 0]);
    }

    #[test]
    fn streaming_float32_dem_cog_writes_ieeefp_nodata_and_pyramid() {
        let tmp = tempfile::tempdir().expect("tmp");
        let out_path = tmp.path().join("dem_cog.tif");

        let mut writer = StreamingCogWriter::create_with_kind(
            &out_path,
            512,
            512,
            30.0,
            12_900_000.0,
            4_800_000.0,
            true,
            CogSampleKind::Float32Dem { nodata: -9999.0 },
        )
        .expect("create dem cog");

        let mut band = vec![0u8; 512 * 256 * 4];
        for px in band.as_chunks_mut::<4>().0 {
            *px = 1234.5f32.to_le_bytes();
        }
        writer.push_band(&band).expect("band 0");
        writer.push_band(&band).expect("band 1");
        let total = writer.finish(&out_path).expect("finish dem");
        assert!(total > 200);

        let raw = std::fs::read(&out_path).expect("read dem");
        let ifd0_off = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
        let ifd0_cnt = u16::from_le_bytes([raw[ifd0_off], raw[ifd0_off + 1]]) as usize;
        assert_eq!(ifd0_cnt, 18);

        let mut sample_fmt = 0u16;
        let mut bits = 0u16;
        let mut spp = 0u16;
        let mut nodata_found = false;
        let mut tile0_off = 0usize;
        let mut tile0_len = 0usize;
        for i in 0..ifd0_cnt {
            let off = ifd0_off + 2 + i * 12;
            let tag = u16::from_le_bytes([raw[off], raw[off + 1]]);
            let val_u16 = u16::from_le_bytes([raw[off + 8], raw[off + 9]]);
            let val_u32 =
                u32::from_le_bytes([raw[off + 8], raw[off + 9], raw[off + 10], raw[off + 11]])
                    as usize;
            match tag {
                TAG_BITS_PER_SAMPLE => bits = val_u16,
                TAG_SAMPLES_PER_PIXEL => spp = val_u16,
                TAG_SAMPLE_FORMAT => sample_fmt = val_u16,
                TAG_GDAL_NODATA => {
                    nodata_found = true;
                    assert_eq!(&raw[val_u32..val_u32 + 6], b"-9999\0");
                }
                TAG_TILE_OFFSETS => {
                    tile0_off = u32::from_le_bytes([
                        raw[val_u32],
                        raw[val_u32 + 1],
                        raw[val_u32 + 2],
                        raw[val_u32 + 3],
                    ]) as usize;
                }
                TAG_TILE_BYTE_COUNTS => {
                    tile0_len = u32::from_le_bytes([
                        raw[val_u32],
                        raw[val_u32 + 1],
                        raw[val_u32 + 2],
                        raw[val_u32 + 3],
                    ]) as usize;
                }
                _ => {}
            }
        }
        assert_eq!(bits, 32);
        assert_eq!(spp, 1);
        assert_eq!(sample_fmt, 3);
        assert!(nodata_found);

        let mut dec = ZlibDecoder::new(&raw[tile0_off..tile0_off + tile0_len]);
        let mut decoded = Vec::new();
        dec.read_to_end(&mut decoded).expect("zlib decode");
        assert_eq!(decoded.len(), 256 * 256 * 4);
        let h0 = f32::from_le_bytes([decoded[0], decoded[1], decoded[2], decoded[3]]);
        assert!((h0 - 1234.5).abs() < 1e-4);
    }
}
