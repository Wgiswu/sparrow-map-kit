//! 扫描线 + Amanatides-Woo DDA 精确瓦片覆盖算法。

use crate::datum;
use crate::error::GeoError;
use crate::tms::TileMatrixSet;
use crate::types::{AreaSpec, LngLat, RowSpans};
use rayon::prelude::*;
use smallvec::SmallVec;
use smk_core::Datum;
use std::collections::HashMap;
use std::ops::Range;

impl RowSpans {
    /// 覆盖瓦片总数。
    #[must_use]
    pub const fn count(&self) -> u64 {
        self.count
    }

    /// 按行优先顺序迭代覆盖到的所有瓦片 `(x, y)`。
    pub fn iter(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.rows.iter().flat_map(|(y, spans)| {
            spans
                .iter()
                .flat_map(move |r| (r.start..r.end).map(move |x| (x, *y)))
        })
    }

    /// 查找瓦片 `(x, y)` 在当前覆盖集合中的线性下标（0-based）。
    #[must_use]
    pub fn index_of(&self, x: u32, y: u32) -> Option<u64> {
        let row_idx = self.rows.binary_search_by_key(&y, |(ry, _)| *ry).ok()?;
        let (_, spans) = &self.rows[row_idx];
        let mut offset = self.prefix[row_idx];
        for r in spans {
            if x < r.start {
                return None;
            }
            if x < r.end {
                return Some(offset + u64::from(x - r.start));
            }
            offset += u64::from(r.end - r.start);
        }
        None
    }

    /// 根据线性下标反查瓦片坐标 `(x, y)`。
    #[must_use]
    pub fn coord_of(&self, idx: u64) -> Option<(u32, u32)> {
        if idx >= self.count {
            return None;
        }
        let row_idx = match self.prefix.binary_search(&idx) {
            Ok(i) => i,
            Err(next) => next.saturating_sub(1),
        };
        let (y, spans) = self.rows.get(row_idx)?;
        let mut rem = idx - self.prefix[row_idx];
        for r in spans {
            let len = u64::from(r.end - r.start);
            if rem < len {
                let x = r.start + u32::try_from(rem).ok()?;
                return Some((x, *y));
            }
            rem -= len;
        }
        None
    }

    /// 判断瓦片 `(x, y)` 是否被覆盖。
    #[must_use]
    pub fn contains(&self, x: u32, y: u32) -> bool {
        self.index_of(x, y).is_some()
    }

    /// 返回闭区间瓦片外包框 `(x0, y0, x1, y1)`。
    #[must_use]
    pub fn bbox(&self) -> Option<(u32, u32, u32, u32)> {
        let first_y = self.rows.first()?.0;
        let last_y = self.rows.last()?.0;
        let mut min_x = u32::MAX;
        let mut max_x = 0u32;
        for (_, spans) in &self.rows {
            if let Some(first) = spans.first() {
                min_x = min_x.min(first.start);
            }
            if let Some(last) = spans.last() {
                max_x = max_x.max(last.end.saturating_sub(1));
            }
        }
        Some((min_x, first_y, max_x, last_y))
    }

    /// 按行区间 `[y0, y1]`（闭区间）切分非空行切片。
    #[must_use]
    pub fn rows_in(&self, y0: u32, y1: u32) -> &[(u32, SmallVec<[Range<u32>; 2]>)] {
        if y0 > y1 || self.rows.is_empty() {
            return &[];
        }
        let start = self.rows.partition_point(|(y, _)| *y < y0);
        let end = self.rows.partition_point(|(y, _)| *y <= y1);
        &self.rows[start..end]
    }
}

/// 基于连续网格坐标执行覆盖计算（每个多边形单独计算后求并集）。
#[must_use]
pub fn cover_frac(polys: &[Vec<Vec<(f64, f64)>>], cols: u32, rows: u32, buffer: u32) -> RowSpans {
    cover_frac_with_zoom(0, polys, cols, rows, buffer)
}

