//! 用正式关节重排和分片写出器完成 Blender 后台的宽作者蒙皮。

use super::{
    GlbOutput, VertexSkin, active, append_bind_accessor, append_skin_attributes,
    append_vertex_skin, container, elements, filled, index, joint_indices_value, list,
    palette_slots, partition, push, reserved,
};
use crate::files;
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_editor_glb_model::joint_palette::AuthorOrder;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

#[path = "rigging_blender_stage.rs"]
mod stage;

pub(in crate::rigging::native) fn finish_blender_skin(
    staged: &Path,
    output: &Path,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let source = Arc::new(files::read_snapshot(staged, cancel)?);
    let (mut document, binary) = container(&source, cancel)?;
    let original = &source[binary.clone()];
    let [buffer] = list(&document, "buffers")? else {
        return Err("Blender 暂存需要一个内嵌 BIN".into());
    };
    let declared = index(&buffer["byteLength"])?;
    if buffer.get("uri").is_some() || declared > original.len() || original.len() - declared > 3 {
        return Err("Blender 暂存的内嵌 BIN 长度不一致".into());
    }
    let directory = staged.parent().ok_or("Blender 暂存缺少独占任务目录")?;
    let bindings = stage::read(&document, original, directory, cancel)?;
    stage::remove_extensions(&mut document, &bindings);

    let mut refs = filled(
        list(&document, "meshes")?.len(),
        0_usize,
        "无法分配 Blender 网格引用",
        cancel,
    )?;
    for node in list(&document, "nodes")? {
        active(cancel)?;
        if let Some(mesh) = node.get("mesh") {
            *refs.get_mut(index(mesh)?).ok_or("Blender 网格索引越界")? += 1;
        }
    }
    let mut must_keep = filled(refs.len(), false, "无法分配 Blender 作者网格索引", cancel)?;
    let mut size = 0_usize;
    for binding in &bindings {
        active(cancel)?;
        if matches!(binding.order, AuthorOrder::Split) {
            must_keep[binding.part.mesh] = true;
            continue;
        }
        let skin_size = if matches!(binding.order, AuthorOrder::Reordered { .. }) {
            binding
                .joint_count
                .checked_mul(64)
                .ok_or("Blender 逆绑定长度溢出")?
        } else {
            0
        };
        size = binding
            .weights
            .len()
            .checked_mul(super::SKIN_STRIDE)
            .and_then(|rows| size.checked_add(rows))
            .and_then(|total| total.checked_add(skin_size))
            .ok_or("Blender 关节蒙皮载荷长度溢出")?;
    }
    let total = original
        .len()
        .checked_add(size)
        .filter(|&n| u32::try_from(n).is_ok())
        .ok_or("Blender 导出蒙皮超出 GLB 内嵌缓冲长度")?;
    let mut additions = reserved(size, "无法分配 Blender 蒙皮载荷")?;
    let mut partitions = reserved(bindings.len(), "无法分配 Blender 分片请求")?;
    let mut narrow = reserved(bindings.len(), "无法分配 Blender 重排核验目录")?;
    for binding in &bindings {
        active(cancel)?;
        let part = &binding.part;
        let Some(skin) = write_narrow(&mut document, original, &mut additions, binding, cancel)?
        else {
            // 仅把 Blender 真实 skin 引用交给共用写出器。逆绑定已包含官方几何空间。
            document["nodes"][part.node]["skin"] = json!(binding.skin);
            let skin = &document["skins"][binding.skin];
            let source_matrices = stage::matrices(&document, original, skin)?;
            let mut inverse = reserved(binding.joint_count, "无法分配 Blender 分片逆绑定")?;
            for slot in 0..binding.joint_count {
                if slot % 4096 == 0 {
                    active(cancel)?;
                }
                inverse.push(stage::matrix(source_matrices.at(slot)));
            }
            partitions.push(partition::NewPartition::prepare(
                &document,
                original,
                part,
                binding.skin,
                inverse,
                &binding.weights,
                cancel,
            )?);
            continue;
        };
        document["nodes"][part.node]["skin"] = json!(skin);
        let view = append_vertex_skin::<false>(
            &mut document,
            &binding.weights,
            binding.joint_count,
            &binding.order,
            &mut additions,
            original.len(),
            cancel,
        )?;
        let mesh = append_skin_attributes(&mut document, part, view, 0, cancel)?;
        refs[part.mesh] -= 1;
        // Blender 的不同对象可保留同一作者网格。需要不同蒙皮时仅拆实际引用，不覆盖另一对象。
        let mesh = if must_keep[part.mesh] || refs[part.mesh] != 0 {
            push(&mut document, "meshes", mesh)?
        } else {
            document["meshes"][part.mesh] = mesh;
            part.mesh
        };
        document["nodes"][part.node]["mesh"] = json!(mesh);
        narrow.push((binding, mesh, skin));
    }
    if original.len() + additions.len() != total {
        return Err("Blender 蒙皮实际载荷长度与计划不一致".into());
    }
    document["buffers"][0]["byteLength"] = json!(total);
    let (document, partitioned) = if partitions.is_empty() {
        (document, None)
    } else {
        let (document, payload) =
            partition::write(document, original, &additions, &partitions, cancel)?;
        additions = Vec::new();
        (document, Some(payload))
    };
    GlbOutput::assemble(
        Arc::clone(&source),
        binary,
        document,
        additions,
        partitioned,
        cancel,
    )?
    .write(output, cancel)?;
    verify_output(output, original, &narrow, &partitions, cancel)
}

