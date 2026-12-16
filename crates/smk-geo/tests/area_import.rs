use smk_core::Datum;
use smk_geo::GeoError;
use smk_geo::area::{import, validate};
use smk_geo::types::{AreaSpec, MultiPolygonDto};
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/areas")
        .join(name)
}

#[test]
fn import_simple_geojson() {
    let areas = import(&fixture_path("simple.geojson")).expect("import simple.geojson");
    assert_eq!(areas.len(), 1);
    let rep = validate(&areas[0]).expect("validate");
    assert!(rep.ok);
    assert_eq!(rep.vertex_count, 5);
}

#[test]
fn import_multi_with_hole_geojson() {
    let areas = import(&fixture_path("multi_with_hole.geojson")).expect("import");
    assert_eq!(areas.len(), 1);
    assert_eq!(areas[0].label.as_deref(), Some("带孔洞的多边形"));
    assert_eq!(areas[0].geometry.polygons[0].len(), 2);
}

#[test]
fn import_fc_mixed_skips_point_and_line() {
    let areas = import(&fixture_path("fc_mixed.geojson")).expect("import");
    assert_eq!(areas.len(), 1);
    assert_eq!(areas[0].label.as_deref(), Some("有效面"));
}

#[test]
fn import_sample_kml() {
    let areas = import(&fixture_path("sample.kml")).expect("import kml");
    assert_eq!(areas.len(), 1);
    assert_eq!(areas[0].label.as_deref(), Some("KML测试区"));
    assert_eq!(areas[0].geometry.polygons[0].len(), 2);
}

#[test]
fn import_generated_shapefile_and_zip() {
    let dir = tempfile::tempdir().expect("tempdir");
    let shp_path = dir.path().join("region.shp");

    let poly = shapefile::Polygon::with_rings(vec![shapefile::PolygonRing::Outer(vec![
        shapefile::Point::new(116.3, 39.8),
        shapefile::Point::new(116.5, 39.8),
        shapefile::Point::new(116.5, 40.0),
        shapefile::Point::new(116.3, 40.0),
        shapefile::Point::new(116.3, 39.8),
    ])]);

    let table_builder = shapefile::dbase::TableWriterBuilder::new()
        .add_character_field("name".try_into().expect("field name"), 32);
    let mut writer = shapefile::Writer::from_path(&shp_path, table_builder).expect("shp writer");
    let mut record = shapefile::dbase::Record::default();
    record.insert(
        "name".to_owned(),
        shapefile::dbase::FieldValue::Character(Some("生成测试区".to_owned())),
    );
    writer
        .write_shape_and_record(&poly, &record)
        .expect("write shp");
    drop(writer);

    let areas = import(&shp_path).expect("import shp");
    assert_eq!(areas.len(), 1);
    assert_eq!(areas[0].label.as_deref(), Some("生成测试区"));

    // 写入投影坐标系 .prj 应报 Unsupported
    let prj_path = dir.path().join("region.prj");
    fs::write(
        &prj_path,
        "PROJCS[\"WGS_1984_Web_Mercator\",GEOGCS[\"GCS_WGS_1984\"]]",
    )
    .expect("write prj");
    assert!(matches!(import(&shp_path), Err(GeoError::Unsupported(_))));

    // 改为地理坐标系并打成 zip
    fs::write(&prj_path, "GEOGCS[\"GCS_WGS_1984\"]").expect("write wgs84 prj");
    let zip_path = dir.path().join("region.zip");
    let zip_file = File::create(&zip_path).expect("create zip");
    let mut zw = zip::ZipWriter::new(zip_file);
    let opts = zip::write::SimpleFileOptions::default();
    for ext in ["shp", "shx", "dbf", "prj"] {
        let p = dir.path().join(format!("region.{ext}"));
        zw.start_file(format!("region.{ext}"), opts).expect("start");
        zw.write_all(&fs::read(p).expect("read part"))
            .expect("write part");
    }
    zw.finish().expect("finish zip");

    let zip_areas = import(&zip_path).expect("import zip");
    assert_eq!(zip_areas.len(), 1);
}