#[must_use]
fn cover_frac_with_zoom(
    z: u8,
    polys: &[Vec<Vec<(f64, f64)>>],
    cols: u32,
    rows: u32,
    buffer: u32,
) -> RowSpans {
    if cols == 0 || rows == 0 || polys.is_empty() {
        return RowSpans {
            z,
            rows: Vec::new(),
            count: 0,
            prefix: Vec::new(),
        };
    }

    let mut merged_rows: HashMap<u32, SmallVec<[Range<u32>; 2]>> = HashMap::new();

    for poly in polys {
        let clamped = clamp_poly(poly, cols, rows);
        let poly_rows = cover_single_polygon(&clamped, cols, rows);
        for (y, spans) in poly_rows {
            let entry = merged_rows.entry(y).or_default();
            entry.extend(spans);
            normalize_spans(entry);
        }
    }

    let mut ordered_rows: Vec<(u32, SmallVec<[Range<u32>; 2]>)> = merged_rows.into_iter().collect();
    ordered_rows.sort_unstable_by_key(|(y, _)| *y);

    if buffer > 0 && !ordered_rows.is_empty() {
        ordered_rows = apply_buffer(ordered_rows, cols, rows, buffer);
    }

    let mut prefix = Vec::with_capacity(ordered_rows.len());
    let mut count = 0u64;
    for (_, spans) in &ordered_rows {
        prefix.push(count);
        for r in spans {
            count += u64::from(r.end - r.start);
        }
    }

    RowSpans {
        z,
        rows: ordered_rows,
        count,
        prefix,
    }
}

/// 高层封装：datum 转换 → TMS 投影 → 连续网格坐标 → `cover_frac`。
pub fn cover_area(
    area: &AreaSpec,
    tms: &TileMatrixSet,
    source_datum: Datum,
    z: u8,
) -> Result<RowSpans, GeoError> {
    let grid = tms.grid(z)?;
    let mut polys = Vec::with_capacity(area.geometry.polygons.len());

    for rings in &area.geometry.polygons {
        let mut frac_rings = Vec::with_capacity(rings.len());
        for ring in rings {
            let mut frac_ring = Vec::with_capacity(ring.len());
            for &[lng, lat] in ring {
                let converted = datum::convert(LngLat { lng, lat }, area.datum, source_datum);
                let (px, py) = tms.project(converted)?;
                frac_ring.push(grid.to_frac(px, py));
            }
            frac_rings.push(frac_ring);
        }
        polys.push(frac_rings);
    }

    let buffer = u32::from(area.buffer_tiles.min(8));
    Ok(cover_frac_with_zoom(
        z, &polys, grid.cols, grid.rows, buffer,
    ))
}

/// 多个级别并行计算（rayon），按 `z` 升序返回。
pub fn cover_area_zooms(
    area: &AreaSpec,
    tms: &TileMatrixSet,
    source_datum: Datum,
    zooms: &[u8],
) -> Result<Vec<RowSpans>, GeoError> {
    let mut sorted = zooms.to_vec();
    sorted.sort_unstable();
    sorted.dedup();

    let mut results: Vec<RowSpans> = sorted
        .par_iter()
        .map(|&z| cover_area(area, tms, source_datum, z))
        .collect::<Result<Vec<_>, _>>()?;
    results.sort_unstable_by_key(|r| r.z);
    Ok(results)
}

