//! 以不可变草稿执行点选和画笔。每批返回完整结果与对应预览网格。

use super::{
    asset::Document,
    influences::edit,
    posed::deform,
    spatial::{Occlusion, Points},
};
use crate::files::active;
use bevy::prelude::*;
use feathrise_editor_core::view_projection::ViewProjection;
use feathrise_editor_glb_model::weights::{
    Brush, EditRequest, Operation, Prepared, Selection, Tool, VertexWeights,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::AtomicBool},
};

fn visible(
    occlusion: &Occlusion,
    extent: f32,
    view: ViewProjection,
    screen: Vec2,
    world: Vec3,
    cancel: &AtomicBool,
) -> Result<bool, String> {
    match view.ray(screen) {
        Some(ray) => occlusion.visible_cancellable(ray, world, (extent * 0.0002).max(0.00003), cancel),
        None => Ok(false),
    }
}

fn select(
    points: &Points,
    occlusion: Option<&Occlusion>,
    extent: f32,
    query: Selection,
    cancel: &AtomicBool,
) -> Result<Vec<u32>, String> {
    let Selection { view, cursor, .. } = query;
    let pixels = view.size * view.inverse_scale;
    let margin = Vec2::splat(10.0) / pixels;
    let mut nearest: Option<(u32, f32, f32)> = None;
    points.projected(view, cursor - margin, cursor + margin, cancel, |index, screen, world| {
        if let Some(occlusion) = occlusion
            && !visible(occlusion, extent, view, screen, world, cancel)?
        {
            return Ok(());
        }
        let distance = ((screen - cursor) * pixels).length_squared();
        let depth = view.ray(screen).map_or(f32::INFINITY, |ray| world.distance_squared(ray.origin));
        if distance <= 100.0 && nearest.is_none_or(|(_, old_distance, old_depth)| {
            distance < old_distance || distance == old_distance && depth < old_depth
        }) {
            nearest = Some((index, distance, depth));
        }
        Ok(())
    })?;
    Ok(nearest.map(|(index, _, _)| index).into_iter().collect())
}
fn coverage(
    doc: &Document,
    surface: usize,
    points: &Points,
    occlusion: Option<&Occlusion>,
    view: ViewProjection,
    dabs: &[Vec2],
    brush: &Brush,
    selection: &[u32],
    cancel: &AtomicBool,
) -> Result<BTreeMap<(u32, usize), f32>, String> {
    let pixels = view.size * view.inverse_scale;
    let margin = Vec2::splat(brush.radius) / pixels;
    let min = dabs.iter().copied().reduce(Vec2::min).unwrap_or_default() - margin;
    let max = dabs.iter().copied().reduce(Vec2::max).unwrap_or_default() + margin;
    let surface = &doc.surfaces[surface];
    let mut hits = BTreeMap::<(u32, usize), f32>::new();
    let active_joint = &surface.info.skin.joints[brush.joint];
    let opposite = active_joint
        .opposite
        .filter(|&other| surface.info.skin.joints[other].opposite == Some(brush.joint));
    let mirror = surface.info.skin.mirror.filter(|_| brush.mirror);
    let tolerance = (doc.extent * 0.006).max(0.0001);
    points.projected(view, min, max, cancel, |index, screen, world| {
        if brush.restrict_selection && selection.binary_search(&index).is_err() {
            return Ok(());
        }
        let distance = dabs
            .iter()
            .map(|dab| ((screen - *dab) * pixels).length_squared())
            .min_by(f32::total_cmp)
            .unwrap_or(f32::INFINITY)
            .sqrt();
        if distance >= brush.radius {
            return Ok(());
        }
        if let Some(occlusion) = occlusion
            && !visible(occlusion, doc.extent, view, screen, world, cancel)?
        {
            return Ok(());
        }
        let u = 1.0 - distance / brush.radius;
        let amount = brush.strength * u * u * (3.0 - 2.0 * u);
        let mut insert = |vertex, joint| {
            hits.entry((vertex, joint))
                .and_modify(|old| *old = old.max(amount))
                .or_insert(amount);
        };
        let Some(plane) = mirror else {
            insert(index, brush.joint);
            return Ok(());
        };
        let joint_side = (active_joint.rest - plane.center).dot(plane.axis);
        // 镜像侧别和邻接仍对应原始拓扑；仅屏幕命中及遮挡采用变形后坐标。
        let vertex_side = (surface.points.positions[index as usize] - plane.center).dot(plane.axis);
        // 宽笔刷越过中线时按真实侧别选择骨骼，避免左右两种影响落到同一个点。
        let (direct, reflected) = match opposite {
            Some(other) if joint_side * vertex_side < 0.0 => (other, brush.joint),
            Some(other) => (brush.joint, other),
            None => (brush.joint, brush.joint),
        };
        insert(index, direct);
        if opposite.is_none() && joint_side.abs() > tolerance * 3.0 {
            return Ok(());
        }
        surface.points.reflected(index, plane, tolerance, cancel, |other| {
            if !brush.restrict_selection || selection.binary_search(&other).is_ok() {
                insert(other, reflected);
            }
        })?;
        Ok(())
    })?;
    Ok(hits)
}

