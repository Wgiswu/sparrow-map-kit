//! 地形高程编码解码（Terrarium / Mapbox Terrain-RGB → 真实米制 `f32` 海拔）。

use serde::{Deserialize, Serialize};

/// 标准 Float32 DEM 缺测值（写入 `GDAL_NODATA = "-9999"`）。
pub const DEM_NODATA: f32 = -9999.0;

/// 高程栅格 RGB 编码格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum DemEncoding {
    /// Mapzen / AWS Terrarium 编码：`h = (R * 256 + G + B / 256) - 32768`（米）
    #[default]
    Terrarium,
    /// Mapbox Terrain-RGB 编码：`h = -10000 + (R * 65536 + G * 256 + B) * 0.1`（米）
    MapboxRgb,
}

impl DemEncoding {
    /// 将单个 RGBA8 像素解码为真实海拔（米）；完全透明像素返回 `DEM_NODATA`。
    #[must_use]
    #[inline]
    pub fn decode_rgba(self, px: [u8; 4]) -> f32 {
        if px[3] == 0 {
            return DEM_NODATA;
        }
        self.decode_rgb(px[0], px[1], px[2])
    }

    /// 将单个 RGB 像素解码为真实海拔（米）。
    #[must_use]
    #[inline]
    pub fn decode_rgb(self, r: u8, g: u8, b: u8) -> f32 {
        match self {
            Self::Terrarium => {
                (f32::from(r) * 256.0 + f32::from(g) + f32::from(b) / 256.0) - 32768.0
            }
            Self::MapboxRgb => {
                let packed = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
                -10000.0 + (packed as f32) * 0.1
            }
        }
    }

    /// 将真实海拔（米）编码回 RGB（用于测试与合成校验）。
    #[must_use]
    pub fn encode_rgb(self, height_m: f32) -> [u8; 3] {
        match self {
            Self::Terrarium => {
                let v = (f64::from(height_m) + 32768.0).clamp(0.0, 65535.996);
                let total_256 = (v * 256.0).round() as u32;
                let r = ((total_256 >> 16) & 0xFF) as u8;
                let g = ((total_256 >> 8) & 0xFF) as u8;
                let b = (total_256 & 0xFF) as u8;
                [r, g, b]
            }
            Self::MapboxRgb => {
                let v = ((f64::from(height_m) + 10000.0) * 10.0)
                    .round()
                    .clamp(0.0, 16_777_215.0) as u32;
                let r = ((v >> 16) & 0xFF) as u8;
                let g = ((v >> 8) & 0xFF) as u8;
                let b = (v & 0xFF) as u8;
                [r, g, b]
            }
        }
    }
}

/// 将一行 RGBA8 读带解码为同等字节长度的小端 `f32` 高程字节流（透明像素写入 `DEM_NODATA`）。
#[must_use]
pub fn decode_rgba_band_to_f32_bytes(rgba: &[u8], encoding: DemEncoding) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.as_chunks::<4>().0 {
        let h = encoding.decode_rgba(*px);
        out.extend_from_slice(&h.to_le_bytes());
    }
    out
}

/// 将 `width × height` 的 RGBA8 读带解码为小端 `f32` 高程字节流，并自动修复上游 DEM 接缝异常（如 Mapzen/AWS Terrarium 整数经纬线的 1px `-7000m` SRTM 裂谷）。
#[must_use]
pub fn decode_rgba_band_to_f32_bytes_repaired(
    rgba: &[u8],
    width: usize,
    height: usize,
    encoding: DemEncoding,
) -> Vec<u8> {
    let mut vals = Vec::with_capacity(rgba.len() / 4);
    for px in rgba.as_chunks::<4>().0 {
        vals.push(encoding.decode_rgba(*px));
    }
    if vals.len() == width.saturating_mul(height) && width >= 3 && height >= 3 {
        repair_dem_seam_artifacts(&mut vals, width, height, Some(DEM_NODATA));
    }
    let mut out = Vec::with_capacity(vals.len() * 4);
    for h in vals {
        out.extend_from_slice(&h.to_le_bytes());
    }
    out
}

