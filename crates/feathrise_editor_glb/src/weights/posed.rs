//! 在后台用冻结的关节矩阵重建动作帧的实际点位与遮挡。

use super::{
    asset::Document,
    skin_morph::Targets,
    spatial::{Occlusion, Points},
};
use crate::files::active;
use bevy::prelude::*;
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_editor_glb_model::weights::{FrozenSkinPose, PoseSample, Skin, VertexWeights};
use std::{collections::HashMap, sync::{Arc, atomic::AtomicBool}};

fn matrices(snapshot: &FrozenSkinPose, expected: &Arc<Skin>, cancel: &AtomicBool) -> Result<Arc<Vec<Mat4>>, String> {
    let skin = snapshot.skin.upgrade().filter(|skin| Arc::ptr_eq(skin, expected)).ok_or("蒙皮来源已变化")?;
    let pose = snapshot.pose.upgrade().ok_or("动作姿态已换代")?;
    let world = pose.model_matrices(snapshot.embedded).ok_or("动作目标姿态缺少关节")?;
    if skin.inverse_bindposes.len() != skin.joints.len() { return Err("动作容器关节与原蒙皮不匹配".into()); }
    let mut matrices = Vec::new();
    matrices.try_reserve_exact(skin.joints.len()).map_err(|_| "无法为动作姿态分配空间")?;
    for (index, joint) in skin.joints.iter().enumerate() {
        if index % 256 == 0 { active(cancel)?; }
        let world = world.get(joint.node).ok_or("动作目标姿态缺少关节")?;
        matrices.push(snapshot.root_world * *world * skin.inverse_bindposes[index]);
    }
    active(cancel)?;
    Ok(Arc::new(matrices))
}

pub(super) fn deform(
    pose: Vec<PoseSample>,
    doc: &Document,
    selected_surface: usize,
    visible: bool,
    cancel: &AtomicBool,
) -> Result<(Points, Option<Occlusion>), String> {
    let mut selected = None;
    let mut triangles = Vec::new();
    let mut cache = HashMap::<usize, (Arc<FrozenSkinPose>, Arc<Vec<Mat4>>)>::new();
    for sample in pose {
        active(cancel)?;
        let sample = match sample {
            PoseSample::FrozenSkin { surface, pose, weights, morph_weights } => {
                let key = Arc::as_ptr(&pose) as usize;
                let skin = &doc.surfaces.get(surface).ok_or("姿态中的蒙皮图元已失效")?.info.skin;
                if !std::ptr::eq(pose.skin.as_ptr(), Arc::as_ptr(skin)) { return Err("蒙皮来源已变化".into()); }
                let matrices = if let Some((_, matrices)) = cache.get(&key) { matrices.clone() } else {
                    let matrices = matrices(&pose, skin, cancel)?;
                    cache.insert(key, (pose.clone(), matrices.clone()));
                    matrices
                };
                match morph_weights {
                    Some(morph_weights) => PoseSample::SkinMorph { surface, matrices, weights, morph_weights },
                    None => PoseSample::Skin { surface, matrices, weights },
                }
            }
            sample => sample,
        };
        let (surface, points, indices) = match &sample {
            PoseSample::Skin { surface, matrices, weights }
            | PoseSample::SkinMorph { surface, matrices, weights, .. } => {
                let shape = doc.surfaces.get(*surface).ok_or("姿态中的蒙皮图元已失效")?;
                let (positions, indices) = shape.geometry();
                if weights.len() != positions.len() || matrices.len() != shape.info.skin.joints.len() {
                    return Err("姿态与蒙皮权重或关节数量不一致".into());
                }
                if *surface != selected_surface && !visible { continue; }
                let morph_weights = match &sample {
                    PoseSample::SkinMorph { morph_weights, .. } => Some(morph_weights.as_ref()),
                    _ => None,
                };
                let points = skin_points(positions, weights, matrices, shape.morph.as_deref(), morph_weights, cancel)?;
                (Some(*surface), points, indices)
            }
            PoseSample::Rigid(index, world) | PoseSample::RigidMorph { surface: index, world, .. } => {
                let shape = doc.rigid.get(*index).ok_or("姿态中的刚性图元已失效")?;
                if !visible { continue; }
                let weights = match &sample {
                    PoseSample::RigidMorph { weights, .. } => Some(weights.as_ref()),
                    _ if shape.has_position_morph() => return Err("刚性附件缺少同帧形态权重".into()),
                    _ => None,
                };
                (None, shape.transformed_points(*world, weights, cancel)?, shape.indices.as_slice())
            }
            PoseSample::FrozenSkin { .. } => unreachable!("冻结姿态已在后台解析"),
        };
        if visible {
            triangles.try_reserve(indices.len() / 3).map_err(|_| "无法为姿态遮挡分配空间")?;
            // 按完整三角面分块，避免取消旧姿态时仍同步复制全部图元。
            for faces in indices.chunks(2048 * 3) {
                active(cancel)?;
                triangles.extend(faces.chunks_exact(3).map(|face| {
                    [
                        points[face[0] as usize],
                        points[face[1] as usize],
                        points[face[2] as usize],
                    ]
                }));
            }
        }
        if surface == Some(selected_surface) {
            if selected.is_some() {
                return Err("动作容器复用了当前蒙皮图元".into());
            }
            selected = Some(points);
        }
    }
    active(cancel)?;
    let points = selected.ok_or("动作容器没有当前蒙皮图元")?;
    Ok((
        Points::for_selection(points, cancel)?,
        visible.then(|| Occlusion::new(triangles, cancel)).transpose()?,
    ))
}

