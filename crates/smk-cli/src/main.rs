//! `smk` 命令行工具。

use clap::{Args, Parser, Subcommand};
use indicatif::{ProgressBar, ProgressStyle};
use smk_core::{AppError, AppEvent, Datum, ErrorCode, EventSink, Settings, TaskKind, TaskState};
use smk_geo::area::{import as import_area, validate as validate_area};
use smk_geo::types::{AreaSpec, MultiPolygonDto};
use smk_geo::{TileMatrixSet, TmsId, cover_area, cover_area_zooms};
use smk_jobs::JobManager;
use smk_net::{DomainGuard, HttpPool};
use smk_serve::{LocalTileServer, TileReaders};
use smk_store::{Catalog, load_or_init_paths};
use smk_testkit::{MockConfig, MockServer};
use smk_tiles::{
    CredStore, DownloadOptions, SourceRegistry, TileDeps, TileOutputFormat, TileStorageMode,
    TileTaskSpec, cover_estimate, get_dataset, list_datasets, parse_zoom_spec, register_tile_job,
};
use std::fmt::Write as _;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

#[derive(Parser)]
#[command(name = "smk", about = "SparrowMapKit 麻雀地图工具箱 CLI", version)]
struct Cli {
    /// 覆盖工作区路径
    #[arg(long, global = true)]
    workspace: Option<PathBuf>,
    /// 日志级别（debug / info / warn）
    #[arg(long, global = true, default_value = "warn")]
    log_level: String,
    /// 出错时显示详细技术信息
    #[arg(long, short, global = true)]
    verbose: bool,

    #[command(subcommand)]
    cmd: TopCommand,
}

#[derive(Subcommand)]
enum TopCommand {
    /// 图源管理与测试
    Sources {
        #[command(subcommand)]
        sub: SourcesCmd,
    },
    /// 凭据管理
    Credential {
        #[command(subcommand)]
        sub: CredentialCmd,
    },
    /// 区域文件查看与校验
    Area {
        #[command(subcommand)]
        sub: AreaCmd,
    },
    /// 瓦片覆盖、估算与下载
    Tiles {
        #[command(subcommand)]
        sub: TilesCmd,
    },
    /// 任务管理
    Tasks {
        #[command(subcommand)]
        sub: TasksCmd,
    },
    /// 数据集查看
    Datasets {
        #[command(subcommand)]
        sub: DatasetsCmd,
    },
    /// 启动本地 HTTP 离线瓦片服务（XYZ / TileJSON / OGC WMTS）
    Serve {
        /// 监听端口（0 表示自动分配可用端口）
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// 允许局域网设备访问（绑定 0.0.0.0）
        #[arg(long)]
        lan: bool,
    },
    /// 基准测试
    Bench {
        #[command(subcommand)]
        sub: BenchCmd,
    },
}