fn write_narrow(
    document: &mut Value,
    original: &[u8],
    additions: &mut Vec<u8>,
    binding: &stage::Binding,
    cancel: &AtomicBool,
) -> Result<Option<usize>, String> {
    let order = match &binding.order {
        AuthorOrder::Original => return Ok(Some(binding.skin)),
        AuthorOrder::Split => return Ok(None),
        AuthorOrder::Reordered { order, .. } => order,
    };
    let mut skin = document["skins"][binding.skin].clone();
    let matrices = stage::matrices(document, original, &skin)?;
    let start = original.len() + additions.len();
    for (position, &slot) in order.iter().enumerate() {
        if position % 4096 == 0 {
            active(cancel)?;
        }
        let bytes = matrices.at(slot);
        if !stage::matrix(bytes).is_finite() {
            return Err("Blender 官方逆绑定包含非有限值".into());
        }
        additions.extend_from_slice(bytes);
    }
    let joints = list(&skin, "joints")?;
    let mut nodes = reserved(order.len(), "无法分配 Blender 重排关节列表")?;
    for &slot in order {
        active(cancel)?;
        nodes.push(index(&joints[slot])?);
    }
    skin["joints"] = joint_indices_value(nodes.into_iter(), cancel)?;
    skin["inverseBindMatrices"] = json!(append_bind_accessor(document, start, order.len())?);
    Ok(Some(push(document, "skins", skin)?))
}

fn verify_output(
    output: &Path,
    original: &[u8],
    narrow: &[(&stage::Binding, usize, usize)],
    partitions: &[partition::NewPartition],
    cancel: &AtomicBool,
) -> Result<(), String> {
    let bytes = files::read_snapshot(output, cancel)?;
    let (document, bin) = container(&bytes, cancel)?;
    if list(&document, "extensionsUsed")?
        .iter()
        .chain(list(&document, "extensionsRequired")?)
        .any(|name| name == stage::EXTENSION)
        || list(&document, "nodes")?
            .iter()
            .any(|node| node["extensions"].get(stage::EXTENSION).is_some())
    {
        return Err("正式绑骨 GLB 仍包含 Blender 临时权重扩展".into());
    }
    let binary = &bytes[bin];
    let original_read = binary
        .get(..original.len())
        .ok_or("Blender 原始导出载荷被截断")?;
    for (expected, actual) in original
        .chunks(64 * 1024)
        .zip(original_read.chunks(64 * 1024))
    {
        active(cancel)?;
        if expected != actual {
            return Err("Blender 原始几何或逆绑定载荷被改写".into());
        }
    }
    for &(binding, mesh, skin) in narrow {
        active(cancel)?;
        verify_narrow(&document, binary, binding, mesh, skin, cancel)?;
    }
    drop(document);
    if !partitions.is_empty() {
        let glb = GlbStructure::from_bytes(&bytes)?;
        let author = glb.author_skin_parts(cancel)?;
        if author.nodes.len() != partitions.len() {
            return Err("正式绑骨 GLB 缺少完整的作者分片".into());
        }
        for piece in partitions {
            piece.verify_reopened(&author, cancel)?;
        }
    }
    Ok(())
}