pub(super) fn skin_points(
    positions: &[[f32; 3]], weights: &[VertexWeights], matrices: &[Mat4],
    morph: Option<&Targets>, morph_weights: Option<&[f32]>, cancel: &AtomicBool,
) -> Result<Vec<Vec3>, String> {
    active(cancel)?;
    if positions.len() != weights.len() { return Err("顶点位置与蒙皮权重数量不同".into()); }
    let positions = positions.iter().copied().map(Vec3::from_array);
    let Some(morph_weights) = morph_weights else {
        if morph.is_some_and(Targets::has_positions) { return Err("蒙皮图元缺少同帧形态权重".into()); }
        return positions.zip(weights).enumerate().map(|(index, (point, &row))| {
            if index % 2048 == 0 { active(cancel)?; }
            skin_point(point, row, matrices)
        }).collect();
    };
    // 与原生顶点着色器顺序相同。形态增量在原顶点局部空间相加，再应用蒙皮。
    let targets = morph.map_or(&[][..], |morph| morph.positions.as_slice());
    let mut points = GlbStructure::transform_position_morphs(positions, targets,
        Some(morph_weights), Mat4::IDENTITY, cancel)?;
    for (index, (point, &row)) in points.iter_mut().zip(weights).enumerate() {
        if index % 2048 == 0 { active(cancel)?; }
        *point = skin_point(*point, row, matrices)?;
    }
    active(cancel)?;
    Ok(points)
}

