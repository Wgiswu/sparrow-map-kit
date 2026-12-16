use criterion::{Criterion, criterion_group, criterion_main};
use smk_core::Datum;
use smk_geo::types::{AreaSpec, MultiPolygonDto};
use smk_geo::{TileMatrixSet, TmsId, cover_area};
use std::hint::black_box;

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
        label: Some("bench-10k".to_owned()),
    }
}

fn bench_cover(c: &mut Criterion) {
    let area = noisy_circle_area(10_000);
    let tms = TileMatrixSet::get(TmsId::WebMercatorQuad);
    c.bench_function("cover_10k_z18", |b| {
        b.iter(|| cover_area(black_box(&area), black_box(tms), Datum::Wgs84, 18).expect("cover"));
    });
}

criterion_group!(benches, bench_cover);
criterion_main!(benches);
