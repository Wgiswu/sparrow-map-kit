# Changelog

All notable changes to **麻雀地图工具箱（SparrowMapKit / smk）** will be documented in this file.

## [1.1.0] - 2026-12-16

### Added
- **应用内一键线上自动更新（Ed25519 数字签名校验）**：
  - 集成 Tauri v2 官方更新引擎（`tauri-plugin-updater`），自动复用「设置 → 网络与代理」中的系统代理 / HTTP / SOCKS5 代理配置；
  - 支持启动后台静默检查更新（可在「设置 → 常规与工作区」随时开关）、顶栏新版本胶囊提示、「关于」页一键检查更新，以及带实时下载进度条和签名校验状态提示的更新弹窗；
  - 更新安装前自动刷盘并停止本地服务与任务队列，NSIS 静默覆盖安装后自动重启，完整保留所有工作区数据、已下载瓦片、自定义图源与天地图凭据。
- **自定义选区源基准一键切换**：右侧「下载范围 → 编辑」新增 `源基准` 下拉选择（`WGS84` / `GCJ02` / `CGCS2000` / `BD09`），导入国产火星或百度坐标系的 GeoJSON / SHP 矢量边界时可一键纠偏对齐底图。

### Fixed
- **彻底修复中国行政区划边界与底图错位（约 500m 偏移）问题**：
  - 更正阿里云 DataV GeoAtlas 行政区边界及离线索引的坐标基准标注为原生 `GCJ02`（`全球范围` 保持 `WGS84`），消除此前在 GCJ-02 底图（高德 / 谷歌地形与矢量 / 腾讯 / 必应中国）上的二次偏移及在 WGS84 / CGCS2000 底图（谷歌影像 / Esri / OSM / AWS 高程 / 天地图）上的未纠偏偏移，绘制预览与实际下载覆盖范围均精准对齐；
  - 统一修复区域定位缩放（`zoomToArea` / `zoomToBbox` / `resetView`）基准转换；在 WGS84 与 GCJ-02 底图间切换时自动平移视口中心，地图与选区边界原地锁定不跳动；
  - 离线数据集预览为 GCJ-02 / BD-09 数据集安全扩展 MapLibre 边界范围，防止高缩放级别边缘瓦片被提前裁剪。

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