// 与 Bevy 蒙皮一致，使用关节世界矩阵乘逆绑定矩阵，保持 GLB 顶点下标。
fn skin_point(point: Vec3, row: VertexWeights, matrices: &[Mat4]) -> Result<Vec3, String> {
    let mut result = Vec3::ZERO;
    for (joint, weight) in row.joints.into_iter().zip(row.weights).filter(|(_, weight)| *weight > 0.0) {
        result += matrices.get(joint).ok_or("姿态中的关节索引已失效")?.transform_point3(point) * weight;
    }
    result.is_finite().then_some(result).ok_or_else(|| "问题帧的蒙皮坐标无效".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_animation_model::{media::AssetPreviewModelBounds, preview::Pose};
    use feathrise_editor_glb_model::weights::Joint;

    #[test]
    fn rigid_morph_uses_original_vertices_weights_and_instance_transform_for_occlusion() {
        use feathrise_editor_animation_model::data::GlbStructure;

        let source = super::super::asset::tests::shared_fixture(true);
        let cancel = AtomicBool::new(false);
        let doc = super::super::asset::decode(Arc::new(GlbStructure::from_bytes(&source).unwrap()), &cancel).unwrap();
        let shape = &doc.rigid[0];
        assert_eq!(shape.morphs.len(), 1);
        let transform = Mat4::from_scale_rotation_translation(Vec3::new(-2.0, 3.0, 0.5),
            Quat::from_rotation_z(0.3), Vec3::new(7.0, -4.0, 3.0));
        let positions = shape.transformed_points(transform, Some(&[1.5]), &cancel).unwrap();
        for (index, point) in positions.iter().enumerate() {
            let base = Vec3::from_array(shape.positions[index]);
            let delta = Vec3::from_array(shape.morphs[0].as_ref().unwrap()[index]);
            assert!(point.abs_diff_eq(transform.transform_point3(base + delta * 1.5), 1e-5));
        }
        assert!(shape.transformed_points(transform, Some(&[]), &cancel).is_err());
        assert!(shape.transformed_points(transform, Some(&[f32::NAN]), &cancel).is_err());
        assert!(shape.transformed_points(transform, Some(&[1.0]), &AtomicBool::new(true)).is_err());

        // 只移动刚性附件的形态，遮挡应随同一条原始顶点路径变化。
        let offset = Mat4::from_translation(Vec3::new(0.75, 0.75, 0.0));
        let skin = || PoseSample::Skin { surface: 0, matrices: Arc::new(vec![offset; 2]),
            weights: doc.surfaces[0].info.original.clone() };
        let rigid = |weight| PoseSample::RigidMorph { surface: 0,
            world: Mat4::from_translation(-Vec3::Z), weights: Arc::from([weight]) };
        let (selected, clear) = deform(vec![skin(), rigid(0.0)], &doc, 0, true, &cancel).unwrap();
        let point = selected.positions[0];
        let ray = Ray3d::new(point - Vec3::Z * 2.0, Dir3::Z);
        assert!(clear.unwrap().visible(ray, point, 0.001));
        let (_, blocked) = deform(vec![skin(), rigid(1.0)], &doc, 0, true, &cancel).unwrap();
        assert!(!blocked.unwrap().visible(ray, point, 0.001));
        let (_, clear_negative) = deform(vec![skin(), rigid(-0.5)], &doc, 0, true, &cancel).unwrap();
        assert!(clear_negative.unwrap().visible(ray, point, 0.001));
        assert!(deform(vec![skin(), PoseSample::Rigid(0, Mat4::IDENTITY)], &doc, 0, true, &cancel).is_err());
    }

    #[test]
    fn scene_pose_uses_root_local_once_with_scaled_skin_and_rigid_occlusion() {
        use feathrise_editor_animation_model::data::GlbStructure;
        use serde_json::{Value, json};

        let source = super::super::file::tests::fixture(false, false);
        let (json_chunk, binary) = super::super::asset::chunks(&source).unwrap();
        let mut json: Value = serde_json::from_slice(&source[json_chunk]).unwrap();
        // 刚性附件使用独立图元但复用位置 accessor，仍由原姿态遮挡流程处理。
        json["meshes"].as_array_mut().unwrap().push(json!({"primitives":[{"attributes":{"POSITION":0},"indices":1}]}));
        json["nodes"].as_array_mut().unwrap().push(json!({"mesh":1}));
        json["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(3));
        let mut json = serde_json::to_vec(&json).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let binary = &source[binary];
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(((28 + json.len() + binary.len()) as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(json);
        bytes.extend((binary.len() as u32).to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(binary);
        let cancel = AtomicBool::new(false);
        let doc = super::super::asset::decode(Arc::new(GlbStructure::from_bytes(&bytes).unwrap()), &cancel).unwrap();
        assert_eq!(doc.rigid.len(), 1);

        // Bevy 的蒙皮矩阵是 joint_global * inverse_bind；变到摆放根局部时只左乘一次根逆矩阵。
        let root = Mat4::from_scale_rotation_translation(Vec3::new(-2.0, 3.0, 0.5),
            Quat::from_rotation_y(0.35), Vec3::new(7.0, -4.0, 3.0));
        let model_joint = Mat4::from_scale_rotation_translation(Vec3::new(1.3, 0.7, 1.1),
            Quat::from_rotation_x(0.2), Vec3::new(0.1, 0.2, 0.0));
        let joint_world = root * model_joint;
        let local_skin = root.inverse() * joint_world;
        let weights = doc.surfaces[0].info.original.clone();
        let skin = || PoseSample::Skin { surface: 0, matrices: Arc::new(vec![local_skin, local_skin]), weights: weights.clone() };
        let (points, clear) = deform(vec![skin()], &doc, 0, true, &cancel).unwrap();
        for (actual, raw) in points.positions.iter().zip(doc.surfaces[0].geometry().0) {
            let world = joint_world.transform_point3(Vec3::from_array(*raw));
            assert!(root.transform_point3(*actual).abs_diff_eq(world, 0.0001));
        }
        let point = points.positions[0];
        let ray = Ray3d::new(point - Vec3::Z * 2.0, Dir3::Z);
        assert!(clear.unwrap().visible(ray, point, 0.001));
        let rigid_local = Mat4::from_translation(point + Vec3::new(-0.25, -0.25, -1.0));
        let rigid_world = root * rigid_local;
        let (_, blocked) = deform(vec![skin(), PoseSample::Rigid(0, root.inverse() * rigid_world)],
            &doc, 0, true, &cancel).unwrap();
        assert!(!blocked.unwrap().visible(ray, point, 0.001));

        // 非均匀与负缩放下，分两级逆转置与实际蒙皮世界矩阵的法线结果一致。
        let normal = Vec3::new(0.3, 0.7, 0.4).normalize();
        let normal_matrix = |matrix: Mat4| Mat3::from_mat4(matrix).inverse().transpose();
        let direct = (normal_matrix(joint_world) * normal).normalize();
        let split = (normal_matrix(root) * normal_matrix(local_skin) * normal).normalize();
        assert!(direct.abs_diff_eq(split, 0.0001));
    }

    #[test]
    fn frozen_target_pose_resolves_large_skin_in_background_and_rejects_stale_identity() {
        let skin = Arc::new(Skin { index: 0, joints: (0..300).map(|node| Joint { node, name: String::new(),
            parent: None, opposite: None, rest: Vec3::ZERO }).collect(), inverse_bindposes: vec![Mat4::IDENTITY; 300], mirror: None });
        let pose = Arc::new(Pose { document: std::sync::Weak::new(), clip: 0, draft: None, time: 0.0,
            local: Vec::new(), materials: Default::default(), morph_weights: Default::default(), model_local: None,
            world: vec![Mat4::from_translation(Vec3::Y * 50.0); 300],
            rig: Default::default(), model_world: Some((0..300).map(|index| Mat4::from_translation(Vec3::X * index as f32)).collect()),
            skeleton: Arc::from([]), bounds: AssetPreviewModelBounds { minimum: Vec3::ZERO, maximum: Vec3::ONE } });
        let snapshot = FrozenSkinPose { pose: Arc::downgrade(&pose), skin: Arc::downgrade(&skin),
            root_world: Mat4::from_translation(Vec3::Y), embedded: false };
        let resolved = matrices(&snapshot, &skin, &AtomicBool::new(false)).unwrap();
        assert_eq!(resolved.len(), 300);
        assert_eq!(resolved[299].transform_point3(Vec3::ZERO), Vec3::new(299.0, 1.0, 0.0));
        assert!(matrices(&snapshot, &skin, &AtomicBool::new(true)).is_err());
        drop(pose);
        assert!(matrices(&snapshot, &skin, &AtomicBool::new(false)).is_err());
    }
}