/// 解码单张高程瓦片为 `256 × 256` 的真实米制海拔数组（无效/缺失像素为 `f32::NAN`，自动修复上游 1–2px SRTM 经纬接缝深坑）。
#[must_use]
pub fn decode_tile_elevations(raw: &[u8], encoding: DemEncoding) -> Option<Vec<f32>> {
    let dyn_img = image::load_from_memory(raw).ok()?;
    let rgba = dyn_img.to_rgba8();
    let img = if rgba.width() == 256 && rgba.height() == 256 {
        rgba
    } else {
        image::imageops::resize(&rgba, 256, 256, image::imageops::FilterType::Triangle)
    };
    let mut heights = Vec::with_capacity(256 * 256);
    for px in img.as_raw().as_chunks::<4>().0 {
        if px[3] == 0 {
            heights.push(f32::NAN);
        } else {
            heights.push(encoding.decode_rgb(px[0], px[1], px[2]));
        }
    }
    repair_dem_seam_artifacts(&mut heights, 256, 256, None);
    Some(heights)
}

#[inline]
fn is_valid_dem_sample(v: f32, nodata: Option<f32>) -> bool {
    v.is_finite()
        && (-11_500.0..=9_000.0).contains(&v)
        && nodata.is_none_or(|nd| (v - nd).abs() > 1e-3)
}

#[inline]
fn is_explicit_nodata(v: f32, nodata: Option<f32>) -> bool {
    !v.is_finite() || nodata.is_some_and(|nd| (v - nd).abs() <= 1e-3)
}