#[derive(Subcommand)]
enum SourcesCmd {
    /// 列出全部图源
    List,
    /// 查看图源 TOML 定义
    Show { id: String },
    /// 请求单个测试瓦片
    Test {
        id: String,
        #[arg(long, default_value_t = 10)]
        z: u8,
        #[arg(long, default_value_t = 843)]
        x: u32,
        #[arg(long, default_value_t = 387)]
        y: u32,
    },
    /// 批量实测所有已启用内置图源并输出 Markdown 报告
    Check {
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum CredentialCmd {
    /// 从标准输入读取并保存凭据
    Set { name: String },
    /// 删除凭据
    Delete { name: String },
    /// 查看凭据配置状态
    Status,
}

#[derive(Subcommand)]
enum AreaCmd {
    /// 解析并校验区域文件
    Info { file: PathBuf },
}

#[derive(Subcommand)]
enum TilesCmd {
    /// 计算区域覆盖瓦片数
    Cover {
        #[arg(long)]
        area: PathBuf,
        #[arg(long)]
        zoom: String,
        #[arg(long)]
        source: Option<String>,
    },
    /// 估算区域下载瓦片数、字节大小与耗时
    Estimate {
        #[arg(long)]
        source: String,
        #[arg(long)]
        area: PathBuf,
        #[arg(long)]
        zoom: String,
        #[arg(long)]
        sample: bool,
    },
    /// 下载区域瓦片到本地（MBTiles 或 `{z}/{x}/{y}.{ext}` 目录）
    Download(DownloadArgs),
}

#[derive(Args)]
struct DownloadArgs {
    #[arg(long)]
    source: String,
    #[arg(long)]
    area: PathBuf,
    #[arg(long)]
    zoom: String,
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    concurrency: Option<u32>,
    #[arg(long)]
    qps: Option<u32>,
    #[arg(long)]
    no_adaptive: bool,
    /// 存储方式：mbtiles | directory
    #[arg(long, default_value = "mbtiles")]
    storage: String,
    /// 自定义保存目录（默认写入工作区 tiles/）
    #[arg(long)]
    out_dir: Option<PathBuf>,
    /// 输出图像格式：original | png | jpeg | webp
    #[arg(long, default_value = "original")]
    format: String,
    /// JPEG 压缩质量（1-100，默认 85）
    #[arg(long, default_value_t = 85)]
    jpeg_quality: u8,
}

#[derive(Subcommand)]
enum TasksCmd {
    /// 列出任务
    List,
    /// 查看任务详情
    Show { id: String },
    /// 恢复已暂停任务
    Resume { id: String },
    /// 重试失败瓦片
    RetryFailed { id: String },
    /// 取消任务
    Cancel { id: String },
    /// 删除任务
    Delete {
        id: String,
        #[arg(long)]
        data: bool,
    },
}

#[derive(Subcommand)]
enum DatasetsCmd {
    /// 列出数据集
    List,
    /// 查看数据集详情
    Info { id: String },
}

#[derive(Subcommand)]
enum BenchCmd {
    /// 覆盖算法性能基准
    Cover {
        #[arg(long, default_value_t = 10_000)]
        vertices: usize,
        #[arg(long, default_value_t = 18)]
        zoom: u8,
    },
    /// 本地 Mock 服务器下载吞吐基准
    Download {
        #[arg(long, default_value_t = 100_000)]
        tiles: u64,
        #[arg(long, default_value_t = 64)]
        concurrency: u32,
    },
}

struct ConsoleSink {
    pb: ProgressBar,
    task_id: String,
}

impl EventSink for ConsoleSink {
    fn emit(&self, ev: AppEvent) {
        match ev {
            AppEvent::TaskProgress(p) if p.task_id == self.task_id => {
                self.pb.set_length(p.total.max(1));
                self.pb.set_position(p.done.saturating_add(p.empty));
                self.pb.set_message(format!(
                    "{} | {:.0} tiles/s | fail={} | conc={}",
                    p.phase, p.tps, p.failed, p.concurrency
                ));
            }
            AppEvent::TaskLog(l) if l.task_id == self.task_id => {
                if matches!(
                    l.level,
                    smk_core::LogLevel::Warn | smk_core::LogLevel::Error
                ) {
                    self.pb.println(format!("[{:?}] {}", l.level, l.msg));
                }
            }
            _ => {}
        }
    }
}

struct DynamicConsoleSink {
    pb: ProgressBar,
    tid_slot: Arc<std::sync::Mutex<String>>,
}

impl EventSink for DynamicConsoleSink {
    fn emit(&self, ev: AppEvent) {
        let tid = self.tid_slot.lock().map(|g| g.clone()).unwrap_or_default();
        if tid.is_empty() {
            return;
        }
        ConsoleSink {
            pb: self.pb.clone(),
            task_id: tid,
        }
        .emit(ev);
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let filter = tracing_subscriber::EnvFilter::try_new(&cli.log_level)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .try_init();

    match run(cli.workspace.as_deref(), cli.cmd).await {
        Ok(code) => code,
        Err(err) => {
            if cli.verbose {
                eprintln!("{err}");
            } else {
                eprintln!("[{}] {}", err.code, err.message);
            }
            ExitCode::from(1)
        }
    }
}

async fn run(workspace_override: Option<&Path>, cmd: TopCommand) -> Result<ExitCode, AppError> {
    // 独立无工作区命令
    match &cmd {
        TopCommand::Area {
            sub: AreaCmd::Info { file },
        } => {
            let areas = import_area(file).map_err(AppError::from)?;
            for (i, a) in areas.iter().enumerate() {
                let rep = validate_area(a).map_err(AppError::from)?;
                println!(
                    "#{} label={} datum={} vertices={} bbox={:?} warnings={:?}",
                    i + 1,
                    a.label.as_deref().unwrap_or("-"),
                    a.datum,
                    rep.vertex_count,
                    rep.bbox_wgs84,
                    rep.warnings
                );
            }
            return Ok(ExitCode::SUCCESS);
        }
        TopCommand::Bench {
            sub: BenchCmd::Cover { vertices, zoom },
        } => {
            let area = noisy_circle_area(*vertices);
            let tms = TileMatrixSet::get(TmsId::WebMercatorQuad);
            let t0 = Instant::now();
            let spans = cover_area(&area, tms, Datum::Wgs84, *zoom).map_err(AppError::from)?;
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            println!(
                "cover vertices={} zoom={} tiles={} elapsed_ms={:.2}",
                vertices,
                zoom,
                spans.count(),
                ms
            );
            return Ok(ExitCode::SUCCESS);
        }
        TopCommand::Bench {
            sub: BenchCmd::Download { tiles, concurrency },
        } => {
            run_bench_download(*tiles, *concurrency).await?;
            return Ok(ExitCode::SUCCESS);
        }
        _ => {}
    }

    let paths = load_or_init_paths(workspace_override).map_err(AppError::from)?;
    let catalog = Catalog::open(&paths.catalog_db).map_err(AppError::from)?;
    let settings = catalog.load_settings().await.map_err(AppError::from)?;
    let (_settings_tx, settings_rx) = watch::channel(Arc::new(settings.clone()));
    let http = HttpPool::new(settings_rx.clone()).map_err(AppError::from)?;
    let sources = SourceRegistry::load(catalog.clone()).await?;
    let creds = CredStore::system();

    match cmd {
        TopCommand::Sources { sub } => match sub {
            SourcesCmd::List => {
                for s in sources.list(&creds) {
                    println!(
                        "{:<20} {:<18} {:<8} z{}-{} enabled={} builtin={}",
                        s.id, s.name, s.datum, s.zoom[0], s.zoom[1], s.enabled, s.builtin
                    );
                }
            }
            SourcesCmd::Show { id } => {
                println!("{}", sources.get_toml(&id)?);
            }
            SourcesCmd::Test { id, z, x, y } => {
                let res = sources.test_tile(&id, z, x, y, &http, &creds).await?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&res).map_err(AppError::internal)?
                );
            }
            SourcesCmd::Check { out } => {
                let mut report = String::from(
                    "| id | status | millis | bytes | format |\n|---|---|---|---|---|\n",
                );
                for s in sources.list(&creds) {
                    if !s.enabled {
                        continue;
                    }
                    let (z, x, y) = if s.id == "osm-standard" {
                        (3u8, 6u32, 3u32)
                    } else {
                        (10u8, 843u32, 387u32)
                    };
                    match sources.test_tile(&s.id, z, x, y, &http, &creds).await {
                        Ok(r) => {
                            let line = format!(
                                "| {} | {} | {} | {} | {} |\n",
                                s.id,
                                r.status,
                                r.millis,
                                r.bytes,
                                r.format.as_deref().unwrap_or("-")
                            );
                            report.push_str(&line);
                        }
                        Err(e) => {
                            let _ = writeln!(
                                report,
                                "| {} | ERR({}) | - | - | {} |",
                                s.id, e.code, e.message
                            );
                        }
                    }
                }
                if let Some(p) = out {
                    std::fs::write(&p, &report)?;
                    println!("已写入报告: {}", p.display());
                } else {
                    print!("{report}");
                }
            }
        },
        TopCommand::Credential { sub } => match sub {
            CredentialCmd::Set { name } => {
                eprintln!("请输入凭据 {name} 的密钥（输入后按回车）:");
                let mut line = String::new();
                io::stdin().lock().read_line(&mut line)?;
                creds.set(&name, line.trim())?;
                println!("凭据 {name} 已保存");
            }
            CredentialCmd::Delete { name } => {
                creds.delete(&name)?;
                println!("凭据 {name} 已删除");
            }
            CredentialCmd::Status => {
                for st in creds.status() {
                    println!(
                        "{:<12} {}",
                        st.name,
                        if st.is_set { "已设置" } else { "未设置" }
                    );
                }
            }
        },
        TopCommand::Tiles { sub } => match sub {
            TilesCmd::Cover { area, zoom, source } => {
                let areas = import_area(&area).map_err(AppError::from)?;
                let area_spec = merge_areas(areas)?;
                let zooms = parse_zoom_spec(&zoom)?;
                let (tms, datum) = if let Some(sid) = source {
                    let s = sources.get(&sid).ok_or_else(|| {
                        AppError::new(ErrorCode::NotFound, format!("图源 {sid} 不存在"))
                    })?;
                    (TileMatrixSet::get(s.tms), s.datum)
                } else {
                    (TileMatrixSet::get(TmsId::WebMercatorQuad), Datum::Wgs84)
                };
                let spans_list =
                    cover_area_zooms(&area_spec, tms, datum, &zooms).map_err(AppError::from)?;
                let mut total = 0u64;
                for sp in spans_list {
                    println!("z{:<2}: {} tiles", sp.z, sp.count());
                    total += sp.count();
                }
                println!("total: {total} tiles");
            }
            TilesCmd::Estimate {
                source,
                area,
                zoom,
                sample,
            } => {
                let src = sources.get(&source).ok_or_else(|| {
                    AppError::new(ErrorCode::NotFound, format!("图源 {source} 不存在"))
                })?;
                let areas = import_area(&area).map_err(AppError::from)?;
                let area_spec = merge_areas(areas)?;
                let zooms = parse_zoom_spec(&zoom)?;
                let est = cover_estimate(
                    &src,
                    &area_spec,
                    &zooms,
                    sample,
                    &http,
                    &creds,
                    None,
                    src.limits
                        .concurrency
                        .min(settings.download.global_concurrency),
                )
                .await?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&est).map_err(AppError::internal)?
                );
            }
            TilesCmd::Download(args) => {
                let src = sources.get(&args.source).ok_or_else(|| {
                    AppError::new(ErrorCode::NotFound, format!("图源 {} 不存在", args.source))
                })?;
                let areas = import_area(&args.area).map_err(AppError::from)?;
                let area_spec = merge_areas(areas)?;
                let zooms = parse_zoom_spec(&args.zoom)?;
                let name = args.name.unwrap_or_else(|| {
                    format!(
                        "{}-{}",
                        src.name,
                        area_spec.label.as_deref().unwrap_or("区域")
                    )
                });

                let storage = match args.storage.to_ascii_lowercase().as_str() {
                    "mbtiles" => TileStorageMode::Mbtiles,
                    "directory" | "dir" => TileStorageMode::Directory,
                    other => {
                        return Err(AppError::new(
                            ErrorCode::InvalidArgument,
                            format!("不支持的存储方式 {other}（可选 mbtiles / directory）"),
                        ));
                    }
                };
                let output_format = match args.format.to_ascii_lowercase().as_str() {
                    "original" | "orig" | "auto" => TileOutputFormat::Original,
                    "png" => TileOutputFormat::Png,
                    "jpg" | "jpeg" => TileOutputFormat::Jpeg,
                    "webp" => TileOutputFormat::Webp,
                    other => {
                        return Err(AppError::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "不支持的输出格式 {other}（可选 original / png / jpeg / webp）"
                            ),
                        ));
                    }
                };