fn verify_narrow(
    doc: &Value,
    binary: &[u8],
    binding: &stage::Binding,
    mesh: usize,
    skin: usize,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let node = &doc["nodes"][binding.part.node];
    if index(&node["mesh"])? != mesh || index(&node["skin"])? != skin {
        return Err("Blender 重排后的网格或标准蒙皮引用已变化".into());
    }
    let current = &doc["skins"][skin];
    let original = &doc["skins"][binding.skin];
    let before = list(original, "joints")?;
    let after = list(current, "joints")?;
    let inverse = stage::matrices(doc, binary, original)?;
    let written_inverse = stage::matrices(doc, binary, current)?;
    let slots = palette_slots(&binding.order);
    if before.len() != binding.joint_count || before.len() != after.len() {
        return Err("Blender 重排后的完整关节表数量变化".into());
    }
    for (slot, joint) in before.iter().enumerate() {
        if slot % 4096 == 0 {
            active(cancel)?;
        }
        let new = slots.map_or(slot, |slots| slots[slot]);
        if after[new] != *joint || inverse.at(slot) != written_inverse.at(new) {
            return Err("Blender 重排影响了关节节点或官方逆绑定".into());
        }
    }
    let primitives = list(&doc["meshes"][mesh], "primitives")?;
    if primitives.len() != binding.part.primitives.len() {
        return Err("Blender 重排后的图元目录变化".into());
    }
    for (p, range) in primitives.iter().zip(&binding.part.primitives) {
        let attributes = &p["attributes"];
        let joints = stage::accessor(doc, &attributes["JOINTS_0"], "VEC4", 5123)?;
        let weights = stage::accessor(doc, &attributes["WEIGHTS_0"], "VEC4", 5126)?;
        let joints = elements(doc, binary, joints, 2, 8)?;
        let weights = elements(doc, binary, weights, 4, 16)?;
        if joints.count != range.len() || weights.count != range.len() {
            return Err("Blender 重排后的顶点数变化".into());
        }
        for (vertex, row) in binding.weights[range.clone()].iter().enumerate() {
            if vertex % 4096 == 0 {
                active(cancel)?;
            }
            verify_narrow_weight(joints.at(vertex), weights.at(vertex), row, slots)?;
        }
    }
    Ok(())
}

fn verify_narrow_weight(
    joints: &[u8],
    weights: &[u8],
    row: &VertexSkin,
    slots: Option<&[usize]>,
) -> Result<(), String> {
    for (slot, (&joint, &weight)) in row.joints.iter().zip(&row.weights).enumerate() {
        let local = u16::from_le_bytes(
            joints[slot * 2..slot * 2 + 2]
                .try_into()
                .expect("已核对关节宽度"),
        ) as usize;
        let actual = f32::from_le_bytes(
            weights[slot * 4..slot * 4 + 4]
                .try_into()
                .expect("已核对权重宽度"),
        );
        let expected = slots.map_or(joint, |slots| slots[joint]);
        if actual.to_bits() != weight.to_bits() || weight > 0.0 && local != expected {
            return Err("Blender 重排后的顶点影响未对应原作者关节".into());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "rigging_blender_partition_tests.rs"]
mod tests;
