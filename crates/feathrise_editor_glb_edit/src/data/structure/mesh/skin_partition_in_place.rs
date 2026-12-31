//! 分片拓扑不变时更新权重与局部关节表，保留外部引用的标准 GLB 资源下标。

use super::{
    AppendBuffer, GlbAuthorSkinParts, GlbSkinPart, GlbSkinParts, GlbSkinPartition, GlbStructure, GlbWideWeights, active,
    binding, fields::{self, mapped}, index_field, index_value, list, metadata, object_at,
    topology::SourceTopology, write_partition_skin, write_partition_weights,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::atomic::AtomicBool,
};

#[derive(Default)]
struct Claims {
    meshes: BTreeMap<usize, usize>,
    skins: BTreeMap<usize, usize>,
    accessors: BTreeMap<usize, usize>,
    inverse_accessors: BTreeMap<usize, usize>,
    detached: BTreeSet<usize>,
    position_start: Option<usize>,
    views: BTreeMap<usize, Vec<usize>>,
    skin_joints: BTreeMap<usize, Value>,
    appended_views: Vec<Value>,
    inverse_views: BTreeMap<usize, (usize, usize)>,
}

impl Claims {
    fn accessor(&self, index: usize) -> bool {
        self.accessors.contains_key(&index) || self.inverse_accessors.contains_key(&index)
            || self.detached.contains(&index) || self.position_start.is_some_and(|start| index >= start)
    }
}

impl GlbStructure {
    /// 复用分片写入的引用和区间检查。新位置仅能被 POSITION 使用，旧位置应已无人引用。
    pub(in crate::data::structure) fn detached_position_views(&self, slots: &[(usize, usize)], first: usize,
        cancel: &AtomicBool) -> Result<bool, String> {
        let mut claims = Claims { position_start: Some(first), ..Default::default() };
        for &(accessor, view) in slots {
            if !claims.detached.insert(accessor) || claims.views.insert(view, vec![accessor]).is_some() {
                return Ok(false);
            }
        }
        exclusive(self, &claims, &BTreeSet::new(), cancel)
    }
}