#[test]
fn validate_rejects_antimeridian_and_warns_on_large_buffer() {
    let area = AreaSpec {
        geometry: MultiPolygonDto {
            polygons: vec![vec![vec![
                [-170.0, 10.0],
                [170.0, 10.0],
                [170.0, 20.0],
                [-170.0, 20.0],
                [-170.0, 10.0],
            ]]],
        },
        datum: Datum::Wgs84,
        buffer_tiles: 0,
        label: None,
    };
    assert!(matches!(validate(&area), Err(GeoError::GeometryInvalid(_))));

    let area_buf = AreaSpec {
        geometry: MultiPolygonDto {
            polygons: vec![vec![vec![
                [116.3, 39.8],
                [116.5, 39.8],
                [116.5, 40.0],
                [116.3, 40.0],
            ]]],
        },
        datum: Datum::Wgs84,
        buffer_tiles: 12,
        label: None,
    };
    let rep = validate(&area_buf).expect("validate");
    assert_eq!(rep.warnings.len(), 1);
}

#[test]
fn validate_and_cover_global_two_hemisphere_area() {
    let global = AreaSpec {
        geometry: MultiPolygonDto {
            polygons: vec![
                vec![vec![
                    [-180.0, -85.0511],
                    [0.0, -85.0511],
                    [0.0, 85.0511],
                    [-180.0, 85.0511],
                    [-180.0, -85.0511],
                ]],
                vec![vec![
                    [0.0, -85.0511],
                    [180.0, -85.0511],
                    [180.0, 85.0511],
                    [0.0, 85.0511],
                    [0.0, -85.0511],
                ]],
            ],
        },
        datum: Datum::Wgs84,
        buffer_tiles: 0,
        label: Some("全球范围".to_owned()),
    };

    let rep = validate(&global).expect("global area should validate");
    assert!(rep.ok);
    assert!((rep.bbox_wgs84[0] - (-180.0)).abs() < 1e-6);
    assert!((rep.bbox_wgs84[2] - 180.0).abs() < 1e-6);

    for (z, expected) in [(0_u8, 1_u64), (1, 4), (2, 16)] {
        let spans = smk_geo::cover::cover_area(
            &global,
            smk_geo::TileMatrixSet::get(smk_geo::TmsId::WebMercatorQuad),
            Datum::Wgs84,
            z,
        )
        .expect("cover global");
        assert_eq!(spans.count, expected, "z={z}");
    }
}

#[test]
fn validate_and_cover_global_single_rectangle_area() {
    let global = AreaSpec {
        geometry: MultiPolygonDto {
            polygons: vec![vec![vec![
                [-180.0, -85.0511],
                [0.0, -85.0511],
                [180.0, -85.0511],
                [180.0, 85.0511],
                [0.0, 85.0511],
                [-180.0, 85.0511],
                [-180.0, -85.0511],
            ]]],
        },
        datum: Datum::Wgs84,
        buffer_tiles: 0,
        label: Some("全球范围".to_owned()),
    };

    let rep = validate(&global).expect("single-rectangle global area should validate");
    assert!(rep.ok);
    assert!((rep.bbox_wgs84[0] - (-180.0)).abs() < 1e-6);
    assert!((rep.bbox_wgs84[2] - 180.0).abs() < 1e-6);

    for (z, expected) in [(0_u8, 1_u64), (1, 4), (2, 16), (3, 64), (4, 256)] {
        let spans = smk_geo::cover::cover_area(
            &global,
            smk_geo::TileMatrixSet::get(smk_geo::TmsId::WebMercatorQuad),
            Datum::Wgs84,
            z,
        )
        .expect("cover single-rectangle global");
        assert_eq!(spans.count, expected, "z={z}");
    }
}
