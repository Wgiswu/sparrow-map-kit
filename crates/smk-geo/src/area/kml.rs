//! KML 区域导入（使用 `quick-xml` 流式解析）。

use crate::error::GeoError;
use crate::types::{AreaSpec, MultiPolygonDto};
use quick_xml::Reader;
use quick_xml::events::Event;
use smk_core::Datum;
use std::fs;
use std::path::Path;

#[derive(Default)]
struct PlacemarkState {
    name: Option<String>,
    polygons: Vec<Vec<Vec<[f64; 2]>>>,
    current_poly: Option<Vec<Vec<[f64; 2]>>>,
    in_outer: bool,
    in_inner: bool,
    in_coordinates: bool,
    in_name: bool,
    text_buf: String,
}

pub fn import_kml(path: &Path) -> Result<Vec<AreaSpec>, GeoError> {
    let xml = fs::read_to_string(path)?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("KML");

    let mut reader = Reader::from_str(&xml);
    reader.config_mut().trim_text(true);

    let mut out = Vec::new();
    let mut pm: Option<PlacemarkState> = None;
    let mut seq = 0usize;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                if name == b"Placemark" {
                    pm = Some(PlacemarkState::default());
                } else if let Some(state) = pm.as_mut() {
                    match name {
                        b"name" if state.current_poly.is_none() => {
                            state.in_name = true;
                            state.text_buf.clear();
                        }
                        b"Polygon" => {
                            state.current_poly = Some(Vec::new());
                        }
                        b"outerBoundaryIs" => state.in_outer = true,
                        b"innerBoundaryIs" => state.in_inner = true,
                        b"coordinates" => {
                            state.in_coordinates = true;
                            state.text_buf.clear();
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(state) = pm.as_mut()
                    && (state.in_name || state.in_coordinates)
                    && let Ok(txt) = e.decode()
                {
                    state.text_buf.push_str(&txt);
                }
            }
            Ok(Event::CData(e)) => {
                if let Some(state) = pm.as_mut()
                    && (state.in_name || state.in_coordinates)
                    && let Ok(txt) = std::str::from_utf8(e.as_ref())
                {
                    state.text_buf.push_str(txt);
                }
            }
            Ok(Event::End(e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                if name == b"Placemark" {
                    if let Some(state) = pm.take()
                        && !state.polygons.is_empty()
                    {
                        seq += 1;
                        let label = state.name.unwrap_or_else(|| format!("{stem}#{seq}"));
                        out.push(AreaSpec {
                            geometry: MultiPolygonDto {
                                polygons: state.polygons,
                            },
                            datum: Datum::Wgs84,
                            buffer_tiles: 0,
                            label: Some(label),
                        });
                    }
                } else if let Some(state) = pm.as_mut() {
                    match name {
                        b"name" if state.in_name => {
                            state.in_name = false;
                            let trimmed = state.text_buf.trim();
                            if !trimmed.is_empty() {
                                state.name = Some(trimmed.to_owned());
                            }
                            state.text_buf.clear();
                        }
                        b"coordinates" if state.in_coordinates => {
                            state.in_coordinates = false;
                            let ring = parse_coordinates(&state.text_buf)?;
                            if let Some(poly) = state.current_poly.as_mut()
                                && !ring.is_empty()
                            {
                                if state.in_outer {
                                    poly.insert(0, ring);
                                } else if state.in_inner {
                                    poly.push(ring);
                                }
                            }
                            state.text_buf.clear();
                        }
                        b"outerBoundaryIs" => state.in_outer = false,
                        b"innerBoundaryIs" => state.in_inner = false,
                        b"Polygon" => {
                            if let Some(poly) = state.current_poly.take()
                                && !poly.is_empty()
                            {
                                state.polygons.push(poly);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(GeoError::GeometryInvalid(format!("KML 解析失败: {e}")));
            }
            _ => {}
        }
    }

    if out.is_empty() {
        return Err(GeoError::GeometryInvalid(
            "KML 中未包含有效的多边形要素".to_owned(),
        ));
    }
    Ok(out)
}

fn local_name(full: &[u8]) -> &[u8] {
    match full.iter().rposition(|&b| b == b':') {
        Some(idx) => &full[idx + 1..],
        None => full,
    }
}

fn parse_coordinates(raw: &str) -> Result<Vec<[f64; 2]>, GeoError> {
    let mut ring = Vec::new();
    for token in raw.split_whitespace() {
        let mut parts = token.split(',');
        let lng_s = parts
            .next()
            .ok_or_else(|| GeoError::GeometryInvalid(format!("无效 KML 坐标: {token}")))?;
        let lat_s = parts
            .next()
            .ok_or_else(|| GeoError::GeometryInvalid(format!("无效 KML 坐标: {token}")))?;
        let lng: f64 = lng_s
            .parse()
            .map_err(|_| GeoError::GeometryInvalid(format!("无效经度: {lng_s}")))?;
        let lat: f64 = lat_s
            .parse()
            .map_err(|_| GeoError::GeometryInvalid(format!("无效纬度: {lat_s}")))?;
        ring.push([lng, lat]);
    }
    Ok(ring)
}
