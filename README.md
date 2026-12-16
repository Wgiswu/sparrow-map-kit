<p align="center">
  <img src="app/src/assets/app-icon.png" width="116" height="116" alt="麻雀地图工具箱 Logo" />
</p>

<h1 align="center">麻雀地图工具箱（SparrowMapKit / smk）</h1>

> [!IMPORTANT]
> 本工具源码开源但**不包含、不提供、不分发任何地图瓦片或高程数据**。内置的第三方在线图源配置仅作技术示例，所有地图数据版权归原服务商所有；**仅供个人学习、科研与合规评估使用，严禁用于任何商业用途、二次分发或违反服务商条款（ToS）的批量抓取。** 使用前请务必阅读文末[免责声明与合规说明](#免责声明与合规说明)。

轻量、高速、零外部 GIS 依赖的 Windows 离线地图瓦片下载、本地服务发布、大图拼接导出与 3D 地形工具箱（Rust + Tauri v2 + Vue 3 + MapLibre GL + CesiumJS）。

## 安装与下载（Windows 10 / 11 x64）

1. 前往本仓库右侧的 **[Releases](../../releases)** 页面，下载最新版本的 Windows 安装程序（`麻雀地图工具箱_<版本>_x64-setup.exe`）。
2. 双击运行简体中文安装向导即可完成安装（默认安装到当前用户目录，无需管理员权限；支持标准控制面板卸载）。
3. 首次运行若触发 Windows Defender SmartScreen 提示（个人开源项目未购买商业 EV 代码签名证书），点击 **「更多信息」→「仍要运行」** 即可。

## v1.0.0 核心特性

### 1. 高速离线瓦片下载与智能防封
- **多方式选区**：内置中国省 / 市 / 区县精确行政边界与外包矩形、地图矩形框选、0°–360° 经纬度直输，以及 GeoJSON / KML / Shapefile（`.shp`/`.zip`）导入。
- **双存储格式与转码**：支持散文件目录 `{z}/{x}/{y}.{ext}`（原样 / PNG / JPG / 无损 WebP 转码）与单文件 `.mbtiles`（SQLite 批量事务写入 + 自动去重）。
- **全自动防封调度引擎**：按图源承受度自动运行 2 秒平滑慢启动 → RTT 膨胀提前退让 → HTTP 429 降速冷却 → 403 / 验证码页秒级暂停，支持同服务商多任务联动防叠加与断点续传。
- **22 个内置主流图源 + 自定义 TOML 编辑器**：涵盖谷歌、高德、天地图、Esri、必应、腾讯、OSM 与 AWS Terrarium 高程瓦片，清晰区分不透明底图（影像 / 矢量图 / 地形）与透明叠加层（路网注记 / 边界注记）。

### 2. 离线数据集管理与本地 HTTP / WMTS / 3D 地形服务
- **零拷贝纳管**：直接导入本地已有散文件瓦片目录（兼容 `ZXY`、`ZYX`、`TMS` 反向与 `ArcGIS L/R/C` 散列缓存，支持导入前实时推算经纬度核对）、`.mbtiles` 与 Cesium `.terrain` 目录，不拷贝原始文件；安全删除默认仅移除索引，可选清理磁盘。
- **2D 多层叠加与在线对照**：支持多离线瓦片库同屏叠放、透明度/显隐/层级排序及在线底图对照。
- **内置本地只读 HTTP 服务**：一键发布全部离线数据集为标准 **XYZ**、**TileJSON 3.0**、**OGC WMTS 1.0.0** 及 **Cesium Quantized-Mesh 1.0 (`/terrain`)** 服务，支持局域网（`0.0.0.0`）共享与 `smk serve` 独立命令行运行，可直接接入 QGIS、ArcGIS、MapLibre 与 CesiumJS。

### 3. 专业 GIS 大图拼接与 Cesium 3D 地形引擎
- **低内存流式大图拼接**：支持输出 **PNG + PGW/PRJ**、**JPEG + JGW/PRJ**、**GeoTIFF** 与 **Cloud Optimized GeoTIFF（COG）**；支持按行政区精确裁剪与 **GCJ-02 → WGS84** 高精度重采样纠偏。
- **真实高程 Float32 DEM 导出**：直接将 Terrarium / Mapbox Terrain-RGB 高程瓦片解码为单波段 IEEE754 Float32 真实米制海拔 GeoTIFF / COG（自动写入 `GDAL_NODATA = -9999` 与 NoData 感知金字塔），并自动修复上游 40°N 等整数度 SRTM 分幅线的 1–2px 异常深渊接缝。
- **纯 Rust Cesium 3D 地形导出与内置预览**：无需 GDAL / CTB，多线程并行生成符合官方规范的 `EPSG:4326` TMS `quantized-mesh-1.0`（`.terrain` + `layer.json`，Martini RTIN 自适应网格简化 + 水密无缝边界 + 金字塔父级回退防断崖 + Extension 1 八面体顶点法线），并在软件内提供基于 `@cesium/engine` 的离线 3D 地形预览（支持离线卫星贴图、高程夸张、太阳光照、RTIN 线框与实时海拔读数）。

## 目录结构

- `crates/smk-core`：公共领域类型、错误码、事件总线与凭据脱敏
- `crates/smk-geo`：坐标投影、瓦片数学、GCJ-02/BD-09 转换、区域导入与扫描线覆盖算法
- `crates/smk-net`：HTTP 连接池、动态限速、指数退避重试、AIMD 自适应并发与图像格式嗅探
- `crates/smk-store`：Catalog SQLite（设置、任务、数据集、图源）与 MBTiles 批量读写
- `crates/smk-jobs`：通用异步任务调度与断点恢复引擎
- `crates/smk-tiles`：图源注册表、瓦片下载、零拷贝导入、流式大图/COG/Float32 DEM 导出与纯 Rust Cesium Quantized-Mesh 1.0 生成引擎
- `crates/smk-serve`：`smk://` 自定义协议路由、本地只读 HTTP 服务器（XYZ / TileJSON / WMTS / Cesium Terrain）
- `crates/smk-testkit`：本地 Mock 瓦片服务器与端到端测试夹具
- `crates/smk-cli`：`smk` 命令行工具（含 `smk serve`）
- `app/`：Tauri v2 + Vue 3 + Naive UI + MapLibre GL + `@cesium/engine` 桌面应用
- `sources/`：22 个内置图源 TOML 定义

## 构建与测试

```powershell
# Rust 格式、静态检查与全量测试
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 前端检查、测试与构建
pnpm -C app lint
pnpm -C app test
pnpm -C app build

# 启动桌面应用（开发模式）
pnpm -C app tauri dev

# 构建 Windows NSIS 中文安装包
pnpm -C app tauri build
```

## 发版流程（GitHub Actions 自动构建）

推送语义化版本标签（例如 `v1.0.0`）后，`.github/workflows/release.yml` 将在 `windows-latest` 自动完成 Rust/前端全量检查、打包 Windows NSIS 安装程序、生成 `SHA256SUMS.txt` 并发布 GitHub Release。

```powershell
git tag -a v1.0.0 -m "麻雀地图工具箱 v1.0.0"
git push origin main --tags
```

## 免责声明与合规说明

在使用或分发本软件前，请仔细阅读并同意以下条款；**一旦下载、编译或运行本软件，即视为您已充分理解并自愿承担全部使用风险**：

1. **工具性质与开源许可范围**
   - 本项目软件源代码采用 `MIT OR Apache-2.0` 双重开源许可协议发布，仅提供通用的瓦片协议解析、地理投影计算、本地格式转换与可视化预览等技术能力。
   - 本软件及本仓库**不内置、不缓存、不托管、不分发任何第三方地图影像、矢量瓦片或高程数据**。
2. **第三方图源版权与使用条款（ToS）**
   - `sources/` 目录中提供的在线地图图源模板（如 Google、高德、天地图、Esri、Bing、腾讯、OpenStreetMap、AWS Terrarium 等）仅用于演示配置语法与个人学习测试。
   - 通过本工具访问并获取的一切在线地图、影像、注记及高程数据，其知识产权与版权均完全归属于原地图服务提供商。使用者必须严格遵守各服务商的服务条款（Terms of Service）、API 配额及访问频率限制，**严禁将获取的第三方数据用于任何商业用途、公开再分发或恶意高频抓取**。
   - 对于需要官方授权凭据（API Key / Token）的服务（如天地图等），请向官方渠道合法申请个人密钥并自行妥善保管。
3. **测绘与地理信息合规**
   - 在中国大陆地区使用本软件处理地理空间数据时，使用者须严格遵守《中华人民共和国测绘法》《地图管理条例》等相关法律法规，不得违规采集、存储、公开或发布涉密地理信息及未经审核的公开版地图。
   - 软件内提供的坐标转换功能（GCJ-02 / BD-09 ↔ WGS84）均基于公开学术资料与开源社区通用算法实现，仅用于科研学习与精度评估，不构成任何官方测绘基准转换。
4. **责任豁免**
   - 本软件按「现状（AS IS）」提供，不附带任何明示或暗示的担保。因违反服务商条款或法律法规使用本软件而导致的任何后果（包括但不限于 IP 封禁、API 账号限制、版权纠纷、数据损失或行政/法律责任），均由**使用者自行承担**，项目作者与贡献者不承担任何直接、间接或连带责任。
5. **权利人通知与移除（Notice & Takedown）**
   - 如任何地图服务提供商或合法权利人认为本仓库中的示例图源配置或相关内容存在不妥或潜在侵权，请通过 [GitHub Issues](../../issues) 告知，我们将在核实后第一时间删除相关配置。

---

### Disclaimer (English)

- **Software Only, No Bundled Map Data**: SparrowMapKit is an open-source technical utility licensed under `MIT OR Apache-2.0`. This repository does **not** host, bundle, or redistribute any third-party map tiles, imagery, or elevation datasets.
- **Third-Party Terms & Copyright**: Sample tile-source definitions under `sources/` are provided strictly for **personal learning, academic research, and interoperability testing**. All copyrights and intellectual property rights in third-party map data belong solely to their respective providers. Users are solely responsible for complying with each provider's Terms of Service, rate limits, and applicable local surveying/mapping laws. **Commercial use, unauthorized redistribution, or abusive scraping of third-party tile services is strictly prohibited.**
- **No Warranty & Limitation of Liability**: This software is provided "AS IS" without warranty of any kind. The authors and contributors assume zero liability for any IP bans, account suspensions, copyright disputes, or legal consequences arising from how users operate this tool.
- **Takedown Requests**: If you are a map data provider or rights holder and wish to have a sample source definition removed, please open an issue in this repository and it will be removed promptly upon verification.

