//! 每次标记请求在同一网格快照上完成边界、去重和遮挡检测。
use feathrise_editor_mesh_model::{check_cancel, geometry::WorldMesh, MeshElementKind,
    overlay::{MarkerRequest, Markers}, selection::MeshSelection};
use std::{collections::HashMap, sync::atomic::AtomicBool};

pub(super) fn build(request: &MarkerRequest, cancel: &AtomicBool) -> Result<Markers, String> {
    let mesh = request.mesh.upgrade().ok_or("标记网格已换代")?;
    let selected = request.selected.upgrade().ok_or("标记选区已换代")?;
    let mut markers = Markers::default();
    let visible = |point| mesh.visible_checked(*request.camera, point, Some(cancel));
    overlay_edges(&mesh, request.kind, request.hover, &selected, cancel, |[a, b], chosen, hover| {
        if visible((mesh.vertices[a] + mesh.vertices[b]) * 0.5) {
            markers.edges.push(([a, b], chosen, hover));
        }
    })?;
    if request.kind == MeshElementKind::Vertex {
        for i in overlay_indices(mesh.vertices.len(), 512, request.hover, &selected, true) {
            check_cancel(cancel)?;
            if visible(mesh.vertices[i]) { markers.points.push(i); }
        }
    }
    check_cancel(cancel)?;
    Ok(markers)
}

/// 密集网格的等距抽样可能漏掉一个面的所有边。优先补齐悬停面和小选区的真实多边形边界，
/// 沿用边模式的补画预算，按无向端点去重，不在每帧扫描整张网格或整个大选区。
fn overlay_edges(
    mesh: &WorldMesh, kind: MeshElementKind, hover: Option<usize>, selected: &MeshSelection,
    cancel: &AtomicBool, mut draw: impl FnMut([usize; 2], bool, bool),
) -> Result<(), String> {
    const BUDGET: usize = 1024;
    let mut extra = HashMap::<[usize; 2], bool>::new();
    let edges = mesh.edges();
    if kind == MeshElementKind::Face && edges.len() > BUDGET {
        for id in hover.into_iter().chain(selected.iter().take(BUDGET)) {
            check_cancel(cancel)?;
            let Some(face) = mesh.faces().get(id) else { continue; };
            let ring = face.indices();
            if extra.len() + ring.len() > BUDGET { break; }
            let chosen = selected.contains(id);
            for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                *extra.entry([a.min(b) as usize, a.max(b) as usize]).or_default() |= chosen;
            }
        }
    }
    let edge_hover = hover.filter(|_| kind == MeshElementKind::Edge);
    for index in overlay_indices(edges.len(), BUDGET, edge_hover, selected, kind == MeshElementKind::Edge) {
        check_cancel(cancel)?;
        let edge = edges[index];
        // 抽中的边按所有邻面决定颜色，补画时跳过，避免深度测试吞掉重叠高亮。
        if !extra.is_empty() { extra.remove(&edge); }
        let mut chosen = kind == MeshElementKind::Edge && selected.contains(index);
        let mut hovered = edge_hover == Some(index);
        if kind == MeshElementKind::Face && (!selected.is_empty() || hover.is_some()) {
            for face in mesh.edge_faces(index) {
                check_cancel(cancel)?;
                chosen |= selected.contains(face);
                hovered |= hover == Some(face);
                if chosen && (hovered || hover.is_none()) { break; }
            }
        }
        draw(edge, chosen, hovered);
    }
    for (edge, chosen) in extra {
        check_cancel(cancel)?;
        draw(edge, chosen, !chosen);
    }
    Ok(())
}

/// 抽样时手动选中的小选区与悬停元素仍绘制，确保密集拓扑可逐点、逐边继续编辑。
fn overlay_indices(
    count: usize,
    budget: usize,
    hover: Option<usize>,
    selected: &MeshSelection,
    add_selected: bool,
) -> impl Iterator<Item = usize> + '_ {
    let stride = count.div_ceil(budget).max(1);
    let add_selected = add_selected && stride > 1 && selected.len() <= budget;
    (0..count).step_by(stride)
        .chain(selected.iter().take(if add_selected { budget } else { 0 })
            .filter(move |&index| index < count && index % stride != 0))
        .chain(hover.filter(move |&index| index < count && index % stride != 0
            && !(add_selected && selected.contains(index))))
}

#[test]
fn dense_mesh_keeps_picked_face_boundaries_and_draws_shared_edges_once() {
    use bevy::prelude::{Dir3, Mat4, Ray3d, Vec3};
    // 第四个三角的边号为 9、10、11，步长为 4 时无一落在抽样上。另加一个反向共边邻面。
    let mut points: Vec<_> = (0..1025).flat_map(|i| {
        let p = Vec3::new(2. * (i % 33) as f32, 2. * (i / 33) as f32, 0.);
        [p, p + Vec3::X, p + Vec3::Y]
    }).collect();
    let mut indices: Vec<_> = (0..points.len() as u32).collect();
    indices.extend([10, 9, points.len() as u32]);
    points.push(Vec3::new(6., -1., 0.));
    let mesh = feathrise_editor_mesh_model::geometry::native_world_mesh(&[(points, indices)], Mat4::IDENTITY).unwrap();
    let (face, _) = mesh.nearest_face(Ray3d::new(Vec3::new(6.25, 0.25, 2.), Dir3::NEG_Z)).unwrap();
    assert_eq!(face, 3);
    let draw = |selected, hover| {
        let mut output = HashMap::new();
        overlay_edges(&mesh, MeshElementKind::Face, hover, &selected, &AtomicBool::new(false), |edge, chosen, hovered| {
            assert!(output.insert(edge, (chosen, hovered)).is_none(), "重复绘制 {edge:?}");
        }).unwrap();
        output
    };
    let hovered = draw(MeshSelection::default(), Some(face));
    let adjacent = draw(MeshSelection::single(face), Some(1025));
    for edge in [[9, 10], [10, 11], [9, 11]] {
        assert_eq!(hovered[&edge], (false, true));
        assert!(adjacent[&edge].0);
    }
    assert_eq!(adjacent.values().filter(|&&(s, h)| s || h).count(), 5);
    assert!(draw(MeshSelection::all(mesh.faces().len()), Some(1025)).len() <= 2 * 1024);
}