/// 修复开源高程瓦片（特别是 AWS Mapzen Terrarium 在 40°N 等整数度 SRTM 分幅线处）的 1–2 像素宽异常深渊/尖刺：
/// - 仅在两侧邻域高程连续（`|a - b| < 200m`）且中间像素突降超 250m（陆地/浅水深坑）或整行/整列连续突跳时插值修复；
/// - 绝不平滑真实悬崖峭壁（两侧高程本身差值大）或真实孤立山峰/海沟，也不污染 NoData 掩膜区。
pub fn repair_dem_seam_artifacts(
    heights: &mut [f32],
    width: usize,
    height: usize,
    nodata: Option<f32>,
) {
    if width < 3 || height < 3 || heights.len() != width.saturating_mul(height) {
        return;
    }

    // 1. 沿 Y 方向检测并修复水平接缝（如 40.0°N SRTM 1° 纬度分幅线的 1px / 2px -7000m 深沟）
    let snap = heights.to_vec();
    for y in 1..(height - 1) {
        let mut seam_hits = 0usize;
        for x in 0..width {
            let v = snap[y * width + x];
            if is_explicit_nodata(v, nodata) {
                continue;
            }
            let up = snap[(y - 1) * width + x];
            let dn = snap[(y + 1) * width + x];
            if is_valid_dem_sample(up, nodata)
                && is_valid_dem_sample(dn, nodata)
                && (up - dn).abs() < 200.0
            {
                let avg = f32::midpoint(up, dn);
                if (v - avg).abs() > 180.0 {
                    seam_hits += 1;
                }
            }
        }
        let is_seam_row = seam_hits >= 8;
        for x in 0..width {
            let v = snap[y * width + x];
            if is_explicit_nodata(v, nodata) {
                continue;
            }
            let up = snap[(y - 1) * width + x];
            let dn = snap[(y + 1) * width + x];
            if is_valid_dem_sample(up, nodata)
                && is_valid_dem_sample(dn, nodata)
                && (up - dn).abs() < 200.0
            {
                let avg = f32::midpoint(up, dn);
                let land_chasm = up > -500.0 && dn > -500.0 && v < avg - 250.0;
                let row_spike = is_seam_row && (v - avg).abs() > 150.0;
                let impossible = !(-11_500.0..=9_000.0).contains(&v);
                if land_chasm || row_spike || impossible {
                    heights[y * width + x] = avg;
                }
            }
        }
    }

    // 处理 2 像素宽的水平接缝深沟
    let snap2 = heights.to_vec();
    for y in 1..height.saturating_sub(2) {
        for x in 0..width {
            let v0 = snap2[y * width + x];
            let v1 = snap2[(y + 1) * width + x];
            if is_explicit_nodata(v0, nodata) || is_explicit_nodata(v1, nodata) {
                continue;
            }
            let up = snap2[(y - 1) * width + x];
            let dn = snap2[(y + 2) * width + x];
            if is_valid_dem_sample(up, nodata)
                && is_valid_dem_sample(dn, nodata)
                && (up - dn).abs() < 220.0
                && up > -500.0
                && dn > -500.0
            {
                let avg = f32::midpoint(up, dn);
                if v0 < avg - 250.0 && v1 < avg - 250.0 {
                    heights[y * width + x] = (up * 2.0 + dn) / 3.0;
                    heights[(y + 1) * width + x] = (up + dn * 2.0) / 3.0;
                }
            }
        }
    }

    // 处理上下边缘行（y = 0 与 y = height - 1）的接缝深沟
    for x in 0..width {
        let v0 = heights[x];
        let v1 = heights[width + x];
        let v2 = heights[2 * width + x];
        if !is_explicit_nodata(v0, nodata)
            && is_valid_dem_sample(v1, nodata)
            && is_valid_dem_sample(v2, nodata)
            && (v1 - v2).abs() < 150.0
            && v1 > -500.0
            && v0 < v1 - 300.0
        {
            heights[x] = v1;
        }

        let last = height - 1;
        let b0 = heights[last * width + x];
        let b1 = heights[(last - 1) * width + x];
        let b2 = heights[(last - 2) * width + x];
        if !is_explicit_nodata(b0, nodata)
            && is_valid_dem_sample(b1, nodata)
            && is_valid_dem_sample(b2, nodata)
            && (b1 - b2).abs() < 150.0
            && b1 > -500.0
            && b0 < b1 - 300.0
        {
            heights[last * width + x] = b1;
        }
    }

    // 2. 沿 X 方向对称检测并修复垂直接缝（整数经度分幅线的 1px / 2px 深沟）
    let snap_x = heights.to_vec();
    for x in 1..(width - 1) {
        let mut seam_hits = 0usize;
        for y in 0..height {
            let v = snap_x[y * width + x];
            if is_explicit_nodata(v, nodata) {
                continue;
            }
            let lt = snap_x[y * width + (x - 1)];
            let rt = snap_x[y * width + (x + 1)];
            if is_valid_dem_sample(lt, nodata)
                && is_valid_dem_sample(rt, nodata)
                && (lt - rt).abs() < 200.0
            {
                let avg = f32::midpoint(lt, rt);
                if (v - avg).abs() > 180.0 {
                    seam_hits += 1;
                }
            }
        }
        let is_seam_col = seam_hits >= 8;
        for y in 0..height {
            let v = snap_x[y * width + x];
            if is_explicit_nodata(v, nodata) {
                continue;
            }
            let lt = snap_x[y * width + (x - 1)];
            let rt = snap_x[y * width + (x + 1)];
            if is_valid_dem_sample(lt, nodata)
                && is_valid_dem_sample(rt, nodata)
                && (lt - rt).abs() < 200.0
            {
                let avg = f32::midpoint(lt, rt);
                let land_chasm = lt > -500.0 && rt > -500.0 && v < avg - 250.0;
                let col_spike = is_seam_col && (v - avg).abs() > 150.0;
                let impossible = !(-11_500.0..=9_000.0).contains(&v);
                if land_chasm || col_spike || impossible {
                    heights[y * width + x] = avg;
                }
            }
        }
    }

    let snap_x2 = heights.to_vec();
    for x in 1..width.saturating_sub(2) {
        for y in 0..height {
            let v0 = snap_x2[y * width + x];
            let v1 = snap_x2[y * width + (x + 1)];
            if is_explicit_nodata(v0, nodata) || is_explicit_nodata(v1, nodata) {
                continue;
            }
            let lt = snap_x2[y * width + (x - 1)];
            let rt = snap_x2[y * width + (x + 2)];
            if is_valid_dem_sample(lt, nodata)
                && is_valid_dem_sample(rt, nodata)
                && (lt - rt).abs() < 220.0
                && lt > -500.0
                && rt > -500.0
            {
                let avg = f32::midpoint(lt, rt);
                if v0 < avg - 250.0 && v1 < avg - 250.0 {
                    heights[y * width + x] = (lt * 2.0 + rt) / 3.0;
                    heights[y * width + (x + 1)] = (lt + rt * 2.0) / 3.0;
                }
            }
        }
    }

    for y in 0..height {
        let row = y * width;
        let l0 = heights[row];
        let l1 = heights[row + 1];
        let l2 = heights[row + 2];
        if !is_explicit_nodata(l0, nodata)
            && is_valid_dem_sample(l1, nodata)
            && is_valid_dem_sample(l2, nodata)
            && (l1 - l2).abs() < 150.0
            && l1 > -500.0
            && l0 < l1 - 300.0
        {
            heights[row] = l1;
        }

        let last = width - 1;
        let r0 = heights[row + last];
        let r1 = heights[row + last - 1];
        let r2 = heights[row + last - 2];
        if !is_explicit_nodata(r0, nodata)
            && is_valid_dem_sample(r1, nodata)
            && is_valid_dem_sample(r2, nodata)
            && (r1 - r2).abs() < 150.0
            && r1 > -500.0
            && r0 < r1 - 300.0
        {
            heights[row + last] = r1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrarium_and_mapbox_rgb_roundtrip_accuracy() {
        for h in [-420.5f32, 0.0, 43.25, 1852.75, 8848.86] {
            let rgb_t = DemEncoding::Terrarium.encode_rgb(h);
            let dec_t = DemEncoding::Terrarium.decode_rgb(rgb_t[0], rgb_t[1], rgb_t[2]);
            assert!(
                (dec_t - h).abs() < 0.01,
                "terrarium err: h={h}, dec={dec_t}"
            );

            let rgb_m = DemEncoding::MapboxRgb.encode_rgb(h);
            let dec_m = DemEncoding::MapboxRgb.decode_rgb(rgb_m[0], rgb_m[1], rgb_m[2]);
            assert!((dec_m - h).abs() < 0.11, "mapbox err: h={h}, dec={dec_m}");
        }
        assert!((DemEncoding::Terrarium.decode_rgba([128, 0, 0, 0]) - DEM_NODATA).abs() < 1e-6);
    }

    #[test]
    fn repair_dem_seam_artifacts_fixes_srtm_chasm_without_flattening_cliffs_or_peaks() {
        let w = 32usize;
        let h = 32usize;
        let mut grid = vec![550.0f32; w * h];
        // 模拟 AWS Terrarium 40°N SRTM 1px 深渊（y = 16 整行骤降至 -7000m）
        for x in 0..w {
            grid[16 * w + x] = -7000.0;
        }
        // 模拟一条真实自然悬崖（x < 8 为 550m，x >= 8 保持 100m）
        for y in 0..6 {
            for x in 8..w {
                grid[y * w + x] = 100.0;
            }
        }
        // 模拟一座真实孤立火山峰（单像素 +3700m，不触发深渊误杀）
        grid[8 * w + 12] = 3700.0;

        repair_dem_seam_artifacts(&mut grid, w, h, None);

        // 40°N 异常深渊行应被平滑修复回 ~550m
        for x in 0..w {
            assert!(
                (grid[16 * w + x] - 550.0).abs() < 1.0,
                "seam pixel not repaired at x={x}: {}",
                grid[16 * w + x]
            );
        }
        // 真实悬崖与孤立火山峰完好无损
        assert!((grid[2 * w + 7] - 550.0).abs() < 1e-3);
        assert!((grid[2 * w + 8] - 100.0).abs() < 1e-3);
        assert!((grid[8 * w + 12] - 3700.0).abs() < 1e-3);
    }
}
