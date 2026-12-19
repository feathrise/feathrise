//! 将场景夹具送入真实浮点操作并通过边界文档回读。这里不计算任何拓扑。
use super::*;
use super::super::{mesh_geometry::{WorldMesh, boundary_record}, native_source::NativeSource,
    selection::MeshSelection, types::{MeshDraft, MeshElementKind}};
use bevy::prelude::*;
use feathrise_scene_content::ScenePlacementRecord;
use std::sync::Arc;

pub(in super::super) struct ResultMesh {
    pub record: ScenePlacementRecord,
    pub selected: MeshSelection,
}

pub(super) fn run(record: &ScenePlacementRecord, world: Option<Mat4>, kind: MeshElementKind, selected: &MeshSelection,
    operation: impl FnOnce(&NativeSource, &WorldMesh, &MeshSelection) -> Result<Option<native::NativeSubdivision>, String>)
    -> Result<ResultMesh, String> {
    let (mut source, mut mesh) = NativeSource::from_boundary(record)?;
    if let Some(world) = world {
        source.world = world;
        mesh = Arc::new(source.preview_mesh(None, &Default::default())?);
    }
    let mut ids = selected.clone();
    if kind == MeshElementKind::Edge {
        // 夹具边号来自 SDK 的边表，工作网格的编号取决于实际面角顺序。
        let geometry = record.asset_target.editable_geometry().unwrap();
        let edges = mesh.edges().iter().enumerate().map(|(i, &edge)| (edge, i)).collect::<std::collections::HashMap<_,_>>();
        ids = selected.iter().map(|i| geometry.edges().get(i).and_then(|&[a,b]| edges.get(&mesh::edge(a, b))).copied().ok_or("过期边"))
            .collect::<Result<_, _>>()?;
    }
    let Some(output) = operation(&source, &mesh, &ids)? else {
        return Ok(ResultMesh { record: record.clone(), selected: selected.clone() });
    };
    let change = source.topology_change(output.primitives)?;
    let draft = MeshDraft::new(Arc::new(source), Some(change));
    let record = boundary_record(record, &draft, &output.mesh)?;
    Ok(ResultMesh { record, selected: output.selected })
}

impl mesh::MeshWork {
    pub(super) fn from_record(record: &ScenePlacementRecord) -> Result<Self, String> {
        Self::from_record_in(record, None)
    }
    pub(super) fn from_record_in(record: &ScenePlacementRecord, world: Option<Mat4>) -> Result<Self, String> {
        let (source, mesh) = NativeSource::from_boundary(record)?;
        let mut work = native::source_work(&source.primitives, &mesh, None, &Default::default())?;
        for p in &mut work.points { *p = world.unwrap_or(source.world).as_dmat4().transform_point3(*p); }
        work.edges = record.asset_target.editable_geometry().unwrap().edges().to_vec();
        Ok(work)
    }
}

pub(in super::super) fn subdivide_record_with_options(record: &ScenePlacementRecord, kind: MeshElementKind,
    selected: &MeshSelection, options: SubdivisionOptions) -> Result<ResultMesh, String> {
    run(record, None, kind, selected, |s, m, ids| {
        if ids.is_empty() { return Ok(None); }
        subdivide_native(&s.primitives, m, s.world, kind, ids, options, None, &Default::default()).map(Some)
    })
}

pub(super) fn subdivide_record(record: &ScenePlacementRecord, kind: MeshElementKind,
    selected: &MeshSelection) -> Result<ScenePlacementRecord, String> {
    Ok(subdivide_record_with_options(record, kind, selected, SubdivisionOptions::default())?.record)
}

pub(super) fn loop_cut_record_in(record: &ScenePlacementRecord, kind: MeshElementKind,
    selected: &MeshSelection, amount: f32, world: Option<Mat4>) -> Result<(ScenePlacementRecord, MeshSelection), String> {
    let output = run(record, world, kind, selected, |s, m, ids| {
        let Some(mut result) = loop_cut_native(&s.primitives, m, s.world, kind, ids, amount, None, &Default::default())? else { return Ok(None); };
        result.selected = result.mesh.selected_vertices(kind, &result.selected);
        Ok(Some(result))
    })?;
    Ok((output.record, output.selected))
}

pub(super) fn inset_record(record: &ScenePlacementRecord, kind: MeshElementKind,
    selected: &MeshSelection, amount: f32) -> Result<ScenePlacementRecord, String> {
    run(record, None, kind, selected, |s, m, ids|
        inset_native(&s.primitives, m, s.world, kind, ids, amount, None, &Default::default())).map(|out| out.record)
}

pub(super) fn bevel_record(record: &ScenePlacementRecord, kind: MeshElementKind,
    selected: &MeshSelection, amount: f32) -> Result<ScenePlacementRecord, String> {
    run(record, None, kind, selected, |s, m, ids|
        bevel_native(&s.primitives, m, s.world, kind, ids, amount, None, &Default::default())).map(|out| out.record)
}

pub(super) fn loop_cut_record(record: &ScenePlacementRecord, kind: MeshElementKind,
    selected: &MeshSelection, amount: f32) -> Result<ScenePlacementRecord, String> {
    run(record, None, kind, selected, |s, m, ids|
        loop_cut_native(&s.primitives, m, s.world, kind, ids, amount, None, &Default::default())).map(|out| out.record)
}

pub(super) fn extrude_record(record: &ScenePlacementRecord, selected: &MeshSelection, amount: f32, world: Option<Mat4>)
    -> Result<ScenePlacementRecord, String> {
    run(record, world, MeshElementKind::Face, selected, |s, m, ids|
        extrude_native(&s.primitives, m, s.world, ids, amount, None, &Default::default())).map(|out| out.record)
}

pub(super) fn knife_record(record: &ScenePlacementRecord, point: Vec3, normal: Vec3) -> Result<ScenePlacementRecord, String> {
    run(record, None, MeshElementKind::Face, &MeshSelection::default(), |s, m, _|
        knife_native(&s.primitives, m, s.world, point, normal, None, &Default::default())).map(|out| out.record)
}
