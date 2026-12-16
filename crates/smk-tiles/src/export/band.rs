//! 流式读带引擎（`BandReader`）、多边形像素裁剪掩膜与 GCJ-02 → WGS84 纠偏采样器（`GcjResampler`）。

use crate::export::source::TileDataSource;
use bytes::Bytes;
use image::RgbaImage;
use lru::LruCache;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use smk_core::AppError;
use smk_geo::{
    AreaSpec, LngLat, MAX_MERC, RowSpans, cover_frac, lnglat_to_tile_frac, merc_to_lnglat,
    wgs84_to_gcj02,
};
use std::num::NonZeroUsize;
use std::sync::Arc;

const TILE_PX: u32 = 256;
const GCJ_TILE_CACHE_CAP: usize = 64;

/// GCJ-02 → WGS84 纠偏重采样策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum GcjCorrection {
    /// 逐瓦片平移（速度快，误差 ≤ 1 px）
    PerTileShift,
    /// 逐像素 17×17 控制点双线性重采样（精度最高，误差 ≤ 0.5 px）
    PerPixel,
}

/// 连续瓦片坐标（WebMercatorQuad，y 轴向下）反算经纬度。
#[must_use]
pub fn tile_frac_to_lnglat(fx: f64, fy: f64, z: u8) -> LngLat {
    let n = f64::from(1u32 << z);
    let mx = -MAX_MERC + (fx / n) * (2.0 * MAX_MERC);
    let my = MAX_MERC - (fy / n) * (2.0 * MAX_MERC);
    merc_to_lnglat(mx, my)
}

/// 读带输出的瓦片窗口范围（闭区间 `[x0..=x1, y0..=y1]`）。
#[derive(Debug, Clone, Copy)]
pub struct BandWindow {
    /// 缩放级别
    pub z: u8,
    /// 起始瓦片 X
    pub x0: u32,
    /// 起始瓦片 Y
    pub y0: u32,
    /// 终止瓦片 X（含）
    pub x1: u32,
    /// 终止瓦片 Y（含）
    pub y1: u32,
}

/// 读带背景与裁剪样式参数。
pub struct BandStyle {
    /// 缺失瓦片填充色（RGBA）
    pub background: [u8; 4],
    /// 局部像素坐标系的裁剪掩膜（`0..width_px`, `0..height_px`）
    pub clip_mask: Option<RowSpans>,
    /// 裁剪区域外像素填充色（RGBA）
    pub clip_outside: [u8; 4],
}

/// 生成局部输出像素坐标系下的多边形裁剪掩膜（复用 `smk_geo::cover_frac`，支持全级别无溢出）。
#[must_use]
pub fn build_pixel_clip_mask(area: &AreaSpec, win: BandWindow) -> Option<RowSpans> {
    let width_px = win
        .x1
        .checked_sub(win.x0)?
        .checked_add(1)?
        .checked_mul(TILE_PX)?;
    let height_px = win
        .y1
        .checked_sub(win.y0)?
        .checked_add(1)?
        .checked_mul(TILE_PX)?;
    let x_origin = f64::from(win.x0) * f64::from(TILE_PX);
    let y_origin = f64::from(win.y0) * f64::from(TILE_PX);

    let mut polys = Vec::with_capacity(area.geometry.polygons.len());
    for rings in &area.geometry.polygons {
        let mut frac_rings = Vec::with_capacity(rings.len());
        for ring in rings {
            let mut frac_ring = Vec::with_capacity(ring.len());
            for &[lng, lat] in ring {
                let (fx, fy) = lnglat_to_tile_frac(LngLat { lng, lat }, win.z);
                frac_ring.push((
                    fx * f64::from(TILE_PX) - x_origin,
                    fy * f64::from(TILE_PX) - y_origin,
                ));
            }
            frac_rings.push(frac_ring);
        }
        polys.push(frac_rings);
    }

    Some(cover_frac(&polys, width_px, height_px, 0))
}

/// 读带结果（一行瓦片，高度固定为 256 px）。
pub struct Band {
    /// 当前处理的输出瓦片行号（XYZ）
    pub y_tile: u32,
    /// 像素总宽
    pub width_px: u32,
    /// 该行实际处理的输出瓦片数
    pub tiles_count: u32,
    /// `width_px * 256 * 4` RGBA8 像素数据
    pub rgba: Vec<u8>,
}