/// 返回 None 表示无法证明原位更新安全；成功时返回完整候选，源数据始终不被中途修改。
pub(super) fn try_replace(
    source: &GlbStructure,
    authored: &GlbSkinParts<'_>,
    requested: &[GlbSkinPartition<'_>],
    cancel: &AtomicBool,
) -> Result<Option<GlbStructure>, String> {
    active(cancel)?;
    if requested.is_empty() || source.json.pointer("/buffers/0/uri").is_some() {
        return Ok(None);
    }
    let entries = metadata::entries(&source.json)?.iter().map(|entry| Ok((index_field(entry, "node")?, entry)))
        .collect::<Result<BTreeMap<_, _>, String>>()?;
    if requested.iter().any(|partition| !authored.nodes.contains_key(&partition.node)) {
        return Ok(None);
    }

    let mut roots = BTreeSet::new();
    for partition in requested {
        if !roots.insert(partition.node) { return Err("同一作者节点重复申请权重写入".into()); }
        if !same_layout(source, &authored.nodes[&partition.node], partition, cancel)? {
            return Ok(None);
        }
    }
    let mut claims = Claims::default();
    let mut binary = AppendBuffer::from_structure(source, &source.json, Some(cancel))?.bytes;
    for partition in requested {
        if !stage_partition(source, entries[&partition.node], &authored.nodes[&partition.node],
            partition, &mut binary, &mut claims, cancel)?
        {
            return Ok(None);
        }
    }
    if !exclusive(source, &claims, &roots, cancel)? { return Ok(None); }

    // 指纹在候选副本上重封；最后再次通过完整语义核验后才发布，取消不会留下半份权重。
    let mut staged = source.clone();
    if !claims.appended_views.is_empty() {
        staged.json["buffers"][0]["byteLength"] = json!(binary.len());
        staged.json["bufferViews"].as_array_mut().ok_or("GLB 缺少缓冲视图表")?
            .extend(claims.appended_views.iter().cloned());
        for (accessor, (view, count)) in &claims.inverse_views {
            staged.json["accessors"][*accessor]["bufferView"] = json!(view);
            staged.json["accessors"][*accessor]["count"] = json!(count);
        }
    }
    staged.binary = binary.into();
    staged.geometry.clear();
    for (skin, joints) in &claims.skin_joints {
        staged.json["skins"][*skin]["joints"] = joints.clone();
    }
    let mut fingerprints = BTreeMap::new();
    for root in roots {
        fingerprints.insert(root, metadata::fingerprint(&staged, entries[&root], cancel)?);
    }
    let entries = staged.json["extensions"][metadata::EXTENSION]["nodes"].as_array_mut()
        .ok_or("已验证的作者分组列表不再存在")?;
    for entry in entries {
        active(cancel)?;
        if let Some(fingerprint) = fingerprints.remove(&index_field(entry, "node")?) {
            entry["fingerprint"] = json!(fingerprint);
        }
    }
    staged.author_skin_parts(cancel)?;
    active(cancel)?;
    Ok(Some(staged))
}

/// 不复制 BIN 即可排除新分组和重拓扑，并验证作者逆绑定来自同一冻结快照。
fn same_layout(source: &GlbStructure, author: &GlbAuthorSkinParts<'_>,
    requested: &GlbSkinPartition<'_>, cancel: &AtomicBool) -> Result<bool, String> {
    if (author.mesh, author.skin) != (requested.mesh, requested.skin)
        || author.parts.len() != requested.parts.len() || author.weights.len() != requested.weights.len()
    {
        return Ok(false);
    }
    let author_skin = object_at(&source.json, "skins", author.skin)?;
    binding::verify_author_matrices(source, author_skin, requested.inverse_bindposes, cancel)?;
    let mut primitives = BTreeSet::new();
    for &weights in requested.weights {
        active(cancel)?;
        let Some(old) = author.weights.get(&weights.primitive) else { return Ok(false); };
        if (old.count, old.influence_sets) != (weights.count, weights.influence_sets)
            || !primitives.insert(weights.primitive)
        {
            return Ok(false);
        }
        weights.slots()?;
    }
    for (old, part) in author.parts.iter().zip(requested.parts) {
        active(cancel)?;
        if old.primitive != part.primitive
            || !same_mapping(old.vertices, part.vertices.iter().map(|&v| v as usize), cancel)?
            || !same_mapping(old.elements, part.elements.iter().copied(), cancel)?
        {
            return Ok(false);
        }
        let mesh = object_at(&source.json, "meshes", old.mesh)?;
        let [primitive] = list(mesh, "primitives")? else { return Ok(false); };
        let topology = SourceTopology::read(source, primitive, part.vertices.len(), cancel)?;
        let mode = primitive.get("mode").map(index_value).transpose()?.unwrap_or(4);
        if mode != part.mode as usize || topology.index_count() != part.indices.len() { return Ok(false); }
        for (index, &vertex) in part.indices.iter().enumerate() {
            if index % 4096 == 0 { active(cancel)?; }
            if topology.index(index)? != vertex { return Ok(false); }
        }
    }
    Ok(true)
}

fn stage_partition(
    source: &GlbStructure,
    entry: &Value,
    author: &GlbAuthorSkinParts<'_>,
    requested: &GlbSkinPartition<'_>,
    binary: &mut Vec<u8>,
    claims: &mut Claims,
    cancel: &AtomicBool,
) -> Result<bool, String> {
    let rows = requested.weights.iter().map(|&weights| (weights.primitive, weights)).collect::<BTreeMap<_, _>>();
    for row in list(entry, "weights")? {
        active(cancel)?;
        let primitive = index_field(row, "primitive")?;
        if !stage_view(source, binary, claims, index_field(row, "view")?, Vec::new(), rows[&primitive].bytes, false, cancel)? {
            return Ok(false);
        }
    }
    for (old, part) in author.parts.iter().zip(requested.parts) {
        active(cancel)?;
        let mesh = object_at(&source.json, "meshes", old.mesh)?;
        let [primitive] = list(mesh, "primitives")? else { return Ok(false); };
        if claims.meshes.insert(old.mesh, old.node).is_some() || claims.skins.insert(old.skin, old.node).is_some() {
            return Ok(false);
        }
        if !stage_piece_skin(source, binary, claims, author.skin, old.skin, part,
            requested.inverse_bindposes, cancel)? { return Ok(false); }
        let weights = rows[&part.primitive];
        if !stage_piece_weights(source, binary, claims, old.mesh, primitive, part, weights, cancel)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn stage_piece_skin(source: &GlbStructure, binary: &mut Vec<u8>, claims: &mut Claims,
    author: usize, skin: usize, part: &GlbSkinPart<'_>, inverse: &[bevy::prelude::Mat4],
    cancel: &AtomicBool) -> Result<bool, String> {
    let author_skin = object_at(&source.json, "skins", author)?;
    let original = object_at(&source.json, "skins", skin)?;
    let author_joints = list(author_skin, "joints")?;
    let old_joints = list(original, "joints")?;
    if old_joints.len() == part.joints.len() && old_joints.iter().zip(part.joints)
        .all(|(old, &slot)| author_joints.get(slot) == Some(old)) { return Ok(true); }

    // 分片边界未变时复用既有 skin 和节点身份，关节表与逆绑定必须作为一份事务一起替换。
    let mut definitions = json!({});
    let mut encoded = Vec::new();
    let replacement = write_partition_skin(&mut definitions, &mut encoded, author_skin,
        author_joints, inverse, part.joints, cancel)?;
    let replacement = object_at(&definitions, "skins", replacement)?;
    match (original.get("inverseBindMatrices"), replacement.get("inverseBindMatrices")) {
        (None, None) => {}
        (Some(old), Some(new)) => {
            let old = index_value(old)?;
            let new = index_value(new)?;
            let old_accessor = object_at(&source.json, "accessors", old)?;
            let new_accessor = object_at(&definitions, "accessors", new)?;
            let old_view = index_field(old_accessor, "bufferView")?;
            let new_view = index_field(new_accessor, "bufferView")?;
            if fields::same_properties(old_accessor, new_accessor, &["bufferView", "count"]).is_err()
                || fields::same_properties(object_at(&source.json, "bufferViews", old_view)?,
                    object_at(&definitions, "bufferViews", new_view)?, &["byteOffset", "byteLength"]).is_err()
                || claims.inverse_accessors.insert(old, skin).is_some()
            { return Ok(false); }
            let definition = object_at(&definitions, "bufferViews", new_view)?;
            let range = byte_range(definition)?;
            let bytes = &encoded[range];
            let count = index_field(new_accessor, "count")?;
            if count <= index_field(old_accessor, "count")? {
                // 原矩阵缓冲较大时只改有效前缀，保留访问器容量及其身份。
                if !stage_view(source, binary, claims, old_view, vec![old], bytes, true, cancel)? {
                    return Ok(false);
                }
            } else {
                // 增长时保留旧 bufferView 和字节供外部引用，原访问器指向新增的完整矩阵。
                let view = stage_appended_view(source, binary, claims, definition, bytes, cancel)?;
                claims.inverse_views.insert(old, (view, count));
            }
        }
        _ => return Ok(false),
    }
    claims.skin_joints.insert(skin, replacement["joints"].clone());
    Ok(true)
}

fn same_mapping(bytes: &[u8], indices: impl ExactSizeIterator<Item = usize>, cancel: &AtomicBool) -> Result<bool, String> {
    if indices.len().checked_mul(4) != Some(bytes.len()) { return Ok(false); }
    for (index, expected) in indices.enumerate() {
        if index % 4096 == 0 { active(cancel)?; }
        if mapped(bytes, index)? as usize != expected { return Ok(false); }
    }
    Ok(true)
}

fn stage_piece_weights(
    source: &GlbStructure,
    binary: &mut [u8],
    claims: &mut Claims,
    mesh: usize,
    primitive: &Value,
    part: &GlbSkinPart<'_>,
    weights: GlbWideWeights<'_>,
    cancel: &AtomicBool,
) -> Result<bool, String> {
    // 与普通分组共用同一编码器，装入临时视图，保持原位写入的真实槽值与权重规则一致。
    let mut definitions = json!({});
    let mut attributes = json!({});
    let mut encoded = Vec::new();
    write_partition_weights(&mut definitions, &mut encoded, &mut attributes, part, weights, weights.slots()?, cancel)?;
    for set in 0..weights.influence_sets {
        let names = [format!("JOINTS_{set}"), format!("WEIGHTS_{set}")];
        let mut expected_accessors = Vec::with_capacity(2);
        let mut view = None;
        for name in &names {
            let old = index_field(&primitive["attributes"], name)?;
            let old_definition = object_at(&source.json, "accessors", old)?;
            let new = object_at(&definitions, "accessors", index_field(&attributes, name)?)?;
            let old_view = index_field(old_definition, "bufferView")?;
            if view.is_some_and(|view| view != old_view)
                || fields::same_properties(old_definition, new, &["bufferView"]).is_err()
                || claims.accessors.insert(old, mesh).is_some()
            {
                return Ok(false);
            }
            view = Some(old_view);
            expected_accessors.push(old);
        }
        let view = view.expect("一个影响组有两个访问器");
        let expected = object_at(&definitions, "bufferViews", set)?;
        let old = object_at(&source.json, "bufferViews", view)?;
        if fields::same_properties(old, expected, &["byteOffset"]).is_err() { return Ok(false); }
        let range = byte_range(expected)?;
        if !stage_view(source, binary, claims, view, expected_accessors, &encoded[range], false, cancel)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn stage_view(
    source: &GlbStructure, binary: &mut [u8], claims: &mut Claims, view: usize,
    accessors: Vec<usize>, bytes: &[u8], allow_prefix: bool, cancel: &AtomicBool,
) -> Result<bool, String> {
    let definition = object_at(&source.json, "bufferViews", view)?;
    if index_field(definition, "buffer")? != 0 || definition.get("extensions").is_some()
        || claims.views.insert(view, accessors).is_some()
    {
        return Ok(false);
    }
    let range = byte_range(definition)?;
    let length = index_field(object_at(&source.json, "buffers", 0)?, "byteLength")?;
    if (!allow_prefix && range.len() != bytes.len()) || bytes.len() > range.len()
        || range.end > length.min(binary.len()) { return Ok(false); }
    for (target, source) in binary[range.start..range.start + bytes.len()].chunks_mut(1024 * 1024)
        .zip(bytes.chunks(1024 * 1024)) {
        active(cancel)?;
        target.copy_from_slice(source);
    }
    Ok(true)
}

fn stage_appended_view(source: &GlbStructure, binary: &mut Vec<u8>, claims: &mut Claims,
    definition: &Value, bytes: &[u8], cancel: &AtomicBool) -> Result<usize, String> {
    let padding = (4 - binary.len() % 4) % 4;
    let start = binary.len().checked_add(padding).ok_or("逆绑定缓冲偏移溢出")?;
    let end = start.checked_add(bytes.len()).ok_or("逆绑定缓冲长度溢出")?;
    u32::try_from(end).map_err(|_| "GLB 缓冲超过 4 GiB")?;
    binary.try_reserve(padding + bytes.len()).map_err(|_| "无法分配逆绑定缓冲")?;
    binary.resize(start, 0);
    for block in bytes.chunks(1024 * 1024) {
        active(cancel)?;
        binary.extend_from_slice(block);
    }
    let index = list(&source.json, "bufferViews")?.len().checked_add(claims.appended_views.len())
        .ok_or("逆绑定缓冲视图索引溢出")?;
    let mut view = definition.clone();
    view["byteOffset"] = json!(start);
    claims.appended_views.push(view);
    Ok(index)
}

fn byte_range(view: &Value) -> Result<Range<usize>, String> {
    let first = view.get("byteOffset").map(index_value).transpose()?.unwrap_or(0);
    let end = first.checked_add(index_field(view, "byteLength")?).ok_or("原位权重缓冲范围溢出")?;
    Ok(first..end)
}

fn exclusive(source: &GlbStructure, claims: &Claims, roots: &BTreeSet<usize>, cancel: &AtomicBool) -> Result<bool, String> {
    let json = &source.json;
    for (index, node) in list(json, "nodes")?.iter().enumerate() {
        if index % 4096 == 0 { active(cancel)?; }
        for (key, owners) in [("mesh", &claims.meshes), ("skin", &claims.skins)] {
            if let Some(id) = node.get(key).map(index_value).transpose()?
                && owners.get(&id).is_some_and(|&owner| owner != index)
            {
                return Ok(false);
            }
        }
        if let Some(attributes) = node.pointer("/extensions/EXT_mesh_gpu_instancing/attributes") {
            for value in attributes.as_object().ok_or("实例属性描述无效")?.values() {
                if claims.accessor(index_value(value)?) { return Ok(false); }
            }
        }
    }
    for (id, access) in list(json, "accessors")?.iter().enumerate() {
        if id % 256 == 0 { active(cancel)?; }
        if let Some(view) = access.get("bufferView").map(index_value).transpose()?
            && claims.views.get(&view).is_some_and(|allowed| !allowed.contains(&id))
        {
            return Ok(false);
        }
        for pointer in ["/sparse/indices/bufferView", "/sparse/values/bufferView"] {
            if let Some(view) = access.pointer(pointer).map(index_value).transpose()?
                && claims.views.contains_key(&view)
            {
                return Ok(false);
            }
        }
    }
    for (id, mesh) in list(json, "meshes")?.iter().enumerate() {
        active(cancel)?;
        // 隐藏的基网格也持有真实访问器，不能把它引用的权重缓冲当作独占资源。
        let base = &mesh["extras"][super::super::modifiers::KEY]["base"];
        for primitive in list(mesh, "primitives")?.iter().chain(list(base, "primitives")?) {
            let fields = primitive["attributes"].as_object().ok_or("图元属性无效")?;
            for (name, value) in fields {
                let index = index_value(value)?;
                if claims.inverse_accessors.contains_key(&index) || claims.detached.contains(&index)
                    || (name != "POSITION" && claims.position_start.is_some_and(|start| index >= start))
                { return Ok(false); }
                if let Some(&owner) = claims.accessors.get(&index)
                    && (owner != id || !(name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_")))
                {
                    return Ok(false);
                }
            }
            if let Some(index) = primitive.get("indices").map(index_value).transpose()?
                && claims.accessor(index)
            {
                return Ok(false);
            }
            for target in list(primitive, "targets")? {
                for value in target.as_object().ok_or("形态属性无效")?.values() {
                    if claims.accessor(index_value(value)?) { return Ok(false); }
                }
            }
            if let Some(view) = primitive.pointer("/extensions/KHR_draco_mesh_compression/bufferView").map(index_value).transpose()?
                && claims.views.contains_key(&view)
            {
                return Ok(false);
            }
        }
    }
    for (id, skin) in list(json, "skins")?.iter().enumerate() {
        active(cancel)?;
        if let Some(inverse) = skin.get("inverseBindMatrices").map(index_value).transpose()?
            && (claims.accessors.contains_key(&inverse) || claims.detached.contains(&inverse)
                || claims.position_start.is_some_and(|start| inverse >= start)
                || claims.inverse_accessors.get(&inverse).is_some_and(|&owner| owner != id))
        {
            return Ok(false);
        }
    }
    for image in list(json, "images")? {
        if let Some(view) = image.get("bufferView").map(index_value).transpose()?
            && claims.views.contains_key(&view)
        {
            return Ok(false);
        }
    }
    for animation in list(json, "animations")? {
        active(cancel)?;
        for sampler in list(animation, "samplers")? {
            if claims.accessor(index_field(sampler, "input")?)
                || claims.accessor(index_field(sampler, "output")?)
            {
                return Ok(false);
            }
        }
    }
    for entry in metadata::entries(json)? {
        active(cancel)?;
        if !roots.contains(&index_field(entry, "node")?) {
            if claims.meshes.contains_key(&index_field(entry, "mesh")?)
                || claims.skins.contains_key(&index_field(entry, "skin")?)
            {
                return Ok(false);
            }
            for row in list(entry, "weights")? {
                if claims.views.contains_key(&index_field(row, "view")?) { return Ok(false); }
            }
        }
        for part in list(entry, "parts")? {
            if claims.views.contains_key(&index_field(part, "vertexMap")?)
                || claims.views.contains_key(&index_field(part, "elementMap")?)
            {
                return Ok(false);
            }
        }
    }
    disjoint_byte_ranges(json, claims, cancel)
}

fn disjoint_byte_ranges(json: &Value, claims: &Claims, cancel: &AtomicBool) -> Result<bool, String> {
    let mut ranges = Vec::new();
    for (id, view) in list(json, "bufferViews")?.iter().enumerate() {
        if id % 256 == 0 { active(cancel)?; }
        if index_field(view, "buffer")? == 0 {
            ranges.push((byte_range(view)?, claims.views.contains_key(&id)));
        }
        for extension in ["/extensions/EXT_meshopt_compression", "/extensions/KHR_meshopt_compression"] {
            if let Some(compressed) = view.pointer(extension) && index_field(compressed, "buffer")? == 0 {
                ranges.push((byte_range(compressed)?, false));
            }
        }
    }
    ranges.sort_unstable_by_key(|(range, _)| range.start);
    let (mut any_end, mut modified_end) = (0, 0);
    for (index, (range, modified)) in ranges.into_iter().enumerate() {
        if index % 4096 == 0 { active(cancel)?; }
        if range.is_empty() { continue; }
        if range.start < if modified { any_end } else { modified_end } { return Ok(false); }
        any_end = any_end.max(range.end);
        if modified { modified_end = modified_end.max(range.end); }
    }
    Ok(true)
}
