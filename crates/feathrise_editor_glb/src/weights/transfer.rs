//! 服装从身体最近表面插值，两个图元可使用不同的关节排列。
use super::{asset::Surface, spatial::Occlusion};
use crate::files::active;
use feathrise_editor_glb_model::weights::VertexWeights;
use std::{collections::HashMap, sync::atomic::AtomicBool};

pub(super) fn transfer(
    body: &Surface, source: &[VertexWeights], garment: &Surface, before: &[VertexWeights],
    locks: &[bool], cancel: &AtomicBool,
) -> Result<Vec<VertexWeights>, String> {
    if source.len() != body.points.positions.len() || locks.len() != garment.info.skin.joints.len() {
        return Err("传递来源或目标骨架已变化".into());
    }
    // 同一文档中节点才是身份。重名左右骨、同名不同骨架均不能按名字猜测。
    let mut slots = HashMap::new();
    for (i, joint) in garment.info.skin.joints.iter().enumerate() {
        if i % 2048 == 0 { active(cancel)?; }
        slots.insert(joint.node, i);
    }
    let mut mapping = Vec::new();
    for (i, joint) in body.info.skin.joints.iter().enumerate() {
        if i % 2048 == 0 { active(cancel)?; }
        mapping.push(slots.get(&joint.node).copied());
    }
    let (_, indices) = body.geometry();
    let mut faces = Vec::with_capacity(indices.len() / 3);
    for (i, face) in indices.chunks_exact(3).enumerate() {
        if i % 2048 == 0 { active(cancel)?; }
        faces.push([0, 1, 2].map(|k| body.points.positions[face[k] as usize]));
    }
    let tree = Occlusion::new(faces, cancel)?;
    let mut result = Vec::with_capacity(before.len());
    for (&point, &row) in garment.points.positions.iter().zip(before) {
        let (face, blend) = tree.nearest_surface(point, cancel)?;
        let corners = [0, 1, 2].map(|k| source[indices[face * 3 + k] as usize]);
        result.push(interpolate(row, corners, blend.to_array(), &mapping, locks)?);
    }
    Ok(result)
}

fn interpolate(
    row: VertexWeights, corners: [VertexWeights; 3], blend: [f32; 3],
    mapping: &[Option<usize>], locks: &[bool],
) -> Result<VertexWeights, String> {
    let mut out = VertexWeights { joints: [0; 4], weights: [0.; 4] };
    let mut keep = 0;
    let mut budget = 1.0;
    for (joint, weight) in row.joints.into_iter().zip(row.weights) {
        if weight > 0.0 && locks[joint] {
            out.joints[keep] = joint;
            out.weights[keep] = weight;
            budget -= weight;
            keep += 1;
        }
    }
    if keep == 4 || budget <= f32::EPSILON { return Ok(row); }
    // 每面最多十二个影响。先合并同关节贡献，再给已锁定影响预留槽位和权重。
    let mut free = [(0, 0.0_f32); 12];
    let mut count = 0;
    for (corner, factor) in corners.into_iter().zip(blend) {
        for (slot, weight) in corner.joints.into_iter().zip(corner.weights) {
            let contribution = factor * weight;
            if contribution <= 0.0 { continue; }
            let joint = mapping.get(slot).copied().flatten().ok_or("服装缺少身体使用的关节，请先绑定同一骨架")?;
            if locks[joint] { continue; }
            if let Some(pair) = free[..count].iter_mut().find(|pair| pair.0 == joint) {
                pair.1 += contribution;
            } else {
                free[count] = (joint, contribution);
                count += 1;
            }
        }
    }
    if count == 0 { return Ok(row); }
    free[..count].sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let used = &free[..count.min(4 - keep)];
    let total: f32 = used.iter().map(|pair| pair.1).sum();
    for (slot, &(joint, weight)) in used.iter().enumerate() {
        out.joints[slot + keep] = joint;
        out.weights[slot + keep] = budget * (weight / total);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::*;

    fn single(joint: usize) -> VertexWeights {
        VertexWeights { joints: [joint, 0, 0, 0], weights: [1., 0., 0., 0.] }
    }

    #[test]
    fn garment_nearest_face_remaps_slots_and_preserves_locked_influences() {
        let cancel = AtomicBool::new(false);
        let tree = Occlusion::new(vec![[Vec3::ZERO; 3], [Vec3::ZERO, Vec3::X, Vec3::Y]], &cancel).unwrap();
        let (face, blend) = tree.nearest_surface(Vec3::new(0.25, 0.5, 0.1), &cancel).unwrap();
        assert_eq!(face, 1);
        let before = VertexWeights { joints: [3, 2, 0, 0], weights: [0.25, 0.75, 0., 0.] };
        let corners = [single(0), single(1), single(1)];
        let out = interpolate(before, corners, blend.to_array(), &[Some(2), Some(0)], &[false, false, false, true]).unwrap();
        assert_eq!(out.weight(3), 0.25);
        assert_eq!(out.weight(2), 0.1875);
        assert_eq!(out.weight(0), 0.5625);
        assert!(interpolate(before, corners, blend.to_array(), &[Some(2), None], &[false; 4]).is_err());
        let (_, edge) = tree.nearest_surface(Vec3::new(2., 2., 0.), &cancel).unwrap();
        assert_eq!(edge, Vec3::new(0., 0.5, 0.5));
        assert!(tree.nearest_surface(Vec3::ZERO, &AtomicBool::new(true)).is_err());
    }
}