/// 解码单张瓦片字节为 256×256 RGBA8（尺寸不符时自动缩放至 256×256）。
fn decode_tile_rgba(raw: &[u8]) -> Option<RgbaImage> {
    let dyn_img = image::load_from_memory(raw).ok()?;
    let rgba = dyn_img.to_rgba8();
    if rgba.width() == TILE_PX && rgba.height() == TILE_PX {
        Some(rgba)
    } else {
        Some(image::imageops::resize(
            &rgba,
            TILE_PX,
            TILE_PX,
            image::imageops::FilterType::Triangle,
        ))
    }
}

/// 对一个 256px 高度的读带应用局部像素级多边形裁剪掩膜（区域外像素置为 `outside_rgba`）。
fn apply_clip_mask_to_band(
    rgba: &mut [u8],
    width_px: u32,
    y0_tile: u32,
    y_tile: u32,
    mask: &RowSpans,
    outside_rgba: [u8; 4],
) {
    let y_px_start = y_tile.saturating_sub(y0_tile).saturating_mul(TILE_PX);
    let w = usize::try_from(width_px).unwrap_or(0);

    for row in 0..usize::try_from(TILE_PX).unwrap_or(256) {
        let py = y_px_start + u32::try_from(row).unwrap_or(0);
        let row_slice = &mut rgba[row * w * 4..(row + 1) * w * 4];
        let row_entries = mask.rows_in(py, py);
        let Some((_, spans)) = row_entries.first() else {
            // 整行均在裁剪区域之外
            for px in row_slice.as_chunks_mut::<4>().0 {
                *px = outside_rgba;
            }
            continue;
        };

        // 标记并仅清空区间之外的像素（Range 为半开区间 [start, end)）
        let mut cursor = 0usize;
        for r in spans {
            let ls = usize::try_from(r.start).unwrap_or(w).min(w);
            let le = usize::try_from(r.end).unwrap_or(w).min(w);
            if ls > cursor {
                for px in row_slice[cursor * 4..ls * 4].as_chunks_mut::<4>().0 {
                    *px = outside_rgba;
                }
            }
            cursor = cursor.max(le);
            if cursor >= w {
                break;
            }
        }
        if cursor < w {
            for px in row_slice[cursor * 4..w * 4].as_chunks_mut::<4>().0 {
                *px = outside_rgba;
            }
        }
    }
}

/// 常规无纠偏流式读带器（支持散文件与 MBTiles，rayon 并行解码）。
pub struct DirectBandReader<'a> {
    source: &'a TileDataSource,
    win: BandWindow,
    y_next: u32,
    style: BandStyle,
}

impl<'a> DirectBandReader<'a> {
    /// 构造常规流式读带器。
    #[must_use]
    pub const fn new(source: &'a TileDataSource, win: BandWindow, style: BandStyle) -> Self {
        Self {
            source,
            win,
            y_next: win.y0,
            style,
        }
    }

    /// 读取下一行瓦片并合成为 `width_px × 256 × 4` RGBA8 读带。
    pub fn next_band(&mut self) -> Result<Option<Band>, AppError> {
        if self.y_next > self.win.y1 {
            return Ok(None);
        }
        let y = self.y_next;
        self.y_next = self.y_next.saturating_add(1);

        let cols = self.win.x1 - self.win.x0 + 1;
        let width_px = cols * TILE_PX;
        let stride = usize::try_from(width_px).unwrap_or(0);
        let ts = usize::try_from(TILE_PX).unwrap_or(256);

        let mut rgba = vec![0u8; stride * ts * 4];
        if self.style.background != [0, 0, 0, 0] {
            for px in rgba.as_chunks_mut::<4>().0 {
                *px = self.style.background;
            }
        }

        let raw_tiles: Vec<(u32, Bytes)> =
            self.source
                .read_row(self.win.z, y, self.win.x0, self.win.x1)?;
        let decoded: Vec<(u32, RgbaImage)> = raw_tiles
            .into_par_iter()
            .filter_map(|(x, bytes)| decode_tile_rgba(&bytes).map(|img| (x, img)))
            .collect();

        for (x, img) in decoded {
            let col_off = usize::try_from(x - self.win.x0).unwrap_or(0) * ts;
            let src_raw = img.as_raw();
            for row in 0..ts {
                let dst_start = (row * stride + col_off) * 4;
                let src_start = row * ts * 4;
                rgba[dst_start..dst_start + ts * 4]
                    .copy_from_slice(&src_raw[src_start..src_start + ts * 4]);
            }
        }

        if let Some(mask) = &self.style.clip_mask {
            apply_clip_mask_to_band(
                &mut rgba,
                width_px,
                self.win.y0,
                y,
                mask,
                self.style.clip_outside,
            );
        }

        Ok(Some(Band {
            y_tile: y,
            width_px,
            tiles_count: cols,
            rgba,
        }))
    }
}

