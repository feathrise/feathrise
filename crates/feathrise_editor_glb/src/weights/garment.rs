//! 从身体静置表面给服装的所有图元传权。来源只读，目标按一个完整结构事务发布。

use super::{asset::{Document, garment_space}, file::encode_rows, transfer::Transfer};
use crate::files::active;
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_editor_glb_model::weights::VertexWeights;
use std::{path::Path, sync::atomic::AtomicBool};

pub(super) fn bind(doc: &Document, body: usize, target: &mut GlbStructure, source: &GlbStructure,
    node: usize, root: &Path, cancel: &AtomicBool) -> Result<(), String>
{
    active(cancel)?;
    let body_mesh = doc.surfaces.get(body).ok_or("身体图元已失效")?;
    let skin = &body_mesh.info.skin;
    if source.authoring_view(cancel)?.node(node)?.is_none_or(|item| item.partitioned) {
        return Err("请先将服装的分片蒙皮恢复成独立完整的网格".into());
    }
    let mesh = source.node(node)?.mesh.ok_or("所选服装不是网格")?;
    let space = garment_space(source, node, cancel)?;
    if !space.is_finite() || space.determinant() == 0.0 { return Err("服装静置变换退化".into()); }
    let defaults = source.default_morph_weights(node, mesh)?;
    let transfer = Transfer::new(doc, body, &body_mesh.info.original, skin, None, cancel)?;
    let locks = vec![false; skin.joints.len()];
    let empty = VertexWeights { joints: [0; 4], weights: [0.; 4] };
    let mut rows = Vec::new();
    for part in 0..source.primitive_count(node)? {
        let (points, _) = source.primitive_geometry_cancellable(node, part, cancel)?;
        let targets = source.primitive_position_morphs(mesh, part, cancel)?;
        let points = GlbStructure::transform_position_morphs(points.into_iter(), &targets, Some(&defaults), space, cancel)?;
        let mut weights = Vec::with_capacity(points.len());
        for point in points {
            weights.push(transfer.sample(point, empty, &locks, 1.0, cancel)?);
        }
        rows.push(encode_rows(&weights, skin.joints.len(), None, cancel)?);
    }
    // 若衣服与身体的网格坐标系不同，只为服装补偿逆绑定，保留原始法线、形态目标和 UV。
    // J 是目标关节的静置世界变换，B 为身体逆绑定，则 B × (J × B)⁻¹ × 衣物变换 = J⁻¹ × 衣物变换。
    let distinct = body_mesh.rest_matrices.iter().any(|matrix| !matrix.abs_diff_eq(space, 1e-5));
    let inverses = if distinct {
        let mut values = Vec::with_capacity(skin.joints.len());
        for (i, (&bind, &rest)) in skin.inverse_bindposes.iter().zip(body_mesh.rest_matrices.iter()).enumerate() {
            if i % 2048 == 0 { active(cancel)?; }
            let det = rest.determinant();
            if !det.is_finite() || det == 0.0 { return Err("身体关节静置矩阵不可逆，无法绑定服装".into()); }
            values.push(bind * rest.inverse() * space);
        }
        Some(values)
    } else { None };
    active(cancel)?;
    target.copy_bound_garment(source, node, doc.scene_index, skin.index, inverses.as_deref(), &rows, root, cancel)
}

#[cfg(test)]
mod tests;
