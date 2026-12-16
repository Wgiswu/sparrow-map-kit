use assert_cmd::Command;
use smk_testkit::{MockConfig, MockServer};
use std::path::PathBuf;

fn fixture_area() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/areas/simple.geojson")
}

#[test]
fn cli_area_info_and_cover_and_bench_cover() {
    let area = fixture_area();

    let out = Command::cargo_bin("smk")
        .expect("bin")
        .args(["area", "info"])
        .arg(&area)
        .output()
        .expect("run area info");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("vertices=5"));

    let out = Command::cargo_bin("smk")
        .expect("bin")
        .args(["tiles", "cover", "--area"])
        .arg(&area)
        .args(["--zoom", "10-12"])
        .output()
        .expect("run tiles cover");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("total:"));

    let out = Command::cargo_bin("smk")
        .expect("bin")
        .args(["bench", "cover", "--vertices", "1000", "--zoom", "12"])
        .output()
        .expect("run bench cover");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("elapsed_ms="));
}

#[tokio::test]
async fn cli_download_with_mock_in_temp_workspace() {
    let ws = tempfile::tempdir().expect("tempdir");
    let mock = MockServer::start(MockConfig::default()).await;

    // 通过 Catalog 插入一个自定义 Mock 图源
    let cat = smk_store::Catalog::open(&ws.path().join("catalog.sqlite")).expect("catalog");
    let reg = smk_tiles::SourceRegistry::load(cat).await.expect("reg");
    let creds = smk_tiles::CredStore::in_memory();
    reg.upsert(
        &format!(
            "id = \"cli-mock\"\nname = \"CliMock\"\nurl = \"{}\"\n",
            mock.url_template()
        ),
        &creds,
    )
    .await
    .expect("upsert");
    drop(reg);

    let area = fixture_area();
    let ws_str = ws.path().to_string_lossy().into_owned();
    let area_str = area.to_string_lossy().into_owned();

    let output = tokio::task::spawn_blocking(move || {
        Command::cargo_bin("smk")
            .expect("bin")
            .args([
                "--workspace",
                &ws_str,
                "tiles",
                "download",
                "--source",
                "cli-mock",
                "--area",
                &area_str,
                "--zoom",
                "10-11",
                "--name",
                "cli-smoke",
            ])
            .output()
            .expect("run download")
    })
    .await
    .expect("join");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("完成：done="));
}

