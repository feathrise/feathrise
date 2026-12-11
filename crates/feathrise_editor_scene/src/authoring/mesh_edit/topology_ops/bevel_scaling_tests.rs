//! 独占开发构建测量：多个不共端点的凸边使用相同网格，以便比较 K 对耗时的影响。

use super::*;
use std::{collections::hash_map::DefaultHasher, hash::{Hash, Hasher}, time::Instant};

fn fixture(cubes: usize) -> (MeshWork, Vec<usize>) {
    let mut points = Vec::with_capacity(cubes * 8);
    let mut faces = Vec::with_capacity(cubes * 12);
    let mut unique = BTreeSet::new();
    for cube in 0..cubes {
        let base = points.len();
        for corner in 0..8 {
            points.push(DVec3::new(
                (if corner & 1 == 0 { -1.0 } else { 1.0 }) + cube as f64 * 4.0,
                if corner & 2 == 0 { -1.0 } else { 1.0 },
                if corner & 4 == 0 { -1.0 } else { 1.0 },
            ));
        }
        for triangle in feathrise_scene_content::EDITABLE_CUBOID_TRIANGLES {
            let [a, b, c] = triangle.map(|vertex| base + vertex);
            for [first, second] in [[a, b], [b, c], [c, a]] { unique.insert(edge(first, second)); }
            faces.push(vec![a, b, c]);
        }
    }
    let edges = unique.into_iter().collect::<Vec<_>>();
    let candidates = edges.iter().enumerate().filter_map(|(index, &[a, b])|
        (a % 8 == 0 && b == a + 1).then_some(index)).collect();
    (MeshWork { points, faces, edges, quantized: false }, candidates)
}

fn duplicate(source: &MeshWork) -> MeshWork {
    MeshWork { points: source.points.clone(), faces: source.faces.clone(),
        edges: source.edges.clone(), quantized: source.quantized }
}

fn signature(work: &MeshWork) -> u64 {
    let mut hasher = DefaultHasher::new();
    for point in &work.points { point.to_array().map(f64::to_bits).hash(&mut hasher); }
    for face in &work.faces { face.hash(&mut hasher); }
    hasher.finish()
}

#[test]
#[ignore = "独占开发构建测量，按需单独运行"]
fn bevel_scaling_baseline_for_disjoint_edges() {
    const CUBES: usize = 4096;
    let (source, candidates) = fixture(CUBES);
    assert_eq!(candidates.len(), CUBES);
    for selected_count in [1, 8, 64] {
        let selected = candidates.iter().copied().take(selected_count).collect::<MeshSelection>();
        let mut times = Vec::new();
        let mut expected = None;
        for attempt in 0..4 {
            // 复制和结果核验都在计时外；只测原有公共倒角算法。
            let input = duplicate(&source);
            let started = Instant::now();
            let result = bevel_work(input, MeshElementKind::Edge, &selected, 0.1, false).unwrap();
            let elapsed = started.elapsed();
            assert_eq!(result.faces.len(), source.faces.len() + selected_count);
            assert!(result.points.len() > source.points.len());
            let checksum = signature(&result);
            if let Some(previous) = expected { assert_eq!(checksum, previous); }
            else { expected = Some(checksum); }
            if attempt != 0 { times.push(elapsed.as_secs_f64() * 1000.0); }
        }
        times.sort_by(f64::total_cmp);
        eprintln!("bevel_baseline cubes={CUBES} faces={} selected={selected_count} median_ms={:.3} samples_ms={times:?} signature={:016x}",
            source.faces.len(), times[times.len() / 2], expected.unwrap());
    }
}