/// GCJ-02 → WGS84 纠偏流式读带器（支持 `PerTileShift` 与 `PerPixel` 双线性重采样）。
pub struct GcjCorrectedBandReader<'a> {
    source: &'a TileDataSource,
    win: BandWindow,
    y_next: u32,
    mode: GcjCorrection,
    style: BandStyle,
    tile_cache: LruCache<(u32, u32), Option<Arc<RgbaImage>>>,
}

impl<'a> GcjCorrectedBandReader<'a> {
    /// 构造 GCJ-02 → WGS84 纠偏流式读带器。
    #[must_use]
    pub fn new(
        source: &'a TileDataSource,
        win: BandWindow,
        mode: GcjCorrection,
        style: BandStyle,
    ) -> Self {
        let cap = NonZeroUsize::new(GCJ_TILE_CACHE_CAP).expect("non-zero cache cap");
        Self {
            source,
            win,
            y_next: win.y0,
            mode,
            style,
            tile_cache: LruCache::new(cap),
        }
    }

    fn load_src_tile(&mut self, sx: i64, sy: i64) -> Result<Option<Arc<RgbaImage>>, AppError> {
        let max_tile = 1i64 << u32::from(self.win.z);
        if sx < 0 || sy < 0 || sx >= max_tile || sy >= max_tile {
            return Ok(None);
        }
        let key = (sx as u32, sy as u32);
        if let Some(hit) = self.tile_cache.get(&key) {
            return Ok(hit.clone());
        }
        let loaded = match self.source.get_tile(self.win.z, key.0, key.1)? {
            Some(bytes) => decode_tile_rgba(&bytes).map(Arc::new),
            None => None,
        };
        self.tile_cache.put(key, loaded.clone());
        Ok(loaded)
    }