#[tokio::test]
async fn scenario_h_kill_restart_resume_invariants() {
    let ws = tempfile::tempdir().expect("tempdir");
    let mock = MockServer::start(MockConfig {
        latency_ms: (20, 35),
        ..Default::default()
    })
    .await;

    let cat = smk_store::Catalog::open(&ws.path().join("catalog.sqlite")).expect("catalog");
    let reg = smk_tiles::SourceRegistry::load(cat.clone())
        .await
        .expect("reg");
    let creds = smk_tiles::CredStore::in_memory();
    reg.upsert(
        &format!(
            "id = \"cli-kill\"\nname = \"CliKill\"\nurl = \"{}\"\nzoom = [0, 16]\n",
            mock.url_template()
        ),
        &creds,
    )
    .await
    .expect("upsert");
    drop(reg);

    // 写入约 0.5°×0.5° 区域，z14 约 600+ 瓦片，配合延迟确保可中途强杀
    let area_path = ws.path().join("kill_area.geojson");
    std::fs::write(
        &area_path,
        r#"{"type":"Polygon","coordinates":[[[116.2,39.7],[116.7,39.7],[116.7,40.2],[116.2,40.2],[116.2,39.7]]]}"#,
    )
    .expect("write area");

    let ws_str = ws.path().to_string_lossy().into_owned();
    let area_str = area_path.to_string_lossy().into_owned();
    let bin = env!("CARGO_BIN_EXE_smk");

    let mut child = std::process::Command::new(bin)
        .args([
            "--workspace",
            &ws_str,
            "tiles",
            "download",
            "--source",
            "cli-kill",
            "--area",
            &area_str,
            "--zoom",
            "14",
            "--concurrency",
            "4",
            "--name",
            "kill-resume",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn smk");

    // 轮询直到任务进入 running 且 Mock 已有 >= 80 次请求并留足批写落盘时间后强杀
    let mut task_id = None;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        let reqs = mock
            .stats
            .total_requests
            .load(std::sync::atomic::Ordering::Relaxed);
        if let Ok(Some((tid, state))) = cat
            .read(|conn| {
                let mut stmt = conn.prepare("SELECT id, state FROM tasks LIMIT 1")?;
                let mut rows = stmt.query([])?;
                if let Some(r) = rows.next()? {
                    Ok(Some((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                } else {
                    Ok(None)
                }
            })
            .await
        {
            task_id = Some(tid);
            if state == "running" && reqs >= 80 {
                // 等待批写线程至少完成一次落盘（200ms 刷新周期）
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    let task_id = task_id.expect("task created before kill");
    child.kill().expect("kill child");
    let _ = child.wait();

    let reqs_before_resume = mock
        .stats
        .total_requests
        .load(std::sync::atomic::Ordering::Relaxed);

    // 新进程启动 `smk tasks resume`：内部先 recover() 将孤儿 Running 转为 Paused，再恢复下载
    let ws_str_c = ws_str.clone();
    let tid_c = task_id.clone();
    let out = tokio::task::spawn_blocking(move || {
        Command::cargo_bin("smk")
            .expect("bin")
            .args(["--workspace", &ws_str_c, "tasks", "resume", &tid_c])
            .output()
            .expect("run resume")
    })
    .await
    .expect("join");

    assert!(
        out.status.success(),
        "resume failed stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("完成：done="), "stdout={stdout}");

    // 校验 I1 & I2 & I3：所有期望瓦片全部就位且总请求次数未全量重下
    let tid_q = task_id.clone();
    let (state_str, failed_cnt, ds_id) = cat
        .read(move |conn| {
            conn.query_row(
                "SELECT state, failed, dataset_id FROM tasks WHERE id = ?1",
                [&tid_q],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .map_err(Into::into)
        })
        .await
        .expect("task");
    assert_eq!(state_str, "completed");
    assert_eq!(failed_cnt, 0);
    let ds_id = ds_id.expect("dataset_id");
    let ds = smk_tiles::get_dataset(&cat, &ds_id).await.expect("dataset");

    let area_dto = smk_geo::area::import(&area_path).expect("import").remove(0);
    let spans = smk_geo::cover_area_zooms(
        &area_dto,
        smk_geo::TileMatrixSet::get(smk_geo::TmsId::WebMercatorQuad),
        smk_core::Datum::Wgs84,
        &[14],
    )
    .expect("cover");
    let expected: std::collections::HashSet<(u32, u32)> = spans[0].iter().collect();

    let reader = smk_store::open_mbtiles_reader(
        std::path::Path::new(&ds.path),
        smk_store::MbtilesMode::ReadOnly,
    )
    .expect("open mbtiles");
    let [mapped, empties, failed] = reader.tile_sets_for_zoom(14).expect("sets");
    assert!(empties.is_empty());
    assert!(failed.is_empty());
    assert_eq!(mapped, expected, "I1 mismatch after kill-resume");

    let bm = reader.rebuild_done(14, &spans[0]).expect("rebuild_done");
    assert_eq!(bm.len() as usize, expected.len(), "I2 bitmap mismatch");

    let total_reqs = mock
        .stats
        .total_requests
        .load(std::sync::atomic::Ordering::Relaxed);
    let expected_cnt = expected.len() as u64;
    assert!(
        reqs_before_resume >= 80
            && total_reqs < reqs_before_resume + expected_cnt - 40
            && total_reqs <= expected_cnt + 64,
        "I3 duplicated work: reqs_before={reqs_before_resume}, total_reqs={total_reqs}, expected={expected_cnt}"
    );
}