fn heat_colors(weights: &[VertexWeights], joint: usize, selection: &[u32], cancel: &AtomicBool) -> Result<Vec<[f32; 4]>, String> {
    let colors = feathrise_editor_glb_model::weights::HEAT_COLORS;
    let mut selected = selection.iter().copied().peekable();
    weights
        .iter()
        .enumerate()
        .map(|(index, vertex)| {
            if index % 2048 == 0 { active(cancel)?; }
            let value = vertex.weight(joint).clamp(0.0, 1.0) * 4.0;
            let base = (value as usize).min(3);
            let mut rgb = colors[base].lerp(colors[base + 1], value - base as f32);
            if selected.peek() == Some(&(index as u32)) {
                selected.next();
                rgb = rgb.lerp(Vec3::new(1.0, 0.74, 0.9), 0.55);
            }
            Ok(rgb.extend(1.0).to_array())
        })
        .collect()
}

pub(super) fn prepare(
    doc: &Document,
    request: EditRequest,
    cancel: &AtomicBool,
) -> Result<Prepared, String> {
    let EditRequest {
        surface,
        before,
        mut selection,
        joint,
        operation,
        heat_peers,
    } = request;
    active(cancel)?;
    let geometry = doc.surfaces.get(surface).ok_or("选中的图元已失效")?;
    let picking = match &operation {
        Operation::Select(selection, pose) => Some((selection.visible, pose.as_deref())),
        Operation::Paint { brush, pose, .. } => Some((brush.visible_only, pose.as_deref())),
        _ => None,
    };
    if let Some((visible, None)) = picking
        && (geometry.has_position_morph() || visible && doc.skin_position_morph)
    {
        // 静置数据供文档与来源校验；动态显示的形态权重必须由同帧采样提供。
        return Err("缺少当前可见蒙皮的同帧形态权重，无法点选或涂画".into());
    }
    if let Some((true, pose)) = picking {
        let needs_morph = pose.map_or_else(
            || doc.rigid.iter().any(|surface| surface.has_position_morph()),
            |parts| parts.iter().any(|part| match part {
                feathrise_editor_glb_model::weights::PoseSample::Rigid(index, _) =>
                    doc.rigid.get(*index).is_none_or(|surface| surface.has_position_morph()),
                feathrise_editor_glb_model::weights::PoseSample::RigidMorph { surface, .. } =>
                    doc.rigid.get(*surface).is_none(),
                _ => false,
            }),
        );
        if needs_morph {
            // 无显式形态样本时不能用静置三角形冒充可见遮挡；有样本则由后台继续核对权重。
            return Err("刚性附件的形态遮挡正在完善，请暂时关闭“可见面”后操作".into());
        }
    }
    if joint >= geometry.info.skin.joints.len()
        || before.len() != geometry.info.original.len()
    {
        return Err("权重草稿与当前蒙皮不匹配".into());
    }
    let mut weights = before.clone();
    let mut changed = 0;
    let mut picked_vertex = None;
    match operation {
        Operation::Refresh => {}
        Operation::Transfer { ref locks, selection_only: local, strength: amount, .. }
        | Operation::Clean { ref locks, selection_only: local, threshold: amount, .. } => {
            if locks.len() != geometry.info.skin.joints.len() || !(0.0..=1.0).contains(&amount) {
                return Err("骨骼锁或权重参数无效".into());
            }
            if local && selection.is_empty() { return Err("请先选择要处理的顶点".into()); }
            let transfer = if let Operation::Transfer { source, external, weights, .. } = &operation {
                if external.is_none() && *source == surface { return Err("请切换到要接收权重的服装图元".into()); }
                Some(super::transfer::Transfer::new(doc, *source, weights, &geometry.info.skin, external.as_ref(), cancel)?)
            } else { None };
            let inspect = matches!(operation, Operation::Clean { inspect: true, .. });
            let mut weak = Vec::new();
            let mut draft = None;
            let count = if local { selection.len() } else { before.len() };
            for i in 0..count {
                if i % 2048 == 0 { active(cancel)?; }
                let k = if local { selection[i] as usize } else { i };
                let row = *before.get(k).ok_or("选区中包含已失效的顶点")?;
                let next = if let Some(transfer) = &transfer {
                    transfer.sample(geometry.points.positions[k], row, locks, amount, cancel)?
                } else { super::influences::clean(row, amount, locks) };
                if next != row {
                    if inspect {
                        weak.push(k as u32);
                    } else {
                        draft.get_or_insert_with(|| before.to_vec())[k] = next;
                        changed += 1;
                    }
                }
            }
            if inspect { selection = weak.into(); }
            if let Some(draft) = draft { weights = draft.into(); }
        }
        Operation::Select(query, pose) => {
            let mut selected = if let Some(pose) = pose {
                let (points, occlusion) = deform(pose, doc, surface, query.visible, cancel)?;
                select(&points, occlusion.as_ref(), doc.extent, query, cancel)?
            } else {
                select(
                    &geometry.points,
                    query.visible.then_some(&doc.occlusion),
                    doc.extent,
                    query,
                    cancel,
                )?
            };
            picked_vertex = selected.first().copied();
            if query.extend {
                selected.extend_from_slice(&selection);
            }
            selected.sort_unstable();
            selected.dedup();
            selection = selected.into();
        }
        Operation::Set {
            joint,
            amount,
            locks,
        } => {
            let mut draft = before.to_vec();
            for group in selection.chunks(2048) {
                active(cancel)?;
                for &index in group {
                    let row = &mut draft[index as usize];
                    let next = edit(*row, joint, amount, &locks);
                    changed += usize::from(next != *row);
                    *row = next;
                }
            }
            if changed > 0 {
                weights = draft.into();
            }
        }
        Operation::Paint { view, dabs, brush, pose } => {
            let posed = pose.map(|pose| deform(pose, doc, surface, brush.visible_only, cancel)).transpose()?;
            let (points, occlusion) = match &posed {
                Some((points, occlusion)) => (points, occlusion.as_ref()),
                None => (&geometry.points, brush.visible_only.then_some(&doc.occlusion)),
            };
            let hits = coverage(doc, surface, points, occlusion, view, &dabs, &brush, &selection, cancel)?;
            if !hits.is_empty() {
                let mut draft = before.to_vec();
                for (position, ((index, joint), amount)) in hits.into_iter().enumerate() {
                    if position % 1024 == 0 {
                        active(cancel)?;
                    }
                    let row = &mut draft[index as usize];
                    let old = row.weight(joint);
                    let goal = match brush.tool {
                        Tool::Add => old + amount,
                        Tool::Subtract => old - amount,
                        Tool::Smooth => {
                            let neighbors = geometry.points.neighbors(index);
                            if neighbors.is_empty() {
                                continue;
                            }
                            let mean = neighbors
                                .iter()
                                .map(|&neighbor| before[neighbor as usize].weight(joint))
                                .sum::<f32>()
                                / neighbors.len() as f32;
                            old + (mean - old) * amount
                        }
                        _ => continue,
                    };
                    let next = edit(*row, joint, goal, &brush.locks);
                    changed += usize::from(next != *row);
                    *row = next;
                }
                if changed > 0 {
                    weights = draft.into();
                }
            }
        }
        Operation::History(previous) => {
            changed = before
                .iter()
                .zip(previous.iter())
                .filter(|(a, b)| a != b)
                .count();
            weights = previous;
        }
    }
    active(cancel)?;
    let heat = geometry.mesh(&weights, Some(heat_colors(&weights, joint, &selection, cancel)?), cancel)?;
    let shaded = (!Arc::ptr_eq(&before, &weights)
        && !Arc::ptr_eq(&geometry.info.original, &weights))
    .then(|| geometry.mesh(&weights, None, cancel)).transpose()?;
    let mut peer_heat = Vec::with_capacity(heat_peers.len());
    for (index, weights) in heat_peers {
        active(cancel)?;
        let peer = doc.surfaces.get(index).ok_or("关联图元已失效")?;
        if index == surface || peer.info.skin.index != geometry.info.skin.index
            || weights.len() != peer.info.original.len()
        {
            return Err("关联图元的权重草稿与当前蒙皮不匹配".into());
        }
        peer_heat.push((index, peer.mesh(&weights, Some(heat_colors(&weights, joint, &[], cancel)?), cancel)?));
    }
    Ok(Prepared {
        surface,
        joint,
        weights,
        selection,
        picked_vertex,
        shaded,
        heat,
        peer_heat,
        changed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weights::{asset::{decode, RigidSurface}, file::tests::fixture};
    use feathrise_editor_animation_model::data::GlbStructure;
    use feathrise_editor_glb_model::weights::PoseSample;

    /// 复用真实共享模型夹具，改为仅影响法线或切线的合法刚性形态目标。
    fn non_position_morph_fixture(semantic: &str) -> Vec<u8> {
        use serde_json::{Value, json};
        let source = super::super::asset::tests::shared_fixture(true);
        let (json_range, binary_range) = super::super::asset::chunks(&source).unwrap();
        let mut json: Value = serde_json::from_slice(&source[json_range]).unwrap();
        let mut binary = source[binary_range].to_vec();
        let mut append = |values: &[f32], kind: &str| {
            let offset = binary.len();
            for &value in values { binary.extend(value.to_le_bytes()); }
            let views = json["bufferViews"].as_array_mut().unwrap();
            let view = views.len();
            views.push(json!({"buffer": 0, "byteOffset": offset, "byteLength": values.len() * 4}));
            let accessors = json["accessors"].as_array_mut().unwrap();
            let accessor = accessors.len();
            accessors.push(json!({"bufferView": view, "componentType": 5126, "count": 3, "type": kind}));
            accessor
        };
        let normal = append(&[0., 0., 1., 0., 0., 1., 0., 0., 1.], "VEC3");
        let base = match semantic {
            "NORMAL" => normal,
            "TANGENT" => append(&[1., 0., 0., 1., 1., 0., 0., 1., 1., 0., 0., 1.], "VEC4"),
            _ => unreachable!("测试仅覆盖不改变位置的形态目标"),
        };
        let delta = append(&[0., 0.1, 0., 0., 0.1, 0., 0., 0.1, 0.], "VEC3");
        let primitive = &mut json["meshes"][1]["primitives"][0];
        primitive["attributes"]["NORMAL"] = json!(normal);
        primitive["attributes"][semantic] = json!(base);
        primitive["targets"] = json!([{}]);
        primitive["targets"][0][semantic] = json!(delta);
        // 两套 skin 的关节具有共同祖先，避免用无效骨架替代真实 GLB 兼容性回归。
        json["nodes"][1]["children"] = json!([2]);
        json["scenes"][0]["nodes"].as_array_mut().unwrap().retain(|node| node.as_u64() != Some(2));
        json["skins"][0]["skeleton"] = json!(1);
        json["skins"][1]["skeleton"] = json!(1);
        json["buffers"][0]["byteLength"] = json!(binary.len());
        let mut header = serde_json::to_vec(&json).unwrap();
        header.resize(header.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(u32::try_from(28 + header.len() + binary.len()).unwrap().to_le_bytes());
        bytes.extend(u32::try_from(header.len()).unwrap().to_le_bytes());
        bytes.extend(b"JSON"); bytes.extend(header);
        bytes.extend(u32::try_from(binary.len()).unwrap().to_le_bytes());
        bytes.extend(b"BIN\0"); bytes.extend(binary);
        bytes
    }

    #[test]
    fn normal_or_tangent_only_rigid_morph_keeps_visible_picking_and_brushing() {
        use serde_json::Value;
        let cancel = AtomicBool::new(false);
        for semantic in ["NORMAL", "TANGENT"] {
            let source = non_position_morph_fixture(semantic);
            let doc = decode(Arc::new(GlbStructure::from_bytes(&source).unwrap()), &cancel).unwrap();
            assert_eq!(doc.rigid.len(), 1);
            assert!(doc.rigid[0].morphs[0].is_none());
            assert!(!doc.rigid[0].has_position_morph());
            let original = doc.surfaces[0].info.original.clone();
            let brush = Brush { tool: Tool::Add, joint: 1, radius: 10.0, strength: 0.5,
                visible_only: true, mirror: false, restrict_selection: false, locks: vec![false; 2].into() };
            let rest = ViewProjection::from_view(Projection::default(), Mat4::from_translation(Vec3::Z * 4.0),
                Vec2::new(800.0, 600.0), 1.0).unwrap();
            let cursor = rest.project(doc.surfaces[0].points.positions[0]).unwrap();
            let result = prepare(&doc, EditRequest { surface: 0, before: original.clone(), selection: Arc::from([]), joint: 0,
                operation: Operation::Select(Selection { view: rest, cursor, extend: false, visible: true }, None),
                heat_peers: Vec::new() }, &cancel).unwrap();
            assert_eq!(result.picked_vertex, Some(0), "静置可见面点选不应被 {semantic} 目标阻止");
            let painted = prepare(&doc, EditRequest { surface: 0, before: original.clone(), selection: Arc::from([]), joint: 1,
                operation: Operation::Paint { view: rest, dabs: vec![cursor], brush: brush.clone(), pose: None },
                heat_peers: Vec::new() }, &cancel).unwrap();
            assert!(painted.weights[0].weight(1) > 0.0, "静置可见面画笔应实际改写目标权重");

            let view = ViewProjection::from_view(Projection::default(), Mat4::IDENTITY, Vec2::new(800.0, 600.0), 1.0).unwrap();
            let transform = Mat4::from_translation(Vec3::new(0.75, 0.75, -4.0));
            let cursor = view.project(transform.transform_point3(Vec3::ZERO)).unwrap();
            let samples = |offset| vec![
                PoseSample::Skin { surface: 0, matrices: Arc::new(vec![transform; 2]), weights: original.clone() },
                PoseSample::Rigid(0, Mat4::from_translation(offset)),
            ];
            let pick = |offset| prepare(&doc, EditRequest { surface: 0, before: original.clone(), selection: Arc::from([]), joint: 0,
                operation: Operation::Select(Selection { view, cursor, extend: false, visible: true }, Some(samples(offset))),
                heat_peers: Vec::new() }, &cancel).unwrap();
            assert_eq!(pick(Vec3::new(8.0, 0.0, -3.0)).picked_vertex, Some(0));
            assert_eq!(pick(Vec3::new(0.4, 0.4, -3.0)).picked_vertex, None,
                "动作姿态仍必须按真实三角形处理遮挡");
            let paint = |offset| prepare(&doc, EditRequest { surface: 0, before: original.clone(), selection: Arc::from([]), joint: 1,
                operation: Operation::Paint { view, dabs: vec![cursor], brush: brush.clone(), pose: Some(samples(offset)) },
                heat_peers: Vec::new() }, &cancel).unwrap();
            assert!(paint(Vec3::new(8.0, 0.0, -3.0)).weights[0].weight(1) > 0.0);
            assert_eq!(paint(Vec3::new(0.4, 0.4, -3.0)).changed, 0);

            let mut drafts: Vec<_> = doc.surfaces.iter().map(|surface| surface.info.original.clone()).collect();
            drafts[0] = painted.weights;
            let saved = super::super::file::encode_bytes(&doc, &drafts, &cancel).unwrap();
            let reopened = decode(Arc::new(GlbStructure::from_bytes(&saved).unwrap()), &cancel).unwrap();
            assert!(reopened.surfaces[0].info.original[0].weight(1) > 0.0);
            assert!(!reopened.rigid[0].has_position_morph());
            let (source_json, _) = super::super::asset::chunks(&source).unwrap();
            let (saved_json, _) = super::super::asset::chunks(&saved).unwrap();
            let source_json: Value = serde_json::from_slice(&source[source_json]).unwrap();
            let saved_json: Value = serde_json::from_slice(&saved[saved_json]).unwrap();
            assert_eq!(saved_json["meshes"][1]["primitives"][0]["targets"],
                source_json["meshes"][1]["primitives"][0]["targets"], "保存权重不得丢失附件形态目标");
        }
    }

    #[test]
    fn rigid_morph_blocks_only_visibility_operations_that_need_its_occlusion() {
        let bytes = super::super::asset::tests::shared_fixture(true);
        let cancel = AtomicBool::new(false);
        let doc = decode(Arc::new(GlbStructure::from_bytes(&bytes).unwrap()), &cancel).unwrap();
        assert_eq!(doc.rigid.len(), 1);
        assert!(doc.rigid[0].has_position_morph(), "必须从真实 GLB 附件读取位置形态目标");
        let original = doc.surfaces[0].info.original.clone();
        let transform = Mat4::from_translation(Vec3::new(1.0, 0.0, -4.0));
        let view = ViewProjection::from_view(Projection::default(), Mat4::IDENTITY, Vec2::new(800.0, 600.0), 1.0).unwrap();
        let cursor = view.project(transform.transform_point3(Vec3::ZERO)).unwrap();
        let parts = |rigid| {
            let mut samples = vec![PoseSample::Skin { surface: 0, matrices: Arc::new(vec![transform; 2]), weights: original.clone() }];
            if rigid { samples.push(PoseSample::Rigid(0, Mat4::IDENTITY)); }
            samples
        };
        let select = |visible, pose| prepare(&doc, EditRequest { surface: 0, before: original.clone(),
            selection: Arc::from([]), joint: 0,
            operation: Operation::Select(Selection { view, cursor, extend: false, visible }, pose),
            heat_peers: Vec::new() }, &cancel);
        assert!(select(true, Some(parts(true))).err().unwrap().contains("形态遮挡正在完善"));
        assert!(select(true, None).err().unwrap().contains("形态遮挡正在完善"));
        assert!(select(true, Some(parts(false))).is_ok(), "隐藏附件不应阻止同帧可见点选");
        assert!(select(false, Some(parts(true))).is_ok(), "不检查遮挡时仍可正常点选");
        let brush = |visible_only| Brush { tool: Tool::Add, joint: 1, radius: 10.0, strength: 0.5,
            visible_only, mirror: false, restrict_selection: false, locks: vec![false; 2].into() };
        let paint = |visible_only| prepare(&doc, EditRequest { surface: 0, before: original.clone(),
            selection: Arc::from([]), joint: 1,
            operation: Operation::Paint { view, dabs: vec![cursor], brush: brush(visible_only), pose: Some(parts(true)) },
            heat_peers: Vec::new() }, &cancel);
        assert!(paint(true).err().unwrap().contains("形态遮挡正在完善"));
        assert!(paint(false).is_ok(), "不使用遮挡时仍可正常刷权重");
    }

    #[test]
    fn posed_pick_and_brush_use_explicit_rigid_morph_for_occlusion() {
        let bytes = super::super::asset::tests::shared_fixture(true);
        let cancel = AtomicBool::new(false);
        let doc = decode(Arc::new(GlbStructure::from_bytes(&bytes).unwrap()), &cancel).unwrap();
        assert_eq!(doc.rigid.len(), 1);
        let original = doc.surfaces[0].info.original.clone();
        let transform = Mat4::from_translation(Vec3::new(0.75, 0.75, -4.0));
        let view = ViewProjection::from_view(Projection::default(), Mat4::IDENTITY, Vec2::new(800.0, 600.0), 1.0).unwrap();
        let cursor = view.project(transform.transform_point3(Vec3::ZERO)).unwrap();
        let samples = |weights: Arc<[f32]>| vec![
            PoseSample::Skin { surface: 0, matrices: Arc::new(vec![transform; 2]), weights: original.clone() },
            // 只有形态目标权重变化；同一三角形从无遮挡扩展到遮住原蒙皮顶点。
            PoseSample::RigidMorph { surface: 0, world: Mat4::from_translation(Vec3::Z * -3.0), weights },
        ];
        let pick = |weights| prepare(&doc, EditRequest { surface: 0, before: original.clone(),
            selection: Arc::from([]), joint: 0,
            operation: Operation::Select(Selection { view, cursor, extend: false, visible: true }, Some(samples(weights))),
            heat_peers: Vec::new() }, &cancel);
        let clear = pick(Arc::from([0.0])).unwrap();
        assert_eq!((clear.picked_vertex, clear.selection.as_ref()), (Some(0), &[0][..]));
        let blocked = pick(Arc::from([1.0])).unwrap();
        assert_eq!((blocked.picked_vertex, blocked.selection.as_ref()), (None, &[][..]));
        assert!(pick(Arc::from([])).is_err(), "形态数量不一致不能用于遮挡");
        assert!(pick(Arc::from([f32::NAN])).is_err(), "无效形态权重不能用于遮挡");
        let paint = |weights| prepare(&doc, EditRequest { surface: 0, before: original.clone(),
            selection: Arc::from([]), joint: 1, operation: Operation::Paint { view, dabs: vec![cursor],
                brush: Brush { tool: Tool::Add, joint: 1, radius: 10.0, strength: 0.5, visible_only: true,
                    mirror: false, restrict_selection: false, locks: vec![false; 2].into() },
                pose: Some(samples(weights)) }, heat_peers: Vec::new() }, &cancel).unwrap();
        assert!(paint(Arc::from([0.0])).weights[0].weight(1) > 0.0);
        assert_eq!(paint(Arc::from([1.0])).changed, 0);
    }

    #[test]
    fn posed_point_pick_preserves_original_vertex_shift_and_occlusion() {
        let cancel = AtomicBool::new(false);
        let source = fixture(false, false);
        let mut doc = decode(Arc::new(GlbStructure::from_bytes(&source).unwrap()), &cancel).unwrap();
        Arc::get_mut(&mut doc).unwrap().rigid.push(RigidSurface::new(1, 0,
            vec![[-0.5, -0.5, 0.0], [0.5, -0.5, 0.0], [0.0, 0.5, 0.0]], vec![0, 1, 2], vec![]));
        let view = ViewProjection::from_view(Projection::default(), Mat4::IDENTITY, Vec2::new(800.0, 600.0), 1.0).unwrap();
        let transform = Mat4::from_translation(Vec3::new(1.0, 0.0, -4.0));
        let cursor = view.project(transform.transform_point3(Vec3::ZERO)).unwrap();
        let original = doc.surfaces[0].info.original.clone();
        let pose = |blocked| {
            let mut parts = vec![PoseSample::Skin { surface: 0, matrices: Arc::new(vec![transform; 2]), weights: original.clone() }];
            if blocked { parts.push(PoseSample::Rigid(0, Mat4::from_translation(Vec3::new(1.0, 0.0, -3.0)))); }
            parts
        };
        let pick = |cursor, extend, visible, blocked, previous: Arc<[u32]>| prepare(&doc, EditRequest {
            surface: 0, before: original.clone(), selection: previous, joint: 0,
            operation: Operation::Select(Selection { view, cursor, extend, visible }, Some(pose(blocked))),
            heat_peers: Vec::new(),
        }, &cancel).unwrap();
        let first = pick(cursor, false, false, false, Arc::from([]));
        assert_eq!((first.picked_vertex, first.selection.as_ref()), (Some(0), &[0][..]));
        let extended = pick(cursor, true, false, false, Arc::from([1]));
        assert_eq!((extended.picked_vertex, extended.selection.as_ref()), (Some(0), &[0, 1][..]));
        let repeated = pick(cursor, true, false, false, Arc::from([0]));
        assert_eq!((repeated.picked_vertex, repeated.selection.as_ref()), (Some(0), &[0][..]),
            "重复点选已选顶点仍是有效命中");
        let missed = pick(cursor + Vec2::splat(0.3), true, false, false, Arc::from([1]));
        assert_eq!((missed.picked_vertex, missed.selection.as_ref()), (None, &[1][..]),
            "Shift 未命中时保留旧选区，但不得冒充本次命中");
        let hidden = pick(cursor, false, true, true, Arc::from([]));
        assert_eq!((hidden.picked_vertex, hidden.selection.as_ref()), (None, &[][..]),
            "被其他图元遮挡的顶点不能被可见点选命中");
        let through = pick(cursor, false, false, true, Arc::from([]));
        assert_eq!((through.picked_vertex, through.selection.as_ref()), (Some(0), &[0][..]),
            "关闭可见过滤后仍可点选");
    }
    #[test]
    fn posed_brush_uses_deformed_hits_occlusion_and_original_neighbors() {
        let cancel = AtomicBool::new(false);
        let source = fixture(false, false);
        let mut doc = decode(Arc::new(GlbStructure::from_bytes(&source).unwrap()), &cancel).unwrap();
        // 遮挡体使用真实图元几何和可见帧的独立变换，模拟移动后的刚性附件。
        Arc::get_mut(&mut doc).unwrap().rigid.push(RigidSurface::new(1, 0,
            vec![[-0.5, -0.5, 0.0], [0.5, -0.5, 0.0], [0.0, 0.5, 0.0]], vec![0, 1, 2], vec![]));
        let view = ViewProjection::from_view(Projection::default(), Mat4::IDENTITY, Vec2::new(800.0, 600.0), 1.0).unwrap();
        let transform = Mat4::from_translation(Vec3::new(1.0, 0.0, -4.0));
        let cursor = view.project(transform.transform_point3(Vec3::ZERO)).unwrap();
        let pose = |weights: Arc<[VertexWeights]>, blocked| {
            let mut parts = vec![PoseSample::Skin { surface: 0, matrices: Arc::new(vec![transform; 2]), weights }];
            if blocked { parts.push(PoseSample::Rigid(0, Mat4::from_translation(Vec3::new(1.0, 0.0, -3.0)))); }
            parts
        };
        let brush = |tool, visible_only| Brush { tool, joint: 1, radius: 10.0, strength: 0.5,
            visible_only, mirror: false, restrict_selection: false, locks: vec![false; 2].into() };
        let run = |before: Arc<[VertexWeights]>, tool, visible_only, samples| {
            prepare(&doc, EditRequest { surface: 0, before, selection: Arc::from([]), joint: 1,
                operation: Operation::Paint { view, dabs: vec![cursor], brush: brush(tool, visible_only), pose: samples },
                heat_peers: Vec::new() }, &cancel).unwrap()
        };
        let original = doc.surfaces[0].info.original.clone();
        assert_eq!(run(original.clone(), Tool::Add, false, None).changed, 0);
        let painted = run(original.clone(), Tool::Add, false, Some(pose(original.clone(), false)));
        assert_eq!(painted.changed, 1);
        assert!(painted.weights[0].weight(1) > 0.0);
        assert_eq!(painted.weights[1..], original[1..]);
        assert_eq!(run(original.clone(), Tool::Add, true, Some(pose(original.clone(), true))).changed, 0);

        let mut varied = original.to_vec();
        varied[1].weights = [0.0, 1.0, 0.0, 0.0];
        varied[2].weights = [0.0, 1.0, 0.0, 0.0];
        let varied: Arc<[VertexWeights]> = varied.into();
        let smoothed = run(varied.clone(), Tool::Smooth, false, Some(pose(varied, false)));
        assert_eq!(smoothed.changed, 1);
        assert!(smoothed.weights[0].weight(1) > 0.0);
    }
}