    /// 预热采样单个输出瓦片所需的全部源瓦片（最多跨越 2×2 或 3×3 个源瓦片），随后可无锁并行采样。
    fn sample_output_tile(&mut self, tx: u32, ty: u32) -> Result<Vec<u8>, AppError> {
        let ts = usize::try_from(TILE_PX).unwrap_or(256);
        let base_gx = f64::from(tx) * 256.0;
        let base_gy = f64::from(ty) * 256.0;

        // 计算控制点偏移网格（PerTileShift = 1×1 常量；PerPixel = 17×17 控制点）
        let (dx_const, dy_const, ctrl_grid) = match self.mode {
            GcjCorrection::PerTileShift => {
                let c_wgs =
                    tile_frac_to_lnglat(f64::from(tx) + 0.5, f64::from(ty) + 0.5, self.win.z);
                let c_gcj = wgs84_to_gcj02(c_wgs);
                let (fcx, fcy) = lnglat_to_tile_frac(c_gcj, self.win.z);
                let dx = (fcx - (f64::from(tx) + 0.5)) * 256.0;
                let dy = (fcy - (f64::from(ty) + 0.5)) * 256.0;
                (dx, dy, None)
            }
            GcjCorrection::PerPixel => {
                let mut grid = [[(0.0f64, 0.0f64); 17]; 17];
                for (gj, row) in grid.iter_mut().enumerate() {
                    let py = (gj as f64) * 16.0;
                    let fy_wgs = (base_gy + py + 0.5) / 256.0;
                    for (gi, cell) in row.iter_mut().enumerate() {
                        let px = (gi as f64) * 16.0;
                        let fx_wgs = (base_gx + px + 0.5) / 256.0;
                        let p_wgs = tile_frac_to_lnglat(fx_wgs, fy_wgs, self.win.z);
                        let p_gcj = wgs84_to_gcj02(p_wgs);
                        let (fgx, fgy) = lnglat_to_tile_frac(p_gcj, self.win.z);
                        *cell = ((fgx - fx_wgs) * 256.0, (fgy - fy_wgs) * 256.0);
                    }
                }
                (0.0, 0.0, Some(grid))
            }
        };

        // 计算源像素包围盒以预加载所需源瓦片窗口
        let (min_dx, max_dx, min_dy, max_dy) = if let Some(ref grid) = ctrl_grid {
            let mut mnx = f64::INFINITY;
            let mut mxx = f64::NEG_INFINITY;
            let mut mny = f64::INFINITY;
            let mut mxy = f64::NEG_INFINITY;
            for row in grid {
                for &(dx, dy) in row {
                    mnx = mnx.min(dx);
                    mxx = mxx.max(dx);
                    mny = mny.min(dy);
                    mxy = mxy.max(dy);
                }
            }
            (mnx, mxx, mny, mxy)
        } else {
            (dx_const, dx_const, dy_const, dy_const)
        };

        let sx_min = ((base_gx + min_dx).floor() as i64).div_euclid(256);
        let sx_max = ((base_gx + 255.0 + max_dx).ceil() as i64).div_euclid(256);
        let sy_min = ((base_gy + min_dy).floor() as i64).div_euclid(256);
        let sy_max = ((base_gy + 255.0 + max_dy).ceil() as i64).div_euclid(256);

        let win_cols = usize::try_from((sx_max - sx_min + 1).max(1)).unwrap_or(1);
        let win_rows = usize::try_from((sy_max - sy_min + 1).max(1)).unwrap_or(1);
        let mut tiles: Vec<Option<Arc<RgbaImage>>> = Vec::with_capacity(win_cols * win_rows);
        let mut any_present = false;
        for sy in sy_min..=sy_max {
            for sx in sx_min..=sx_max {
                let t = self.load_src_tile(sx, sy)?;
                if t.is_some() {
                    any_present = true;
                }
                tiles.push(t);
            }
        }

        let mut out = vec![0u8; ts * ts * 4];
        if !any_present {
            if self.style.background != [0, 0, 0, 0] {
                for px in out.as_chunks_mut::<4>().0 {
                    *px = self.style.background;
                }
            }
            return Ok(out);
        }

        let bg = self.style.background;
        let fetch_px = |ix: i64, iy: i64| -> [u8; 4] {
            let tile_x = ix.div_euclid(256);
            let tile_y = iy.div_euclid(256);
            if tile_x < sx_min || tile_x > sx_max || tile_y < sy_min || tile_y > sy_max {
                return bg;
            }
            let local_tx = usize::try_from(tile_x - sx_min).unwrap_or(0);
            let local_ty = usize::try_from(tile_y - sy_min).unwrap_or(0);
            let Some(Some(img)) = tiles.get(local_ty * win_cols + local_tx) else {
                return bg;
            };
            let lx = ix.rem_euclid(256) as u32;
            let ly = iy.rem_euclid(256) as u32;
            img.get_pixel(lx, ly).0
        };

        for py in 0..ts {
            for px in 0..ts {
                let (dx, dy) = if let Some(ref grid) = ctrl_grid {
                    let gx_cell = px / 16;
                    let gy_cell = py / 16;
                    let tx_f = ((px % 16) as f64) / 16.0;
                    let ty_f = ((py % 16) as f64) / 16.0;
                    let (d00x, d00y) = grid[gy_cell][gx_cell];
                    let (d10x, d10y) = grid[gy_cell][gx_cell + 1];
                    let (d01x, d01y) = grid[gy_cell + 1][gx_cell];
                    let (d11x, d11y) = grid[gy_cell + 1][gx_cell + 1];
                    let top_x = d00x + (d10x - d00x) * tx_f;
                    let bot_x = d01x + (d11x - d01x) * tx_f;
                    let top_y = d00y + (d10y - d00y) * tx_f;
                    let bot_y = d01y + (d11y - d01y) * tx_f;
                    (
                        top_x + (bot_x - top_x) * ty_f,
                        top_y + (bot_y - top_y) * ty_f,
                    )
                } else {
                    (dx_const, dy_const)
                };

                let sx = base_gx + (px as f64) + dx;
                let sy = base_gy + (py as f64) + dy;
                let x0_i = sx.floor() as i64;
                let y0_i = sy.floor() as i64;
                let fx = sx - (x0_i as f64);
                let fy = sy - (y0_i as f64);

                let c00 = fetch_px(x0_i, y0_i);
                let c10 = fetch_px(x0_i + 1, y0_i);
                let c01 = fetch_px(x0_i, y0_i + 1);
                let c11 = fetch_px(x0_i + 1, y0_i + 1);

                let w00 = (1.0 - fx) * (1.0 - fy);
                let w10 = fx * (1.0 - fy);
                let w01 = (1.0 - fx) * fy;
                let w11 = fx * fy;

                let di = (py * ts + px) * 4;
                for ch in 0..4 {
                    let val = f64::from(c00[ch]) * w00
                        + f64::from(c10[ch]) * w10
                        + f64::from(c01[ch]) * w01
                        + f64::from(c11[ch]) * w11;
                    out[di + ch] = val.round().clamp(0.0, 255.0) as u8;
                }
            }
        }

        Ok(out)
    }