                let spec = TileTaskSpec {
                    version: 1,
                    name: name.clone(),
                    source_id: args.source,
                    area: area_spec,
                    zooms,
                    options: DownloadOptions {
                        concurrency: args.concurrency,
                        qps: args.qps,
                        retries: settings.download.retries,
                        failure_rounds: settings.download.failure_rounds,
                        adaptive: !args.no_adaptive,
                        storage,
                        output_dir: args.out_dir.map(|p| p.to_string_lossy().into_owned()),
                        output_format,
                        jpeg_quality: args.jpeg_quality.clamp(1, 100),
                    },
                };

                let pb = ProgressBar::new(1);
                pb.set_style(
                    ProgressStyle::with_template(
                        "{spinner:.green} [{elapsed_precise}] [{bar:40.cyan/blue}] {pos}/{len} ({msg})",
                    )
                    .unwrap_or_else(|_| ProgressStyle::default_bar()),
                );

                let (_max_tx, max_rx) = watch::channel(settings.download.max_running_tasks);
                let tid_slot = Arc::new(std::sync::Mutex::new(String::new()));

                let sink: Arc<dyn EventSink> = Arc::new(DynamicConsoleSink {
                    pb: pb.clone(),
                    tid_slot: Arc::clone(&tid_slot),
                });
                let mgr = JobManager::new(catalog.clone(), sink, max_rx);
                register_tile_job(
                    &mgr,
                    TileDeps {
                        http,
                        sources,
                        creds,
                        workspace: paths.workspace_dir.clone(),
                        settings: settings_rx,
                        guard: DomainGuard::new(),
                    },
                );

