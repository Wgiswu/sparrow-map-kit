<p align="center">
  <img src="app/src/assets/app-icon.png" width="116" height="116" alt="麻雀地图工具箱 Logo" />
</p>

<h1 align="center">麻雀地图工具箱（SparrowMapKit / smk）</h1>

<p align="center">
  <a href="https://github.com/Wgiswu/sparrow-map-kit/releases/latest">
    <img src="https://img.shields.io/github/v/release/Wgiswu/sparrow-map-kit?label=%E6%9C%80%E6%96%B0%E7%89%88%E6%9C%AC&color=2563eb" alt="Latest Release" />
  </a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0ea5e9" alt="Platform Windows x64" />
  <img src="https://img.shields.io/badge/stack-Rust%20%2B%20Tauri%20v2%20%2B%20Vue%203-10b981" alt="Tech Stack" />
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-64748b" alt="License" />
</p>

> [!IMPORTANT]
> 本工具源码开源但**不包含、不提供、不分发任何地图瓦片或高程数据**。内置的第三方在线图源配置仅作技术示例，所有地图数据版权归原服务商所有；**仅供个人学习、科研与合规评估使用，严禁用于任何商业用途、二次分发或违反服务商条款（ToS）的批量抓取。** 使用前请务必阅读文末[免责声明与合规说明](#免责声明与合规说明)。

轻量、高速、零外部 GIS 依赖的 Windows 离线地图瓦片下载、本地服务发布、大图拼接导出与 3D 地形工具箱（Rust + Tauri v2 + Vue 3 + MapLibre GL + CesiumJS）。

## 安装与在线更新（Windows 10 / 11 x64）

1. 前往本仓库 **[Releases](../../releases)** 页面，下载最新版本的 Windows 安装程序（`SparrowMapKit_<版本>_x64-setup.exe`）。
2. 双击运行简体中文安装向导即可完成安装（默认安装到当前用户目录，无需管理员权限；支持标准控制面板卸载）。
3. 首次运行若触发 Windows Defender SmartScreen 提示（个人开源项目未购买商业 EV 代码签名证书），点击 **「更多信息」→「仍要运行」** 即可。
4. **应用内一键在线更新（v1.1.0+）**：
   - 软件内置 **Ed25519 数字签名校验** 在线更新器，启动后自动后台检测新版本（可在「设置 → 常规与工作区」随时开关），也可在「关于 → 检查更新」手动触发；
   - 确认更新后自动下载、验签、静默覆盖安装并重启，**完整保留所有工作区数据、已下载瓦片、自定义图源与天地图凭据**；
   - 更新请求自动复用「设置 → 网络与代理」中的系统代理 / HTTP / SOCKS5 代理配置；
   - 已安装 `v1.0.0–v1.0.2` 的旧用户仅需最后手动覆盖安装一次 `v1.1.0`，后续版本均可一键在线升级。

## 核心特性

### 1. 高速离线瓦片下载、坐标自动对齐与智能防封
- **多方式选区与全链路基准对齐**：支持中国省 / 市 / 区县精确行政边界与外包矩形、地图矩形框选、0°–360° 经纬度直输，以及 GeoJSON / KML / Shapefile（`.shp`/`.zip`）导入；中国行政区划与离线索引精确按原生 `GCJ-02` 建模，在 GCJ-02 底图（高德 / 谷歌地形与矢量 / 腾讯 / 必应中国）与 WGS84 / CGCS2000 底图（谷歌影像 / Esri / OSM / AWS 高程 / 天地图）间均**自动零偏移对齐**，切换底图时视口原地锁定不跳动；导入外部矢量还可在编辑面板一键切换「源基准」（`WGS84` / `GCJ02` / `CGCS2000` / `BD09`）。
- **双存储格式与转码**：支持散文件目录 `{z}/{x}/{y}.{ext}`（原样 / PNG / JPG / 无损 WebP 转码）与单文件 `.mbtiles`（SQLite 批量事务写入 + 自动去重）。
- **全自动防封调度引擎**：按图源承受度自动运行 2 秒平滑慢启动 → RTT 膨胀提前退让 → HTTP 429 降速冷却 → 403 / 验证码页秒级暂停，支持同服务商多任务联动防叠加与断点续传。
- **22 个内置主流图源 + 自定义 TOML 编辑器**：涵盖谷歌、高德、天地图、Esri、必应、腾讯、OSM 与 AWS Terrarium 高程瓦片，清晰区分不透明底图（影像 / 矢量图 / 地形）与透明叠加层（路网注记 / 边界注记）。

### 2. 离线数据集管理与本地 HTTP / WMTS / 3D 地形服务
- **零拷贝纳管（多目录规范兼容）**：直接导入本地已有散文件瓦片目录（自动识别并兼容 `ZXY`、`ZYX`、`TMS` 反向与 `ArcGIS L/R/C` 散列缓存，支持导入前实时推算经纬度边界核对）、`.mbtiles` 与 Cesium `.terrain` 目录，不拷贝原始文件；安全删除默认仅移除索引，可选清理磁盘。
- **2D 多层叠加与在线对照**：支持多离线瓦片库同屏叠放、透明度/显隐/层级排序及在线底图对照。
- **内置本地只读 HTTP 服务**：一键发布全部离线数据集为标准 **XYZ**、**TileJSON 3.0**、**OGC WMTS 1.0.0** 及 **Cesium Quantized-Mesh 1.0 (`/terrain`)** 服务，支持局域网（`0.0.0.0`）共享与 `smk serve` 独立命令行运行，可直接接入 QGIS、ArcGIS、MapLibre 与 CesiumJS。

### 3. 专业 GIS 大图拼接与 Cesium 3D 地形引擎
- **低内存流式大图拼接**：支持输出 **PNG + PGW/PRJ**、**JPEG + JGW/PRJ**、**GeoTIFF** 与 **Cloud Optimized GeoTIFF（COG）**；支持按行政区精确裁剪与 **GCJ-02 → WGS84** 高精度重采样纠偏。
- **真实高程 Float32 DEM 导出**：直接将 Terrarium / Mapbox Terrain-RGB 高程瓦片解码为单波段 IEEE754 Float32 真实米制海拔 GeoTIFF / COG（自动写入 `GDAL_NODATA = -9999` 与 NoData 感知金字塔），并自动修复上游 40°N 等整数度 SRTM 分幅线的 1–2px 异常深渊接缝。
- **纯 Rust Cesium 3D 地形导出与内置预览**：无需 GDAL / CTB，多线程并行生成符合官方规范的 `EPSG:4326` TMS `quantized-mesh-1.0`（`.terrain` + `layer.json`，Martini RTIN 自适应网格简化 + 水密无缝边界 + 金字塔父级回退防断崖 + Extension 1 八面体顶点法线），并在软件内提供基于 `@cesium/engine` 的离线 3D 地形预览（支持离线卫星贴图、高程夸张、太阳光照、RTIN 线框与实时海拔读数）。

### 4. 现代化桌面体验与在线更新
- **自适应窗口与精致工作台**：按屏幕分辨率自动降一档匹配最佳窗口尺寸（如 2K 屏自动 1080p 打开）、开屏启动动画、浅色/深色主题、系统托盘常驻与单实例防重复打开。
- **应用内在线更新**：内置 `tauri-plugin-updater` 与 Ed25519 签名验证，顶栏新版本胶囊 + 进度弹窗，无缝跟进最新修复与功能迭代。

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

# 构建本地免装 Release 可执行文件（不生成安装包，无需签名私钥）
pnpm -C app tauri build --no-bundle

# 构建已签名的 Windows NSIS 安装包（需先设置 TAURI_SIGNING_PRIVATE_KEY）
pnpm -C app tauri build
```

## 发版流程（GitHub Actions 自动签名构建）

提前在仓库 `Settings → Secrets and variables → Actions` 配置 `TAURI_SIGNING_PRIVATE_KEY`（Ed25519 更新签名私钥；如设置了密码则同时配置 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`）。推送语义化版本标签（例如 `v1.1.0`）后，`.github/workflows/release.yml` 将在 `windows-latest` 自动完成 Rust/前端全量检查、打包并签名 Windows NSIS 安装程序（`SparrowMapKit_<版本>_x64-setup.exe` + `.sig`）、从 `CHANGELOG.md` 提取说明生成 `latest.json` 与 `SHA256SUMS.txt`，并发布 GitHub Release 供客户端一键在线更新。

```powershell
git tag -a v1.1.0 -m "Release v1.1.0"
git push origin main v1.1.0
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