    /// 读取下一行纠偏后的输出读带（WGS84 WebMercator 网格）。
    pub fn next_band(&mut self) -> Result<Option<Band>, AppError> {
        if self.y_next > self.win.y1 {
            return Ok(None);
        }
        let y = self.y_next;
        self.y_next = self.y_next.saturating_add(1);

        let cols = self.win.x1 - self.win.x0 + 1;
        let width_px = cols * TILE_PX;
        let stride = usize::try_from(width_px).unwrap_or(0);
        let ts = usize::try_from(TILE_PX).unwrap_or(256);
        let mut rgba = vec![0u8; stride * ts * 4];

        for tx in self.win.x0..=self.win.x1 {
            let tile_rgba = self.sample_output_tile(tx, y)?;
            let col_off = usize::try_from(tx - self.win.x0).unwrap_or(0) * ts;
            for row in 0..ts {
                let dst_start = (row * stride + col_off) * 4;
                let src_start = row * ts * 4;
                rgba[dst_start..dst_start + ts * 4]
                    .copy_from_slice(&tile_rgba[src_start..src_start + ts * 4]);
            }
        }

        if let Some(mask) = &self.style.clip_mask {
            apply_clip_mask_to_band(
                &mut rgba,
                width_px,
                self.win.y0,
                y,
                mask,
                self.style.clip_outside,
            );
        }

        Ok(Some(Band {
            y_tile: y,
            width_px,
            tiles_count: cols,
            rgba,
        }))
    }
}