                let task = mgr
                    .create(
                        TaskKind::Tiles,
                        &name,
                        serde_json::to_string(&spec).map_err(AppError::internal)?,
                    )
                    .await?;
                if let Ok(mut g) = tid_slot.lock() {
                    (*g).clone_from(&task.id);
                }
                mgr.start(&task.id).await?;
                println!("任务已启动: {}", task.id);

                let code = wait_cli_task(&mgr, &task.id, &pb).await?;
                return Ok(code);
            }
        },
        TopCommand::Tasks { sub } => {
            let (_max_tx, max_rx) = watch::channel(settings.download.max_running_tasks);
            let sink: Arc<dyn EventSink> = Arc::new(smk_core::NullSink);
            let mgr = JobManager::new(catalog.clone(), sink, max_rx);
            register_tile_job(
                &mgr,
                TileDeps {
                    http,
                    sources,
                    creds,
                    workspace: paths.workspace_dir.clone(),
                    settings: settings_rx,
                    guard: DomainGuard::new(),
                },
            );
            mgr.recover().await?;

            match sub {
                TasksCmd::List => {
                    for t in mgr.list(None).await? {
                        println!(
                            "{} | {:<18} | {:?} | {}/{} (empty={}, fail={})",
                            t.id, t.name, t.state, t.done, t.total, t.empty, t.failed
                        );
                    }
                }
                TasksCmd::Show { id } => {
                    let detail = mgr.detail(&id).await?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&detail).map_err(AppError::internal)?
                    );
                }
                TasksCmd::Resume { id } | TasksCmd::RetryFailed { id } => {
                    let pb = ProgressBar::new(1);
                    mgr.resume(&id).await?;
                    let code = wait_cli_task(&mgr, &id, &pb).await?;
                    return Ok(code);
                }
                TasksCmd::Cancel { id } => {
                    mgr.cancel(&id).await?;
                    println!("已取消任务 {id}");
                }
                TasksCmd::Delete { id, data } => {
                    mgr.delete(&id, data).await?;
                    println!("已删除任务 {id}");
                }
            }
        }
        TopCommand::Datasets { sub } => match sub {
            DatasetsCmd::List => {
                for ds in list_datasets(&catalog, None).await? {
                    println!(
                        "{} | {} | z{:?}-{:?} | {} bytes | {}",
                        ds.id, ds.title, ds.min_zoom, ds.max_zoom, ds.bytes, ds.path
                    );
                }
            }
            DatasetsCmd::Info { id } => {
                let ds = get_dataset(&catalog, &id).await?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&ds).map_err(AppError::internal)?
                );
            }
        },
        TopCommand::Serve { port, lan } => {
            let readers = TileReaders::new(catalog.clone());
            let srv = LocalTileServer::new(catalog.clone(), readers);
            let status = srv.start(port, lan).await?;
            let url = &status.local_url;
            println!("麻雀地图工具箱 本地 HTTP 瓦片服务已启动：{url}");
            for lan_url in &status.lan_urls {
                println!("局域网地址：{lan_url}");
            }
            println!("WMTS Capabilities：{url}/wmts/1.0.0/WMTSCapabilities.xml");
            println!("按 Ctrl+C 停止服务...");
            let _ = tokio::signal::ctrl_c().await;
            srv.stop().await;
            println!("服务已停止。");
        }
        TopCommand::Area { .. } | TopCommand::Bench { .. } => {}
    }

    Ok(ExitCode::SUCCESS)
}