fn clamp_poly(poly: &[Vec<(f64, f64)>], cols: u32, rows: u32) -> Vec<Vec<(f64, f64)>> {
    let max_x = f64::from(cols);
    let max_y = f64::from(rows);
    poly.iter()
        .map(|ring| {
            ring.iter()
                .map(|&(x, y)| (x.clamp(0.0, max_x), y.clamp(0.0, max_y)))
                .collect()
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
struct Edge {
    y_lo: f64,
    y_hi: f64,
    x_at_lo: f64,
    inv_slope: f64,
}

fn cover_single_polygon(
    poly: &[Vec<(f64, f64)>],
    cols: u32,
    rows: u32,
) -> Vec<(u32, SmallVec<[Range<u32>; 2]>)> {
    let mut boundary_cells: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;

    for ring in poly {
        if ring.len() < 2 {
            continue;
        }
        let closed = ring.first() == ring.last();
        let edge_count = if closed { ring.len() - 1 } else { ring.len() };
        for i in 0..edge_count {
            let p0 = ring[i];
            let p1 = ring[(i + 1) % ring.len()];
            y_min = y_min.min(p0.1).min(p1.1);
            y_max = y_max.max(p0.1).max(p1.1);

            dda_edge(p0, p1, cols, rows, &mut boundary_cells);

            let dy = p1.1 - p0.1;
            if dy.abs() > 1e-12 {
                if p0.1 < p1.1 {
                    edges.push(Edge {
                        y_lo: p0.1,
                        y_hi: p1.1,
                        x_at_lo: p0.0,
                        inv_slope: (p1.0 - p0.0) / dy,
                    });
                } else {
                    edges.push(Edge {
                        y_lo: p1.1,
                        y_hi: p0.1,
                        x_at_lo: p1.0,
                        inv_slope: (p0.0 - p1.0) / (-dy),
                    });
                }
            }
        }
    }

    if !y_min.is_finite() || !y_max.is_finite() {
        return Vec::new();
    }

    // 活动边表扫描内部格子
    edges.sort_unstable_by(|a, b| a.y_lo.total_cmp(&b.y_lo));

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let row_start = (y_min.floor().max(0.0) as u32).min(rows.saturating_sub(1));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let row_end = (y_max.ceil().max(0.0) as u32).min(rows.saturating_sub(1));

    let mut row_map: HashMap<u32, SmallVec<[Range<u32>; 2]>> = HashMap::new();
    let mut active: Vec<Edge> = Vec::new();
    let mut next_edge = 0usize;
    let mut xs: Vec<f64> = Vec::new();

    for y in row_start..=row_end {
        let fy = f64::from(y) + 0.5;
        while next_edge < edges.len() && edges[next_edge].y_lo <= fy {
            if edges[next_edge].y_hi > fy {
                active.push(edges[next_edge]);
            }
            next_edge += 1;
        }
        active.retain(|e| e.y_hi > fy);

        if active.len() >= 2 {
            xs.clear();
            for e in &active {
                xs.push(e.x_at_lo + (fy - e.y_lo) * e.inv_slope);
            }
            xs.sort_unstable_by(f64::total_cmp);

            let spans = row_map.entry(y).or_default();
            for pair in xs.as_chunks::<2>().0 {
                let xa = pair[0];
                let xb = pair[1];
                #[allow(clippy::cast_possible_truncation)]
                let c0 = (xa - 0.5).ceil() as i64;
                #[allow(clippy::cast_possible_truncation)]
                let c1 = (xb - 0.5).floor() as i64;
                let max_col = i64::from(cols) - 1;
                let start = c0.clamp(0, max_col + 1);
                let end_incl = c1.clamp(-1, max_col);
                if start <= end_incl {
                    #[allow(clippy::cast_sign_loss)]
                    spans.push((start as u32)..((end_incl + 1) as u32));
                }
            }
        }
    }

    for (y, mut b_cols) in boundary_cells {
        b_cols.sort_unstable();
        b_cols.dedup();
        let spans = row_map.entry(y).or_default();
        for x in b_cols {
            spans.push(x..(x + 1));
        }
    }

    let mut out = Vec::with_capacity(row_map.len());
    for (y, mut spans) in row_map {
        normalize_spans(&mut spans);
        if !spans.is_empty() {
            out.push((y, spans));
        }
    }
    out
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn cell_coord(v: f64, limit: u32) -> u32 {
    let max_idx = i64::from(limit) - 1;
    (v.floor() as i64).clamp(0, max_idx) as u32
}

fn push_cell(map: &mut HashMap<u32, Vec<u32>>, cx: i64, cy: i64, cols: u32, rows: u32) {
    if cx >= 0 && cy >= 0 && cx < i64::from(cols) && cy < i64::from(rows) {
        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
        map.entry(cy as u32).or_default().push(cx as u32);
    }
}

/// Amanatides-Woo 网格遍历，带格线和角点保守标记。
fn dda_edge(
    p0: (f64, f64),
    p1: (f64, f64),
    cols: u32,
    rows: u32,
    out: &mut HashMap<u32, Vec<u32>>,
) {
    let dx = p1.0 - p0.0;
    let dy = p1.1 - p0.1;

    // 退化点
    if dx.abs() <= 1e-12 && dy.abs() <= 1e-12 {
        let cx = i64::from(cell_coord(p0.0, cols));
        let cy = i64::from(cell_coord(p0.1, rows));
        push_cell(out, cx, cy, cols, rows);
        return;
    }

    // 完全落在垂直格线上
    if dx.abs() <= 1e-12 && (p0.0 - p0.0.round()).abs() <= 1e-12 {
        let gx = p0.0.round() as i64;
        let y0 = p0.1.min(p1.1);
        let y1 = p0.1.max(p1.1);
        let cy0 = i64::from(cell_coord(y0, rows));
        let cy1 = i64::from(cell_coord((y1 - 1e-12).max(y0), rows));
        for cy in cy0..=cy1 {
            push_cell(out, gx - 1, cy, cols, rows);
            push_cell(out, gx, cy, cols, rows);
        }
        return;
    }

    // 完全落在水平格线上
    if dy.abs() <= 1e-12 && (p0.1 - p0.1.round()).abs() <= 1e-12 {
        let gy = p0.1.round() as i64;
        let x0 = p0.0.min(p1.0);
        let x1 = p0.0.max(p1.0);
        let cx0 = i64::from(cell_coord(x0, cols));
        let cx1 = i64::from(cell_coord((x1 - 1e-12).max(x0), cols));
        for cx in cx0..=cx1 {
            push_cell(out, cx, gy - 1, cols, rows);
            push_cell(out, cx, gy, cols, rows);
        }
        return;
    }

    let step_x: i64 = if dx > 0.0 {
        1
    } else if dx < 0.0 {
        -1
    } else {
        0
    };
    let step_y: i64 = if dy > 0.0 {
        1
    } else if dy < 0.0 {
        -1
    } else {
        0
    };

    // 如果起点/终点恰好落在格线上且向内移动，避免 floor(k) 在负方向偏移误差
    let start_x = if step_x < 0 && (p0.0 - p0.0.round()).abs() <= 1e-12 && p0.0 > 0.0 {
        p0.0.round() as i64 - 1
    } else {
        i64::from(cell_coord(p0.0, cols))
    };
    let start_y = if step_y < 0 && (p0.1 - p0.1.round()).abs() <= 1e-12 && p0.1 > 0.0 {
        p0.1.round() as i64 - 1
    } else {
        i64::from(cell_coord(p0.1, rows))
    };

    let end_x = if step_x > 0 && (p1.0 - p1.0.round()).abs() <= 1e-12 && p1.0 > 0.0 {
        p1.0.round() as i64 - 1
    } else {
        i64::from(cell_coord(p1.0, cols))
    };
    let end_y = if step_y > 0 && (p1.1 - p1.1.round()).abs() <= 1e-12 && p1.1 > 0.0 {
        p1.1.round() as i64 - 1
    } else {
        i64::from(cell_coord(p1.1, rows))
    };

    let mut cx = start_x;
    let mut cy = start_y;

    let t_delta_x = if step_x != 0 {
        (1.0 / dx).abs()
    } else {
        f64::INFINITY
    };
    let t_delta_y = if step_y != 0 {
        (1.0 / dy).abs()
    } else {
        f64::INFINITY
    };

    let mut t_max_x = match step_x.cmp(&0) {
        std::cmp::Ordering::Greater => ((cx + 1) as f64 - p0.0) / dx,
        std::cmp::Ordering::Less => (p0.0 - cx as f64) / (-dx),
        std::cmp::Ordering::Equal => f64::INFINITY,
    };

    let mut t_max_y = match step_y.cmp(&0) {
        std::cmp::Ordering::Greater => ((cy + 1) as f64 - p0.1) / dy,
        std::cmp::Ordering::Less => (p0.1 - cy as f64) / (-dy),
        std::cmp::Ordering::Equal => f64::INFINITY,
    };

    push_cell(out, cx, cy, cols, rows);

    let max_steps = (end_x - start_x).abs() + (end_y - start_y).abs() + 4;
    for _ in 0..max_steps {
        if cx == end_x && cy == end_y {
            break;
        }
        let min_t = t_max_x.min(t_max_y);
        if min_t > 1.0 + 1e-9 {
            break;
        }

        if (t_max_x - t_max_y).abs() <= 1e-12 {
            // 穿过格点：除了对角格子，额外把两个侧邻格子也记上
            let nx = cx + step_x;
            let ny = cy + step_y;
            if (step_x > 0 && nx <= end_x) || (step_x < 0 && nx >= end_x) || step_x == 0 {
                push_cell(out, nx, cy, cols, rows);
            }
            if (step_y > 0 && ny <= end_y) || (step_y < 0 && ny >= end_y) || step_y == 0 {
                push_cell(out, cx, ny, cols, rows);
            }
            cx = nx;
            cy = ny;
            t_max_x += t_delta_x;
            t_max_y += t_delta_y;
            push_cell(out, cx, cy, cols, rows);
        } else if t_max_x < t_max_y {
            cx += step_x;
            t_max_x += t_delta_x;
            push_cell(out, cx, cy, cols, rows);
        } else {
            cy += step_y;
            t_max_y += t_delta_y;
            push_cell(out, cx, cy, cols, rows);
        }
    }

    push_cell(out, end_x, end_y, cols, rows);
}

fn normalize_spans(spans: &mut SmallVec<[Range<u32>; 2]>) {
    if spans.is_empty() {
        return;
    }
    spans.sort_unstable_by_key(|r| r.start);
    let mut write_idx = 0usize;
    for read_idx in 1..spans.len() {
        let next = spans[read_idx].clone();
        if next.start <= spans[write_idx].end {
            spans[write_idx].end = spans[write_idx].end.max(next.end);
        } else {
            write_idx += 1;
            spans[write_idx] = next;
        }
    }
    spans.truncate(write_idx + 1);
}

fn apply_buffer(
    rows_in: Vec<(u32, SmallVec<[Range<u32>; 2]>)>,
    cols: u32,
    rows: u32,
    buffer: u32,
) -> Vec<(u32, SmallVec<[Range<u32>; 2]>)> {
    // 水平方向扩展并建索引
    let mut h_expanded: Vec<(u32, SmallVec<[Range<u32>; 2]>)> = Vec::with_capacity(rows_in.len());
    for (y, spans) in rows_in {
        let mut expanded = SmallVec::<[Range<u32>; 2]>::new();
        for r in spans {
            let s = r.start.saturating_sub(buffer);
            let e = r.end.saturating_add(buffer).min(cols);
            if s < e {
                expanded.push(s..e);
            }
        }
        normalize_spans(&mut expanded);
        if !expanded.is_empty() {
            h_expanded.push((y, expanded));
        }
    }

    if h_expanded.is_empty() {
        return Vec::new();
    }

    // 垂直方向滑动窗口求并集
    let min_out_y = h_expanded[0].0.saturating_sub(buffer);
    let max_out_y = h_expanded[h_expanded.len() - 1]
        .0
        .saturating_add(buffer)
        .min(rows.saturating_sub(1));

    let mut result = Vec::new();
    let mut left = 0usize;
    let mut right = 0usize;

    for y in min_out_y..=max_out_y {
        let win_lo = y.saturating_sub(buffer);
        let win_hi = y.saturating_add(buffer);
        while left < h_expanded.len() && h_expanded[left].0 < win_lo {
            left += 1;
        }
        while right < h_expanded.len() && h_expanded[right].0 <= win_hi {
            right += 1;
        }
        if left < right {
            let mut merged = SmallVec::<[Range<u32>; 2]>::new();
            for (_, spans) in &h_expanded[left..right] {
                merged.extend(spans.iter().cloned());
            }
            normalize_spans(&mut merged);
            if !merged.is_empty() {
                result.push((y, merged));
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::MultiPolygonDto;
    use geo::{BooleanOps, Coord, Intersects, LineString, Polygon, Rect};
    use proptest::prelude::*;
    use std::collections::HashSet;

    fn cells_from_spans(spans: &RowSpans) -> HashSet<(u32, u32)> {
        spans.iter().collect()
    }

    fn to_geo_polygons(polys: &[Vec<Vec<(f64, f64)>>]) -> Vec<Polygon<f64>> {
        polys
            .iter()
            .filter_map(|rings| {
                let outer = LineString::from(
                    rings
                        .first()?
                        .iter()
                        .map(|&(x, y)| Coord { x, y })
                        .collect::<Vec<_>>(),
                );
                let inners = rings[1..]
                    .iter()
                    .map(|r| {
                        LineString::from(r.iter().map(|&(x, y)| Coord { x, y }).collect::<Vec<_>>())
                    })
                    .collect();
                Some(Polygon::new(outer, inners))
            })
            .collect()
    }

    fn check_sandwich(polys: &[Vec<Vec<(f64, f64)>>], grid_n: u32) -> Result<(), TestCaseError> {
        let res = cover_frac(polys, grid_n, grid_n, 0);
        let got = cells_from_spans(&res);
        prop_assert_eq!(got.len() as u64, res.count());

        let geo_polys = to_geo_polygons(polys);
        for y in 0..grid_n {
            for x in 0..grid_n {
                let rect = Rect::new(
                    Coord {
                        x: f64::from(x),
                        y: f64::from(y),
                    },
                    Coord {
                        x: f64::from(x + 1),
                        y: f64::from(y + 1),
                    },
                )
                .to_polygon();

                let mut in_lower = false;
                let mut in_upper = false;
                for gp in &geo_polys {
                    if gp.intersects(&rect) {
                        in_upper = true;
                        let inter = gp.intersection(&rect);
                        let area: f64 = inter
                            .0
                            .iter()
                            .map(|p| {
                                use geo::Area;
                                p.unsigned_area()
                            })
                            .sum();
                        if area > 1e-9 {
                            in_lower = true;
                        }
                    }
                }

                let selected = got.contains(&(x, y));
                if in_lower {
                    prop_assert!(selected, "missed lower cell ({x}, {y})");
                }
                if selected {
                    prop_assert!(in_upper, "selected non-upper cell ({x}, {y})");
                }
            }
        }
        Ok(())
    }

    fn star_ring(cx: f64, cy: f64, radii: &[f64]) -> Vec<(f64, f64)> {
        let n = radii.len();
        let mut ring: Vec<(f64, f64)> = radii
            .iter()
            .enumerate()
            .map(|(i, &r)| {
                let ang = 2.0 * std::f64::consts::PI * (i as f64) / (n as f64);
                (
                    (cx + r * ang.cos()).clamp(0.5, 63.5),
                    (cy + r * ang.sin()).clamp(0.5, 63.5),
                )
            })
            .collect();
        ring.push(ring[0]);
        ring
    }

    #[test]
    fn regression_thin_diagonal_strip_without_cell_vertices() {
        // 细长斜条穿过多个格子，且中间格子里没有任何顶点
        let p = vec![vec![vec![
            (1.1, 1.1),
            (20.9, 15.9),
            (20.91, 15.89),
            (1.11, 1.09),
            (1.1, 1.1),
        ]]];
        let res = cover_frac(&p, 32, 32, 0);
        assert!(res.count() >= 18);
        assert!(res.contains(10, 8));
    }

    #[test]
    fn buffer_expands_only_eight_neighbors() {
        let p = vec![vec![vec![
            (10.2, 10.2),
            (12.8, 10.2),
            (12.8, 12.8),
            (10.2, 12.8),
            (10.2, 10.2),
        ]]];
        let base = cover_frac(&p, 32, 32, 0);
        let buf = cover_frac(&p, 32, 32, 1);
        let base_set = cells_from_spans(&base);
        let buf_set = cells_from_spans(&buf);

        assert!(base_set.is_subset(&buf_set));
        for &(x, y) in &buf_set {
            if !base_set.contains(&(x, y)) {
                let has_neighbor = (-1i32..=1).any(|dx| {
                    (-1i32..=1).any(|dy| {
                        let nx = i64::from(x) + i64::from(dx);
                        let ny = i64::from(y) + i64::from(dy);
                        nx >= 0 && ny >= 0 && base_set.contains(&(nx as u32, ny as u32))
                    })
                });
                assert!(has_neighbor, "cell ({x},{y}) is not 8-adjacent to base");
            }
        }
    }

    #[test]
    fn index_and_coord_are_inverses() {
        let area = AreaSpec {
            geometry: MultiPolygonDto {
                polygons: vec![vec![vec![
                    [116.3, 39.8],
                    [116.5, 39.8],
                    [116.5, 40.0],
                    [116.3, 40.0],
                    [116.3, 39.8],
                ]]],
            },
            datum: Datum::Wgs84,
            buffer_tiles: 0,
            label: None,
        };
        let tms = TileMatrixSet::get(crate::TmsId::WebMercatorQuad);
        let spans = cover_area(&area, tms, Datum::Wgs84, 12).expect("cover");
        assert!(spans.count() > 0);
        for (idx, (x, y)) in spans.iter().enumerate() {
            let idx_u64 = idx as u64;
            assert_eq!(spans.index_of(x, y), Some(idx_u64));
            assert_eq!(spans.coord_of(idx_u64), Some((x, y)));
        }
        assert_eq!(spans.coord_of(spans.count()), None);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn sandwich_star_and_hole(
            cx in 16.0f64..48.0,
            cy in 16.0f64..48.0,
            radii in proptest::collection::vec(4.0f64..15.0, 8..32),
            with_hole in any::<bool>()
        ) {
            let outer = star_ring(cx, cy, &radii);
            let mut rings = vec![outer];
            if with_hole {
                let hole_r: Vec<f64> = radii.iter().map(|r| r * 0.4).collect();
                rings.push(star_ring(cx, cy, &hole_r));
            }
            check_sandwich(&[rings], 64)?;
        }

        #[test]
        fn sandwich_thin_strip(
            x0 in 2.0f64..15.0,
            y0 in 2.0f64..15.0,
            x1 in 30.0f64..60.0,
            y1 in 20.0f64..60.0
        ) {
            let dx = x1 - x0;
            let dy = y1 - y0;
            let len = (dx * dx + dy * dy).sqrt();
            let nx = -dy / len * 0.005;
            let ny = dx / len * 0.005;
            let ring = vec![
                (x0 - nx, y0 - ny),
                (x1 - nx, y1 - ny),
                (x1 + nx, y1 + ny),
                (x0 + nx, y0 + ny),
                (x0 - nx, y0 - ny),
            ];
            check_sandwich(&[vec![ring]], 64)?;
        }

        #[test]
        fn sandwich_integer_rect_and_overlap(
            x0 in 2u32..30,
            y0 in 2u32..30,
            w in 1u32..20,
            h in 1u32..20,
            x1 in 10u32..40,
            y1 in 10u32..40
        ) {
            let r1 = vec![vec![
                (f64::from(x0), f64::from(y0)),
                (f64::from(x0 + w), f64::from(y0)),
                (f64::from(x0 + w), f64::from(y0 + h)),
                (f64::from(x0), f64::from(y0 + h)),
                (f64::from(x0), f64::from(y0)),
            ]];
            let r2 = vec![vec![
                (f64::from(x1), f64::from(y1)),
                (f64::from(x1 + 8), f64::from(y1)),
                (f64::from(x1 + 8), f64::from(y1 + 8)),
                (f64::from(x1), f64::from(y1 + 8)),
                (f64::from(x1), f64::from(y1)),
            ]];
            check_sandwich(&[r1, r2], 64)?;
        }
    }
}
