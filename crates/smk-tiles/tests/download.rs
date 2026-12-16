use smk_core::{ChannelSink, Datum, EventSink, Settings, TaskKind, TaskState};
use smk_geo::types::{AreaSpec, MultiPolygonDto};
use smk_geo::{TileMatrixSet, cover_area_zooms};
use smk_jobs::JobManager;
use smk_net::{DomainGuard, HttpPool, ImgFmt, sniff};
use smk_store::{Catalog, MbtilesMode, format_xxh3_hex, open_mbtiles_reader, xxh3_hash128};
use smk_testkit::{MockConfig, MockServer};
use smk_tiles::{
    CredStore, DownloadOptions, SourceRegistry, TileDeps, TileOutputFormat, TileStorageMode,
    TileTaskSpec, get_dataset, register_tile_job,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

fn test_area() -> AreaSpec {
    // 大约覆盖 z10 下约 25-36 个瓦片的小范围，或者 z12 下几百个瓦片
    AreaSpec {
        geometry: MultiPolygonDto {
            polygons: vec![vec![vec![
                [116.2, 39.7],
                [116.7, 39.7],
                [116.7, 40.2],
                [116.2, 40.2],
                [116.2, 39.7],
            ]]],
        },
        datum: Datum::Wgs84,
        buffer_tiles: 0,
        label: Some("北京测试区".to_owned()),
    }
}

struct TestHarness {
    _dir: tempfile::TempDir,
    catalog: Catalog,
    sources: SourceRegistry,
    creds: CredStore,
    mgr: JobManager,
    _settings_tx: watch::Sender<Arc<Settings>>,
}

impl TestHarness {
    async fn new(settings: Settings) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let ws = dir.path().to_path_buf();
        std::fs::create_dir_all(ws.join("tiles")).expect("tiles dir");
        let catalog = Catalog::open(&ws.join("catalog.sqlite")).expect("catalog");
        let sources = SourceRegistry::load(catalog.clone())
            .await
            .expect("sources");
        let creds = CredStore::in_memory();
        let (settings_tx, settings_rx) = watch::channel(Arc::new(settings.clone()));
        let http = HttpPool::new(settings_rx.clone()).expect("http");

        let (max_tx, max_rx) = watch::channel(settings.download.max_running_tasks);
        let _ = Box::leak(Box::new(max_tx)); // keep receiver alive
        let (sink, _rx) = ChannelSink::unbounded();
        let sink: Arc<dyn EventSink> = Arc::new(sink);
        let mgr = JobManager::new(catalog.clone(), sink, max_rx);

        register_tile_job(
            &mgr,
            TileDeps {
                http,
                sources: sources.clone(),
                creds: creds.clone(),
                workspace: ws,
                settings: settings_rx,
                guard: DomainGuard::new(),
            },
        );

        Self {
            _dir: dir,
            catalog,
            sources,
            creds,
            mgr,
            _settings_tx: settings_tx,
        }
    }

    async fn wait_until_terminal_or_paused(
        &self,
        id: &str,
        timeout_secs: u64,
    ) -> smk_jobs::TaskDetail {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
        loop {
            let detail = self.mgr.detail(id).await.expect("detail");
            match detail.summary.state {
                TaskState::Completed
                | TaskState::CompletedWithErrors
                | TaskState::Paused
                | TaskState::Failed
                | TaskState::Canceled => return detail,
                _ => {}
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timeout waiting task {id}, current state: {:?}",
                detail.summary.state
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    async fn assert_invariants(&self, id: &str, source_id: &str, area: &AreaSpec, zooms: &[u8]) {
        let detail = self.mgr.detail(id).await.expect("detail");
        let ds_id = detail.summary.dataset_id.as_ref().expect("dataset_id");
        let ds = smk_tiles::get_dataset(&self.catalog, ds_id)
            .await
            .expect("dataset");
        let src = self.sources.get(source_id).expect("source");
        let spans_list =
            cover_area_zooms(area, TileMatrixSet::get(src.tms), src.datum, zooms).expect("cover");

        let reader =
            open_mbtiles_reader(&PathBuf::from(&ds.path), MbtilesMode::ReadOnly).expect("open mb");

        for spans in &spans_list {
            let expected: HashSet<(u32, u32)> = spans.iter().collect();
            let [mapped, empties, failed] = reader.tile_sets_for_zoom(spans.z).expect("sets");

            let mut union = HashSet::new();
            union.extend(&mapped);
            union.extend(&empties);
            union.extend(&failed);
            assert_eq!(union, expected, "I1 failed for z={}", spans.z);

            let bm = reader.rebuild_done(spans.z, spans).expect("rebuild");
            assert_eq!(
                bm.len() as usize,
                mapped.len() + empties.len(),
                "I2 bitmap len mismatch at z={}",
                spans.z
            );
        }
    }
}

#[tokio::test]
async fn scenario_a_basic_and_invariants() {
    let mock = MockServer::start(MockConfig::default()).await;
    let mut settings = Settings::default();
    settings.download.global_concurrency = 16;
    let h = TestHarness::new(settings).await;

    h.sources
        .upsert(
            &format!(
                "id = \"mock-basic\"\nname = \"MockBasic\"\nurl = \"{}\"\nzoom = [0, 14]\n",
                mock.url_template()
            ),
            &h.creds,
        )
        .await
        .expect("upsert");

    let area = test_area();
    let zooms = vec![10, 11, 12];
    let spec = TileTaskSpec {
        version: 1,
        name: "basic".to_owned(),
        source_id: "mock-basic".to_owned(),
        area: area.clone(),
        zooms: zooms.clone(),
        options: DownloadOptions::default(),
    };
    let task = h
        .mgr
        .create(
            TaskKind::Tiles,
            "basic",
            serde_json::to_string(&spec).expect("json"),
        )
        .await
        .expect("create");
    h.mgr.start(&task.id).await.expect("start");

    let detail = h.wait_until_terminal_or_paused(&task.id, 30).await;
    assert_eq!(detail.summary.state, TaskState::Completed);
    assert_eq!(detail.summary.done, detail.summary.total);
    assert_eq!(detail.summary.failed, 0);
    h.assert_invariants(&task.id, "mock-basic", &area, &zooms)
        .await;
}

#[tokio::test]
async fn scenario_b_jitter_retries_recover_all() {
    let mock = MockServer::start(MockConfig {
        rate_5xx: 0.05,
        fail_first_n_per_tile: 2,
        ..Default::default()
    })
    .await;
    let h = TestHarness::new(Settings::default()).await;
    h.sources
        .upsert(
            &format!(
                "id = \"mock-jitter\"\nname = \"MockJitter\"\nurl = \"{}\"\nzoom = [0, 14]\n",
                mock.url_template()
            ),
            &h.creds,
        )
        .await
        .expect("upsert");

    let spec = TileTaskSpec {
        version: 1,
        name: "jitter".to_owned(),
        source_id: "mock-jitter".to_owned(),
        area: test_area(),
        zooms: vec![10, 11],
        options: DownloadOptions {
            concurrency: Some(16),
            retries: 4,
            failure_rounds: 1,
            ..Default::default()
        },
    };
    let task = h
        .mgr
        .create(
            TaskKind::Tiles,
            "jitter",
            serde_json::to_string(&spec).expect("json"),
        )
        .await
        .expect("create");
    h.mgr.start(&task.id).await.expect("start");

    let detail = h.wait_until_terminal_or_paused(&task.id, 45).await;
    assert_eq!(detail.summary.state, TaskState::Completed);
    assert_eq!(detail.summary.failed, 0);
}

#[tokio::test]
async fn scenario_c_rate_limit_429_aimd() {
    let mock = MockServer::start(MockConfig {
        max_rps: Some(300),
        ..Default::default()
    })
    .await;
    let mut settings = Settings::default();
    settings.download.global_concurrency = 64;
    let h = TestHarness::new(settings).await;
    h.sources
        .upsert(
            &format!(
                "id = \"mock-ratelimit\"\nname = \"MockRateLimit\"\nurl = \"{}\"\nzoom = [0, 16]\n",
                mock.url_template()
            ),
            &h.creds,
        )
        .await
        .expect("upsert");

    let area = test_area();
    let zooms = vec![14];
    let spec = TileTaskSpec {
        version: 1,
        name: "ratelimit".to_owned(),
        source_id: "mock-ratelimit".to_owned(),
        area: area.clone(),
        zooms: zooms.clone(),
        options: DownloadOptions {
            concurrency: Some(64),
            retries: 4,
            failure_rounds: 2,
            ..Default::default()
        },
    };
    let task = h
        .mgr
        .create(
            TaskKind::Tiles,
            "ratelimit",
            serde_json::to_string(&spec).expect("json"),
        )
        .await
        .expect("create");
    h.mgr.start(&task.id).await.expect("start");

    let detail = h.wait_until_terminal_or_paused(&task.id, 60).await;
    assert_eq!(detail.summary.state, TaskState::Completed);
    assert_eq!(detail.summary.failed, 0);
    let count_429 = mock.stats.status_counts.get(&429).map_or(0, |v| *v);
    assert!(count_429 > 0, "expected 429 rate-limit hits, got 0");
    h.assert_invariants(&task.id, "mock-ratelimit", &area, &zooms)
        .await;
}

#[tokio::test]
async fn scenario_d_empty_and_placeholder_tiles() {
    let mock = MockServer::start(MockConfig {
        empty_every: Some(7),
        placeholder_every: Some(11),
        ..Default::default()
    })
    .await;
    let ph_hash = format_xxh3_hex(&xxh3_hash128(&mock.placeholder_bytes()));
    let h = TestHarness::new(Settings::default()).await;
    h.sources
        .upsert(
            &format!(
                "id = \"mock-empty\"\nname = \"MockEmpty\"\nurl = \"{}\"\n[empty]\nhashes = [\"{ph_hash}\"]\n",
                mock.url_template()
            ),
            &h.creds,
        )
        .await
        .expect("upsert");

    let area = test_area();
    let zooms = vec![10, 11];
    let spec = TileTaskSpec {
        version: 1,
        name: "empty".to_owned(),
        source_id: "mock-empty".to_owned(),
        area: area.clone(),
        zooms: zooms.clone(),
        options: DownloadOptions::default(),
    };
    let task = h
        .mgr
        .create(
            TaskKind::Tiles,
            "empty",
            serde_json::to_string(&spec).expect("json"),
        )
        .await
        .expect("create");
    h.mgr.start(&task.id).await.expect("start");

    let detail = h.wait_until_terminal_or_paused(&task.id, 30).await;
    assert_eq!(detail.summary.state, TaskState::Completed);
    assert!(detail.summary.empty > 0);
    assert_eq!(
        detail.summary.done + detail.summary.empty,
        detail.summary.total
    );
    h.assert_invariants(&task.id, "mock-empty", &area, &zooms)
        .await;
}

#[tokio::test]
async fn scenario_e_auth_guard_pauses_task() {
    let mock = MockServer::start(MockConfig {
        require_query: Some(("tk".to_owned(), "abc".to_owned())),
        ..Default::default()
    })
    .await;
    let h = TestHarness::new(Settings::default()).await;
    h.sources
        .upsert(
            &format!(
                "id = \"mock-auth\"\nname = \"MockAuth\"\nurl = \"{}\"\n",
                mock.url_template()
            ),
            &h.creds,
        )
        .await
        .expect("upsert");

    let spec = TileTaskSpec {
        version: 1,
        name: "auth".to_owned(),
        source_id: "mock-auth".to_owned(),
        area: test_area(),
        zooms: vec![11],
        options: DownloadOptions {
            concurrency: Some(8),
            retries: 0,
            failure_rounds: 0,
            ..Default::default()
        },
    };
    let task = h
        .mgr
        .create(
            TaskKind::Tiles,
            "auth",
            serde_json::to_string(&spec).expect("json"),
        )
        .await
        .expect("create");
    h.mgr.start(&task.id).await.expect("start");

    let detail = h.wait_until_terminal_or_paused(&task.id, 20).await;
    assert_eq!(detail.summary.state, TaskState::Paused);
    let has_auth_log = detail.recent_logs.iter().any(|l| l.msg.contains("鉴权"));
    assert!(has_auth_log);
}

#[tokio::test]
async fn scenario_f_pause_and_resume_no_duplicates() {
    let mock = MockServer::start(MockConfig {
        latency_ms: (15, 25),
        ..Default::default()
    })
    .await;
    let h = TestHarness::new(Settings::default()).await;
    h.sources
        .upsert(
            &format!(
                "id = \"mock-pause\"\nname = \"MockPause\"\nurl = \"{}\"\n",
                mock.url_template()
            ),
            &h.creds,
        )
        .await
        .expect("upsert");

    let area = test_area();
    let zooms = vec![12];
    let spec = TileTaskSpec {
        version: 1,
        name: "pause".to_owned(),
        source_id: "mock-pause".to_owned(),
        area: area.clone(),
        zooms: zooms.clone(),
        options: DownloadOptions {
            concurrency: Some(4),
            ..Default::default()
        },
    };
    let task = h
        .mgr
        .create(
            TaskKind::Tiles,
            "pause",
            serde_json::to_string(&spec).expect("json"),
        )
        .await
        .expect("create");
    h.mgr.start(&task.id).await.expect("start");

    tokio::time::sleep(Duration::from_millis(120)).await;
    h.mgr.pause(&task.id).await.expect("pause");
    let paused = h.wait_until_terminal_or_paused(&task.id, 15).await;
    assert_eq!(paused.summary.state, TaskState::Paused);

    h.mgr.resume(&task.id).await.expect("resume");
    let done = h.wait_until_terminal_or_paused(&task.id, 30).await;
    assert_eq!(done.summary.state, TaskState::Completed);
    h.assert_invariants(&task.id, "mock-pause", &area, &zooms)
        .await;
}

#[tokio::test]
async fn scenario_g_cancel_preserves_committed_tiles() {
    let mock = MockServer::start(MockConfig {
        latency_ms: (10, 20),
        ..Default::default()
    })
    .await;
    let h = TestHarness::new(Settings::default()).await;
    h.sources
        .upsert(
            &format!(
                "id = \"mock-cancel\"\nname = \"MockCancel\"\nurl = \"{}\"\n",
                mock.url_template()
            ),
            &h.creds,
        )
        .await
        .expect("upsert");

    let spec = TileTaskSpec {
        version: 1,
        name: "cancel".to_owned(),
        source_id: "mock-cancel".to_owned(),
        area: test_area(),
        zooms: vec![12],
        options: DownloadOptions {
            concurrency: Some(4),
            ..Default::default()
        },
    };
    let task = h
        .mgr
        .create(
            TaskKind::Tiles,
            "cancel",
            serde_json::to_string(&spec).expect("json"),
        )
        .await
        .expect("create");
    h.mgr.start(&task.id).await.expect("start");
    tokio::time::sleep(Duration::from_millis(150)).await;
    h.mgr.cancel(&task.id).await.expect("cancel");

    let canceled = h.wait_until_terminal_or_paused(&task.id, 15).await;
    assert_eq!(canceled.summary.state, TaskState::Canceled);
    assert!(canceled.summary.dataset_id.is_some());
}

#[tokio::test]
async fn scenario_i_directory_storage_custom_dir_and_jpeg_transcode() {
    let mock = MockServer::start(MockConfig::default()).await;
    let h = TestHarness::new(Settings::default()).await;
    // 图源建议并发故意设小（2），用于验证用户手动 concurrency=16 可突破图源上限
    h.sources
        .upsert(
            &format!(
                "id = \"mock-dir\"\nname = \"MockDir\"\nurl = \"{}\"\nzoom = [0, 14]\n[limits]\nconcurrency = 2\n",
                mock.url_template()
            ),
            &h.creds,
        )
        .await
        .expect("upsert");

    let custom_out = tempfile::tempdir().expect("custom out dir");
    let area = test_area();
    let zooms = vec![10, 11];
    let spec = TileTaskSpec {
        version: 1,
        name: "目录转码测试".to_owned(),
        source_id: "mock-dir".to_owned(),
        area: area.clone(),
        zooms: zooms.clone(),
        options: DownloadOptions {
            concurrency: Some(16),
            storage: TileStorageMode::Directory,
            output_dir: Some(custom_out.path().to_string_lossy().into_owned()),
            output_format: TileOutputFormat::Jpeg,
            jpeg_quality: 80,
            ..Default::default()
        },
    };

    let task = h
        .mgr
        .create(
            TaskKind::Tiles,
            "目录转码测试",
            serde_json::to_string(&spec).expect("json"),
        )
        .await
        .expect("create");
    h.mgr.start(&task.id).await.expect("start");

    let detail = h.wait_until_terminal_or_paused(&task.id, 30).await;
    assert_eq!(detail.summary.state, TaskState::Completed);
    assert_eq!(detail.summary.failed, 0);

    let ds_id = detail.summary.dataset_id.expect("dataset id");
    let ds = get_dataset(&h.catalog, &ds_id).await.expect("get dataset");
    let out_dir = PathBuf::from(&ds.path);
    assert!(out_dir.starts_with(custom_out.path()));
    assert!(out_dir.is_dir());
    assert!(out_dir.join("metadata.json").is_file());
    assert_eq!(ds.format.as_deref(), Some("jpg"));
    assert!(ds.bytes > 0);

    let src = h.sources.get("mock-dir").expect("src");
    let spans =
        cover_area_zooms(&area, TileMatrixSet::get(src.tms), src.datum, &zooms).expect("cover");
    let mut checked = 0u64;
    for sp in &spans {
        for (x, y) in sp.iter() {
            let p = out_dir
                .join(sp.z.to_string())
                .join(x.to_string())
                .join(format!("{y}.jpg"));
            assert!(p.is_file(), "missing tile file {}", p.display());
            let data = std::fs::read(&p).expect("read tile");
            assert_eq!(sniff(&data), Some(ImgFmt::Jpeg));
            checked += 1;
        }
    }
    assert_eq!(checked, detail.summary.done);
}

#[tokio::test]
async fn scenario_j_directory_pause_resume_completes_all() {
    let mock = MockServer::start(MockConfig {
        latency_ms: (15, 25),
        ..Default::default()
    })
    .await;
    let h = TestHarness::new(Settings::default()).await;
    h.sources
        .upsert(
            &format!(
                "id = \"mock-dir-pause\"\nname = \"MockDirPause\"\nurl = \"{}\"\n",
                mock.url_template()
            ),
            &h.creds,
        )
        .await
        .expect("upsert");

    let area = test_area();
    let zooms = vec![12];
    let spec = TileTaskSpec {
        version: 1,
        name: "目录断点续传".to_owned(),
        source_id: "mock-dir-pause".to_owned(),
        area: area.clone(),
        zooms: zooms.clone(),
        options: DownloadOptions {
            concurrency: Some(2),
            storage: TileStorageMode::Directory,
            output_format: TileOutputFormat::Png,
            ..Default::default()
        },
    };
    let task = h
        .mgr
        .create(
            TaskKind::Tiles,
            "目录断点续传",
            serde_json::to_string(&spec).expect("json"),
        )
        .await
        .expect("create");
    h.mgr.start(&task.id).await.expect("start");
    tokio::time::sleep(Duration::from_millis(80)).await;
    h.mgr.pause(&task.id).await.expect("pause");
    let paused = h.wait_until_terminal_or_paused(&task.id, 15).await;
    assert_eq!(paused.summary.state, TaskState::Paused);

    h.mgr.resume(&task.id).await.expect("resume");
    let done = h.wait_until_terminal_or_paused(&task.id, 30).await;
    assert_eq!(done.summary.state, TaskState::Completed);
    assert_eq!(done.summary.failed, 0);

    let ds_id = done.summary.dataset_id.expect("dataset id");
    let ds = get_dataset(&h.catalog, &ds_id).await.expect("dataset");
    let out_dir = PathBuf::from(&ds.path);
    let src = h.sources.get("mock-dir-pause").expect("src");
    let spans =
        cover_area_zooms(&area, TileMatrixSet::get(src.tms), src.datum, &zooms).expect("cover");
    for sp in &spans {
        for (x, y) in sp.iter() {
            let p = out_dir
                .join(sp.z.to_string())
                .join(x.to_string())
                .join(format!("{y}.png"));
            assert!(p.is_file(), "missing resumed tile {}", p.display());
        }
    }
}

#[tokio::test]
async fn scenario_k_non_image_challenge_pauses_immediately() {
    let mock = MockServer::start(MockConfig {
        challenge_html: true,
        ..Default::default()
    })
    .await;
    let h = TestHarness::new(Settings::default()).await;
    h.sources
        .upsert(
            &format!(
                "id = \"mock-challenge\"\nname = \"MockChallenge\"\nurl = \"{}\"\n",
                mock.url_template()
            ),
            &h.creds,
        )
        .await
        .expect("upsert");

    let spec = TileTaskSpec {
        version: 1,
        name: "challenge-guard".to_owned(),
        source_id: "mock-challenge".to_owned(),
        area: test_area(),
        zooms: vec![12],
        options: DownloadOptions {
            concurrency: Some(8),
            ..Default::default()
        },
    };
    let task = h
        .mgr
        .create(
            TaskKind::Tiles,
            "challenge-guard",
            serde_json::to_string(&spec).expect("json"),
        )
        .await
        .expect("create");
    h.mgr.start(&task.id).await.expect("start");

    let detail = h.wait_until_terminal_or_paused(&task.id, 15).await;
    assert_eq!(detail.summary.state, TaskState::Paused);
    assert!(
        detail
            .recent_logs
            .iter()
            .any(|l| l.msg.contains("验证码") || l.msg.contains("风控")),
        "expected anti-ban challenge pause log, got: {:?}",
        detail.recent_logs
    );
}