async fn wait_cli_task(mgr: &JobManager, id: &str, pb: &ProgressBar) -> Result<ExitCode, AppError> {
    let mut interrupted = false;
    loop {
        let d = mgr.detail(id).await?;
        match d.summary.state {
            TaskState::Completed => {
                pb.finish_with_message("已完成");
                println!(
                    "完成：done={} empty={} failed={} dataset={}",
                    d.summary.done,
                    d.summary.empty,
                    d.summary.failed,
                    d.summary.dataset_id.as_deref().unwrap_or("-")
                );
                return Ok(ExitCode::SUCCESS);
            }
            TaskState::CompletedWithErrors => {
                pb.finish_with_message("完成（含失败）");
                println!(
                    "完成但含失败：done={} empty={} failed={}",
                    d.summary.done, d.summary.empty, d.summary.failed
                );
                return Ok(ExitCode::from(1));
            }
            TaskState::Paused => {
                pb.finish_with_message("已暂停");
                return Ok(if interrupted {
                    ExitCode::from(130)
                } else {
                    ExitCode::SUCCESS
                });
            }
            TaskState::Canceled => {
                pb.finish_with_message("已取消");
                return Ok(ExitCode::from(130));
            }
            TaskState::Failed => {
                pb.finish_with_message("失败");
                return Err(AppError::new(ErrorCode::Internal, "任务执行失败"));
            }
            _ => {}
        }

        tokio::select! {
            _ = tokio::signal::ctrl_c(), if !interrupted => {
                interrupted = true;
                pb.println("收到中断信号，正在优雅暂停并保存进度...");
                mgr.pause(id).await?;
            }
            () = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
    }
}

async fn run_bench_download(tiles: u64, concurrency: u32) -> Result<(), AppError> {
    let dir = tempfile::tempdir()?;
    let paths = load_or_init_paths(Some(dir.path()))?;
    let catalog = Catalog::open(&paths.catalog_db).map_err(AppError::from)?;
    let mut settings = Settings::default();
    settings.download.global_concurrency = concurrency;
    settings.download.per_host_concurrency = concurrency;
    let (_stx, srx) = watch::channel(Arc::new(settings.clone()));
    let http = HttpPool::new(srx.clone()).map_err(AppError::from)?;
    let sources = SourceRegistry::load(catalog.clone()).await?;
    let creds = CredStore::in_memory();

    let mock = MockServer::start(MockConfig::default()).await;
    sources
        .upsert(
            &format!(
                "id = \"bench-mock\"\nname = \"BenchMock\"\nurl = \"{}\"\nzoom = [0, 20]\n[limits]\nconcurrency = {concurrency}\n",
                mock.url_template()
            ),
            &creds,
        )
        .await?;

    // 根据目标瓦片数估算正方形瓦片边长（z16 下每格 ~0.00549°）
    #[allow(clippy::cast_precision_loss)]
    let side = (tiles as f64).sqrt().ceil().max(1.0);
    let deg_per_tile = 360.0 / f64::from(1u32 << 16);
    let span_deg = (side - 0.5) * deg_per_tile;
    let area = AreaSpec {
        geometry: MultiPolygonDto {
            polygons: vec![vec![vec![
                [116.0, 39.0],
                [116.0 + span_deg, 39.0],
                [116.0 + span_deg, 39.0 + span_deg],
                [116.0, 39.0 + span_deg],
                [116.0, 39.0],
            ]]],
        },
        datum: Datum::Wgs84,
        buffer_tiles: 0,
        label: Some("bench".to_owned()),
    };

    let spec = TileTaskSpec {
        version: 1,
        name: "bench".to_owned(),
        source_id: "bench-mock".to_owned(),
        area,
        zooms: vec![16],
        options: DownloadOptions {
            concurrency: Some(concurrency),
            qps: Some(0),
            retries: 0,
            failure_rounds: 0,
            adaptive: false,
            ..DownloadOptions::default()
        },
    };

    let (_mtx, mrx) = watch::channel(1);
    let mgr = JobManager::new(catalog, Arc::new(smk_core::NullSink), mrx);
    register_tile_job(
        &mgr,
        TileDeps {
            http,
            sources,
            creds,
            workspace: paths.workspace_dir,
            settings: srx,
            guard: DomainGuard::new(),
        },
    );

    let task = mgr
        .create(
            TaskKind::Tiles,
            "bench",
            serde_json::to_string(&spec).map_err(AppError::internal)?,
        )
        .await?;

    let started = Instant::now();
    mgr.start(&task.id).await?;
    loop {
        let d = mgr.detail(&task.id).await?;
        if d.summary.state == TaskState::Completed {
            let secs = started.elapsed().as_secs_f64().max(0.001);
            let tps = (d.summary.done as f64) / secs;
            println!(
                "bench_download target={} actual={} concurrency={} elapsed_s={:.2} throughput={:.1} tiles/s",
                tiles, d.summary.done, concurrency, secs, tps
            );
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(())
}

fn merge_areas(areas: Vec<AreaSpec>) -> Result<AreaSpec, AppError> {
    let mut polygons = Vec::new();
    let mut labels = Vec::new();
    let mut datum = Datum::Wgs84;
    let mut buffer = 0u8;
    for (idx, a) in areas.into_iter().enumerate() {
        if idx == 0 {
            datum = a.datum;
            buffer = a.buffer_tiles;
        }
        if let Some(lbl) = a.label {
            labels.push(lbl);
        }
        polygons.extend(a.geometry.polygons);
    }
    if polygons.is_empty() {
        return Err(AppError::new(
            ErrorCode::GeometryInvalid,
            "未找到有效多边形",
        ));
    }
    Ok(AreaSpec {
        geometry: MultiPolygonDto { polygons },
        datum,
        buffer_tiles: buffer,
        label: if labels.is_empty() {
            None
        } else {
            Some(labels.join("+"))
        },
    })
}

fn noisy_circle_area(vertices: usize) -> AreaSpec {
    let mut ring = Vec::with_capacity(vertices + 1);
    for i in 0..vertices {
        let ang = 2.0 * std::f64::consts::PI * (i as f64) / (vertices as f64);
        let r = 5.0 * (1.0 + 0.05 * (ang * 17.0).sin());
        ring.push([113.0 + r * ang.cos(), 23.0 + r * ang.sin()]);
    }
    ring.push(ring[0]);
    AreaSpec {
        geometry: MultiPolygonDto {
            polygons: vec![vec![ring]],
        },
        datum: Datum::Wgs84,
        buffer_tiles: 0,
        label: Some("bench".to_owned()),
    }
}
