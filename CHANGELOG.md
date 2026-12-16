# Changelog

All notable changes to **麻雀地图工具箱（SparrowMapKit / smk）** will be documented in this file.

## [1.0.2] - 2026-12-16

### Changed
- **New Brand Logo & Desktop Icon Set**: Replaced application icons (`.ico`, `.icns`, multi-resolution `.png`, taskbar/tray icon, title bar, startup splash, About view, favicon, and README header) with the newly designed origami-sparrow & 3D contour terrain tile emblem.

## [1.0.1] - 2026-12-16

### Added
- **Multi-Layout Local Tile Directory Compatibility (`ZXY` / `ZYX` / `TMS` / `ArcGIS L/R/C`)**:
  - Added unified `TileDirLayout` & `DirTileResolver` engine (`smk-tiles`) supporting `{z}/{x}/{y}`, `{z}/{y}/{x}`, TMS flipped-Y (`{z}/{x}/{y_tms}`, `{z}/{y_tms}/{x}`), ArcGIS Server Exploded Cache (`L{zz}/R{hex}/C{hex}` with automatic `_alllayers` detection), and common folder/file prefixes (`z/x/y`, `Z/Y/X`) & zero-padded numbering.
  - Added instant pre-import layout auto-detection and live WGS84 bounding-box preview (`dataset_preview_dir`) in the Datasets import modal so users can verify or switch directory layouts before importing.
  - Wired `tile_layout` seamlessly through 2D MapLibre preview, local HTTP XYZ / TileJSON / OGC WMTS server (`TileReaders`), streaming mosaic / COG / Float32 DEM export, and Cesium Quantized-Mesh 1.0 terrain export (zero SQLite schema migration, 100% backward compatible).

## [1.0.0] - 2026-12-16

First official desktop release (**麻雀地图工具箱 v1.0.0**).

### Added
- **M0 Engineering Foundation**: Cargo workspace (`unsafe_code = "forbid"`, `clippy::pedantic`), `smk-core`, Tauri v2 + Vue 3 + Naive UI shell, type-safe Specta IPC bindings, SQLite catalog, rotating file logs, system tray, single-instance guard, custom `smk://` protocol, adaptive display-resolution window sizing, and animated startup splash.
- **M1 Tile Download Engine & Map Workspace**:
  - 22 built-in map sources (Google, Amap, Tianditu, Esri, Bing, Tencent, OSM, AWS Terrarium) with clear distinction between opaque basemaps (影像 / 矢量图 / 地形) and transparent overlays (路网注记 / 边界注记), plus live TOML editor and credential manager.
  - Region selection via China province/city/district boundaries & bounding boxes, map rectangle drawing, direct 0°–360° longitude/latitude input, and GeoJSON / KML / Shapefile import.
  - Dual storage backends (`{z}/{x}/{y}.{ext}` loose directories with Original / PNG / JPEG / lossless WebP transcoding, and single-file `.mbtiles`).
  - Automatic anti-ban scheduling (2s slow-start ramp, RTT-inflation backoff, HTTP 429 AIMD cooldown, HTTP 403/challenge circuit breaker, per-provider concurrency sharing) with pause/resume recovery and sampled size estimation.
- **M2/M3 Offline GIS Publishing, Export & 3D Terrain**:
  - **Local Read-Only HTTP Tile & Terrain Server**: XYZ, TileJSON 3.0, OGC WMTS 1.0.0, and Cesium `/terrain` endpoints with CORS, optional LAN (`0.0.0.0`) binding, one-click URL/code copy, and standalone `smk serve` CLI.
  - **Zero-Copy Dataset Management**: Import existing `{z}/{x}/{y}` directories, `.mbtiles`, and Cesium `.terrain` folders without duplicating files; multi-layer 2D preview with opacity/order controls and live online comparison; safe delete keeping disk files by default.
  - **Streaming Large-Mosaic & DEM Export**: Low-memory strip-based exporter for PNG (+PGW/PRJ), JPEG (+JGW/PRJ), GeoTIFF, Cloud Optimized GeoTIFF (COG), GCJ-02 → WGS84 resampled correction, and single-band IEEE754 Float32 real-elevation DEM GeoTIFF/COG (`GDAL_NODATA = -9999`) with automatic repair of upstream SRTM integer-degree seam chasms (e.g. AWS Terrarium 40°N `-7000m` 1px artifact).
  - **Pure-Rust Cesium Quantized-Mesh 1.0 Engine & Built-in 3D Preview**: Multi-threaded `.terrain` + `layer.json` generator with Martini RTIN simplification, watertight 65-vertex shared tile borders, pyramid fallback for irregular polygon DEMs, and Extension 1 oct-encoded vertex normals; integrated Knockout-free `@cesium/engine` 3D preview with offline satellite drape, vertical exaggeration, solar hillshading, RTIN wireframe inspection, and live elevation HUD.
- **Release Polish**:
  - Fixed-layout Datasets table with title ellipsis, rich hover metadata popover, and spacious 58% map viewport.
  - Gated developer M0 spike tools to development builds only (`import.meta.env.DEV`) and allowed `'wasm-unsafe-eval'` in CSP for Cesium WebAssembly modules.
  - Lean Cargo workspace release & dev profiles (`crate-type = ["rlib"]`, stripped LTO fat binary ~18.6 MB) and Windows Simplified Chinese NSIS installer support.
