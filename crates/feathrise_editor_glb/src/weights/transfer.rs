//! 服装从身体最近表面插值，两个图元可使用不同的关节排列。
use super::spatial::Occlusion;
use crate::files::active;
use bevy::prelude::Vec3;
use feathrise_editor_animation_model::retarget::matched_joints;
use feathrise_editor_glb_model::weights::{ExternalTransfer, Skin, VertexWeights, WeightDocument};
use std::{collections::HashMap, sync::atomic::AtomicBool};

/// 每次操作只建一次身体三角树，整件服装的所有材质图元复用这一份索引。
pub(super) struct Transfer<'a> {
    tree: Occlusion,
    indices: &'a [u32],
    weights: &'a [VertexWeights],
    mapping: Vec<Option<usize>>,
}

fn map_joints(body: &Skin, target: &Skin, external: Option<&ExternalTransfer>, cancel: &AtomicBool)
    -> Result<Vec<Option<usize>>, String> {
    // 跨文档与重定向复用手工映射和自动识别，同一文档则直接用节点身份。
    let matched = external.map(|e| matched_joints(&e.source, &e.target)).transpose()?;
    let mut slots = HashMap::new();
    for (i, joint) in target.joints.iter().enumerate() {
        if i % 2048 == 0 { active(cancel)?; }
        slots.insert(joint.node, i);
    }
    let mut mapping = Vec::new();
    for (i, joint) in body.joints.iter().enumerate() {
        if i % 2048 == 0 { active(cancel)?; }
        let node = match &matched { Some(map) => map.get(&joint.node), None => Some(&joint.node) };
        mapping.push(node.and_then(|node| slots.get(node).copied()));
    }
    Ok(mapping)
}

impl<'a> Transfer<'a> {
    pub fn new(doc: &'a dyn WeightDocument, source: usize, weights: &'a [VertexWeights],
        target: &Skin, external: Option<&'a ExternalTransfer>, cancel: &AtomicBool) -> Result<Self, String> {
        active(cancel)?;
        let doc = external.map_or(doc, |e| e.body.as_ref());
        if source >= doc.surface_count() { return Err("来源图元已失效".into()); }
        let positions = doc.rest_positions(source);
        if weights.len() != positions.len() { return Err("来源权重与身体顶点数量不符".into()); }
        let mapping = map_joints(&doc.surface(source).skin, target, external, cancel)?;
        let (_, indices) = doc.source_geometry(source).ok_or("来源图元缺少身体几何")?;
        let mut faces = Vec::with_capacity(indices.len() / 3);
        for (i, face) in indices.chunks_exact(3).enumerate() {
            if i % 2048 == 0 { active(cancel)?; }
            faces.push([0, 1, 2].map(|k| positions[face[k] as usize]));
        }
        Ok(Self { tree: Occlusion::new(faces, cancel)?, indices, weights, mapping })
    }

    pub fn sample(&self, point: Vec3, row: VertexWeights, locks: &[bool], strength: f32, cancel: &AtomicBool)
        -> Result<VertexWeights, String> {
        if strength == 0.0 { return Ok(row); }
        let (face, blend) = self.tree.nearest_surface(point, cancel)?;
        let corners = [0, 1, 2].map(|k| self.weights[self.indices[face * 3 + k] as usize]);
        interpolate(row, corners, blend.to_array(), &self.mapping, locks, strength)
    }
}

fn interpolate(
    row: VertexWeights, corners: [VertexWeights; 3], blend: [f32; 3],
    mapping: &[Option<usize>], locks: &[bool], strength: f32,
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
    // 三个角各四个影响，部分传递还要合入原顶点的四个影响。
    let mut free = [(0, 0.0_f32); 16];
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
    if strength < 1.0 {
        // 锁定骨骼不参与混合。先把采样值换算到剩余额度，避免锁定量改变传递强度。
        let sampled: f32 = free[..count].iter().map(|pair| pair.1).sum();
        for (_, weight) in &mut free[..count] { *weight = *weight / sampled * budget * strength; }
        for (joint, weight) in row.joints.into_iter().zip(row.weights) {
            if weight <= 0.0 || locks[joint] { continue; }
            let old = weight * (1.0 - strength);
            if let Some(pair) = free[..count].iter_mut().find(|pair| pair.0 == joint) {
                pair.1 += old;
            } else {
                free[count] = (joint, old);
                count += 1;
            }
        }
    }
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
        let out = interpolate(before, corners, blend.to_array(), &[Some(2), Some(0)], &[false, false, false, true], 1.).unwrap();
        assert_eq!(out.weight(3), 0.25);
        assert_eq!(out.weight(2), 0.1875);
        assert_eq!(out.weight(0), 0.5625);
        let half = interpolate(before, corners, blend.to_array(), &[Some(2), Some(0)], &[false, false, false, true], 0.5).unwrap();
        assert_eq!(half.weight(3), 0.25);
        assert_eq!(half.weight(0), 0.28125);
        assert_eq!(half.weight(2), 0.46875);
        assert!(interpolate(before, corners, blend.to_array(), &[Some(2), None], &[false; 4], 1.).is_err());
        let (_, edge) = tree.nearest_surface(Vec3::new(2., 2., 0.), &cancel).unwrap();
        assert_eq!(edge, Vec3::new(0., 0.5, 0.5));
        assert!(tree.nearest_surface(Vec3::ZERO, &AtomicBool::new(true)).is_err());
    }
}