/// 统一流式读带器封装（根据是否开启 GCJ-02 纠偏自动分派）。
pub enum BandStream<'a> {
    /// 常规无纠偏读带
    Direct(DirectBandReader<'a>),
    /// GCJ-02 → WGS84 纠偏读带
    GcjCorrected(Box<GcjCorrectedBandReader<'a>>),
}

impl BandStream<'_> {
    /// 读取下一行读带。
    pub fn next_band(&mut self) -> Result<Option<Band>, AppError> {
        match self {
            Self::Direct(r) => r.next_band(),
            Self::GcjCorrected(r) => r.next_band(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, Rgba, codecs::png::PngEncoder};

    /// 规格 M3-T01 合成精度验收：在 GCJ 瓦片集内把已知 WGS 点绘制于 `wgs84_to_gcj02(p)`，
    /// 经 `PerTileShift` 与 `PerPixel` 纠偏重采样后检测红块中心位置误差。
    #[test]
    fn gcj_resampler_achieves_subpixel_accuracy_at_z12_and_z16() {
        let test_points = [
            LngLat {
                lng: 116.3974,
                lat: 39.9092,
            }, // 北京天安门
            LngLat {
                lng: 121.4737,
                lat: 31.2304,
            }, // 上海人民广场
            LngLat {
                lng: 113.2644,
                lat: 23.1291,
            }, // 广州
            LngLat {
                lng: 104.0665,
                lat: 30.5728,
            }, // 成都
        ];

        for z in [12u8, 16u8] {
            for &pt in &test_points {
                let tmp = tempfile::tempdir().expect("tmp");
                // 在源 GCJ 网格整数像素中心 (g_gx, g_gy) 处画出 3×3 红色方块，
                // 并反算该像素中心精确对应的 WGS84 坐标，消除测试绘点自身的 ±0.7px 栅格量化误差。
                let gcj_approx = wgs84_to_gcj02(pt);
                let (gfx, gfy) = lnglat_to_tile_frac(gcj_approx, z);
                let g_gx = (gfx * 256.0 - 0.5).round() as i64;
                let g_gy = (gfy * 256.0 - 0.5).round() as i64;
                let g_tx = g_gx.div_euclid(256);
                let g_ty = g_gy.div_euclid(256);

                let true_gcj = tile_frac_to_lnglat(
                    (g_gx as f64 + 0.5) / 256.0,
                    (g_gy as f64 + 0.5) / 256.0,
                    z,
                );
                let true_wgs = smk_geo::gcj02_to_wgs84(true_gcj);
                let (wfx, wfy) = lnglat_to_tile_frac(true_wgs, z);
                let out_tx = wfx.floor() as u32;
                let out_ty = wfy.floor() as u32;
                let expected_px = (wfx - f64::from(out_tx)) * 256.0 - 0.5;
                let expected_py = (wfy - f64::from(out_ty)) * 256.0 - 0.5;

                for ty in (g_ty - 1)..=(g_ty + 1) {
                    for tx in (g_tx - 1)..=(g_tx + 1) {
                        if tx < 0 || ty < 0 {
                            continue;
                        }
                        let mut img = RgbaImage::from_pixel(256, 256, Rgba([255, 255, 255, 255]));
                        for dy in -1..=1 {
                            for dx in -1..=1 {
                                let px = g_gx + dx - tx * 256;
                                let py = g_gy + dy - ty * 256;
                                if (0..256).contains(&px) && (0..256).contains(&py) {
                                    img.put_pixel(px as u32, py as u32, Rgba([255, 0, 0, 255]));
                                }
                            }
                        }
                        let dir = tmp.path().join(z.to_string()).join(tx.to_string());
                        std::fs::create_dir_all(&dir).expect("mkdir");
                        let mut buf = Vec::new();
                        let enc = PngEncoder::new(&mut buf);
                        enc.write_image(img.as_raw(), 256, 256, image::ExtendedColorType::Rgba8)
                            .expect("png");
                        std::fs::write(dir.join(format!("{ty}.png")), buf).expect("write");
                    }
                }

                let src = TileDataSource::open(tmp.path(), Some("png")).expect("open");

                for (mode, tol) in [
                    (GcjCorrection::PerTileShift, 1.0f64),
                    (GcjCorrection::PerPixel, 0.5f64),
                ] {
                    let mut reader = GcjCorrectedBandReader::new(
                        &src,
                        BandWindow {
                            z,
                            x0: out_tx,
                            y0: out_ty,
                            x1: out_tx,
                            y1: out_ty,
                        },
                        mode,
                        BandStyle {
                            background: [255, 255, 255, 255],
                            clip_mask: None,
                            clip_outside: [255, 255, 255, 255],
                        },
                    );
                    let band = reader.next_band().expect("band").expect("some");
                    // 计算红色质心（以 255 - green 为红色权重）
                    let mut sum_w = 0.0f64;
                    let mut sum_x = 0.0f64;
                    let mut sum_y = 0.0f64;
                    for py in 0..256usize {
                        for px in 0..256usize {
                            let i = (py * 256 + px) * 4;
                            let w = f64::from(255u8.saturating_sub(band.rgba[i + 1]));
                            if w > 1.0 {
                                sum_w += w;
                                sum_x += (px as f64) * w;
                                sum_y += (py as f64) * w;
                            }
                        }
                    }
                    assert!(sum_w > 10.0, "未找到纠偏后的红块 z={z} mode={mode:?}");
                    let cx = sum_x / sum_w;
                    let cy = sum_y / sum_w;
                    let err = ((cx - expected_px).powi(2) + (cy - expected_py).powi(2)).sqrt();
                    assert!(
                        err <= tol,
                        "纠偏误差超标: z={z} mode={mode:?} err={err:.3}px > {tol}px"
                    );
                }
            }
        }
    }
}
