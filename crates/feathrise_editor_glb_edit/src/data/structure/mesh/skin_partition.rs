//! 将公共关节分组写成标准 glTF，并保留可重新编辑的原始图元。

#[path = "skin_partition_metadata.rs"]
mod metadata;
#[path = "skin_partition_reclaim.rs"]
mod reclaim;
#[path = "skin_partition_topology.rs"]
mod topology;
#[path = "skin_partition_fields.rs"]
mod fields;
#[path = "skin_partition_binding.rs"]
mod binding;
#[path = "skin_partition_references.rs"]
mod references;
#[path = "skin_partition_recovery.rs"]
mod recovery;
#[path = "skin_partition_in_place.rs"]
mod in_place;
#[path = "skin_partition_geometry.rs"]
mod geometry;
#[path = "skin_partition_edit.rs"]
mod edit;
pub use metadata::{GlbAuthorSkinParts, GlbAuthoringNode, GlbAuthoringView, GlbSkinPartSource, GlbSkinParts};

use super::{
    GlbStructure, accessor::AttributeData, append_indices, index_field, index_value, list,
    object_at, push,
};
use crate::data::{structure::pointer_node, writer::AppendBuffer};
use bevy::prelude::Mat4;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, atomic::{AtomicBool, Ordering}},
};

/// 一份图元的完整作者权重。每行先存所有 u32 关节槽，后存对应 f32 权重，均为小端。
#[derive(Clone, Copy)]
pub struct GlbWideWeights<'a> {
    pub primitive: usize,
    pub count: usize,
    pub influence_sets: usize,
    pub bytes: &'a [u8],
}

/// 公共分组算法输出的一份绘制片。局部索引与源顶点、图元、关节的对应有明确方向。
pub struct GlbSkinPart<'a> {
    pub primitive: usize,
    pub mode: u32,
    pub vertices: &'a [u32],
    pub indices: &'a [u32],
    pub elements: &'a [usize],
    pub joints: &'a [usize],
    pub local_joints: &'a [u16],
}

/// 一个作者节点的完整绑定和按原图元顺序排列的绘制片。
pub struct GlbSkinPartition<'a> {
    pub node: usize,
    pub mesh: usize,
    pub skin: usize,
    pub inverse_bindposes: &'a [Mat4],
    pub weights: &'a [GlbWideWeights<'a>],
    pub parts: &'a [GlbSkinPart<'a>],
}

fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("蒙皮分组已取消".into())
    } else {
        Ok(())
    }
}

impl<'a> GlbWideWeights<'a> {
    fn slots(self) -> Result<usize, String> {
        let slots = self
            .influence_sets
            .checked_mul(4)
            .ok_or("关节影响槽数量溢出")?;
        if slots == 0
            || self.count == 0
            || self
                .count
                .checked_mul(slots)
                .and_then(|len| len.checked_mul(8))
                != Some(self.bytes.len())
        {
            return Err("作者权重分组或字节长度无效".into());
        }
        Ok(slots)
    }

    fn row(self, vertex: u32, slots: usize) -> Result<(&'a [u8], &'a [u8]), String> {
        let width = slots * 8;
        let row = self
            .bytes
            .chunks_exact(width)
            .nth(vertex as usize)
            .ok_or("分组源顶点越界")?;
        Ok(row.split_at(slots * 4))
    }
}

struct SourceAttribute {
    name: String,
    accessor: usize,
    data: AttributeData,
    bounds: bool,
}

struct SourcePrimitive<'a> {
    original: &'a Value,
    attributes: Vec<SourceAttribute>,
    targets: Vec<Vec<SourceAttribute>>,
    mode: u32,
    elements: usize,
    topology: topology::SourceTopology,
}

impl GlbStructure {
    /// 新绑骨的候选已经持有 JSON、内嵌 BIN 与新增逆绑定。直接使用这些载荷，
    /// 无需先写出一份未分片的 GLB。调用方继续负责原容器的未知尾部块。
    pub fn partition_new_embedded_skins(
        json: Value,
        original: &[u8],
        additions: &[u8],
        partitions: &[GlbSkinPartition<'_>],
        cancel: &AtomicBool,
    ) -> Result<(Value, Arc<[u8]>), String> {
        let [buffer] = list(&json, "buffers")? else {
            return Err("新绑骨分片需要一个内嵌 BIN".into());
        };
        let length = original.len().checked_add(additions.len())
            .filter(|&len| u32::try_from(len).is_ok())
            .ok_or("新绑骨分片超出 GLB 缓冲长度")?;
        if buffer.get("uri").is_some() || index_field(buffer, "byteLength")? != length {
            return Err("新绑骨分片的内嵌 BIN 长度不一致".into());
        }
        active(cancel)?;
        let mut binary = Vec::new();
        binary.try_reserve_exact(length).map_err(|_| "无法分配新绑骨分片的源缓冲")?;
        for block in original.chunks(1024 * 1024).chain(additions.chunks(1024 * 1024)) {
            active(cancel)?;
            binary.extend_from_slice(block);
        }
        let mut source = Self {
            json,
            chunks: Vec::new(),
            binary: binary.into(),
            geometry: Vec::new(),
            buffers: vec![None],
            external: Arc::default(),
        };
        source.replace_partitioned_skin_weights(partitions, cancel)?;
        Ok((source.json, source.binary))
    }

    /// 在后台为受影响节点生成 glTF 分片。只有全部片、作者数据与现有文件校验成功时才采用。
    pub fn replace_partitioned_skin_weights(
        &mut self,
        partitions: &[GlbSkinPartition<'_>],
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        active(cancel)?;
        // 分片可以原位写权重，不经过普通网格发布。先验证作者来源再进入两个分支。
        for partition in partitions {
            active(cancel)?;
            Self::check_mesh_modifier_write(object_at(&self.json, "meshes", partition.mesh)?)?;
        }
        let staged = {
            // 同映射优先保留所有标准资源身份，不能依赖解析外部应用自定义引用的编码。
            let authored = self.author_skin_parts(cancel)?;
            in_place::try_replace(self, &authored, partitions, cancel)?
        };
        if let Some(staged) = staged {
            return self.publish_partition_weights(staged, partitions);
        }
        let mut metadata = metadata::Writer::from_verified(self)?;
        metadata.protect_retired_extras(&self.json, partitions.iter().map(|p| p.node), cancel)?;
        let mut draft = self.json.clone();
        let mut seen = HashSet::new();
        for partition in partitions {
            active(cancel)?;
            if !seen.insert(partition.node) {
                return Err("同一作者节点重复申请蒙皮分组".into());
            }
            metadata.restore_node(&mut draft, partition.node, partition.mesh, partition.skin)?;
        }
        let tail = metadata.reclaim(&mut draft, self.binary_len(), cancel)?;
        let mut output = AppendBuffer::from_structure(self, &draft, Some(cancel))?;
        output.bytes.truncate(tail);
        for partition in partitions {
            active(cancel)?;
            self.write_partition(&mut draft, &mut output, &mut metadata, partition, cancel)?;
        }
        active(cancel)?;
        let staged = metadata.finish(self, draft, output, cancel)?;
        self.publish_partition_weights(staged, partitions)
    }

    fn publish_partition_weights(&mut self, mut staged: Self, partitions: &[GlbSkinPartition<'_>]) -> Result<(), String> {
        // 权重和逆绑定也在场景摘要覆盖的 BIN 中，不能因调权使其他对象的内置配方失效。
        if let Some(first) = partitions.first()
            && let Some((marker, hash)) = self.native_scene_hash(&staged, first.node)? {
            staged.set_node_extra(marker, "feathrise_geometry_hash", Some(hash))?;
        }
        *self = staged;
        Ok(())
    }

    fn write_partition(
        &self,
        draft: &mut Value,
        output: &mut AppendBuffer,
        metadata: &mut metadata::Writer,
        partition: &GlbSkinPartition<'_>,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let allocation = reclaim::AllocationStart::capture(draft, output.bytes.len(), cancel)?;
        let root = object_at(draft, "nodes", partition.node)?;
        if index_field(root, "mesh")? != partition.mesh
            || index_field(root, "skin")? != partition.skin
        {
            return Err("分组的作者节点、网格或蒙皮已换代".into());
        }
        if root
            .pointer("/extensions/EXT_mesh_gpu_instancing")
            .is_some()
        {
            return Err("源节点的 GPU 实例扩展需要同时分组每个实例".into());
        }
        let root_weights = root.get("weights").cloned();
        let source_mesh = object_at(&self.json, "meshes", partition.mesh)?;
        let source_skin = object_at(&self.json, "skins", partition.skin)?;
        require_known_extensions(source_mesh, &[])?;
        require_known_extensions(source_skin, &[])?;
        let primitives = list(source_mesh, "primitives")?;
        let source_joints = list(source_skin, "joints")?;
        if source_joints.len() != partition.inverse_bindposes.len()
            || partition.parts.is_empty()
            || partition.weights.len() != primitives.len()
        {
            return Err("作者蒙皮、逆绑定或图元输入不完整".into());
        }
        binding::verify_author_matrices(self, source_skin, partition.inverse_bindposes, cancel)?;
        for (slot, joint) in source_joints.iter().enumerate() {
            if slot % 4096 == 0 {
                active(cancel)?;
            }
            let node = index_value(joint)?;
            u32::try_from(node).map_err(|_| "作者关节节点索引超出 GLB 可表示范围")?;
            object_at(&self.json, "nodes", node)?;
        }

        let weights = partition
            .weights
            .iter()
            .map(|rows| Ok((rows.primitive, (*rows, rows.slots()?))))
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        if weights.len() != primitives.len() || weights.keys().copied().ne(0..primitives.len()) {
            return Err("作者权重图元不连续或重复".into());
        }
        let mut author_rows = Vec::new();
        let mut pieces = Vec::new();
        for (&primitive, &(rows, _)) in &weights {
            active(cancel)?;
            let data = append_view(draft, &mut output.bytes, rows.bytes)?;
            author_rows.push(json!({"primitive": primitive, "count": rows.count,
                "sets": rows.influence_sets, "view": data}));
        }

        let mut current = None;
        let mut next_primitive = 0usize;
        let mut next_element = 0usize;
        let weight_channels = weight_channels(draft, partition.node)?;
        for (ordinal, part) in partition.parts.iter().enumerate() {
            active(cancel)?;
            if part.primitive != next_primitive {
                return Err("分组缺少源图元或改变了源图元顺序".into());
            }
            let &(rows, slots) = weights
                .get(&part.primitive)
                .ok_or("分组引用未知的作者图元")?;
            if current
                .as_ref()
                .is_none_or(|(primitive, _)| *primitive != part.primitive)
            {
                let original = &primitives[part.primitive];
                current = Some((
                    part.primitive,
                    self.partition_attributes(original, rows, cancel)?,
                ));
            }
            let (_, attributes) = current.as_ref().expect("分组图元的完整属性已经准备");
            let width = match attributes.mode {
                0 => 1,
                1 => 2,
                _ => 3,
            };
            if part.mode != attributes.mode
                || part.indices.is_empty()
                || part.indices.len() % width != 0
                || part.indices.len() / width != part.elements.len()
            {
                return Err("分片局部索引与作者拓扑不一致".into());
            }
            let end = next_element
                .checked_add(part.elements.len())
                .ok_or("源图元数量溢出")?;
            if end > attributes.elements || part.elements.iter().copied().ne(next_element..end) {
                return Err("分片缺少、重复或改序了作者基本图元".into());
            }
            // 不能只确认局部索引没越界：每个实际绘制角都必须对应同一作者基本元。
            attributes.topology.verify_piece(next_element, part.elements.len(), part.vertices.len(),
                part.indices.len(),
                |local| part.vertices.get(local).copied().ok_or_else(|| "分片顶点映射越界".into()),
                |corner| part.indices.get(corner).copied().ok_or_else(|| "分片索引越界".into()), cancel)?;
            next_element = end;
            if next_element == attributes.elements {
                next_primitive += 1;
                next_element = 0;
            }
            let part_mesh = self.write_partition_mesh(
                draft,
                &mut output.bytes,
                source_mesh,
                part,
                attributes,
                rows,
                slots,
                cancel,
            )?;
            let part_skin = write_partition_skin(
                draft,
                &mut output.bytes,
                source_skin,
                source_joints,
                partition.inverse_bindposes,
                part.joints,
                cancel,
            )?;
            let node = if ordinal == 0 {
                let root = &mut draft["nodes"][partition.node];
                root["mesh"] = json!(part_mesh);
                root["skin"] = json!(part_skin);
                partition.node
            } else {
                let node = list(draft, "nodes")?.len();
                let mut child = json!({"mesh": part_mesh, "skin": part_skin});
                if let Some(weights) = root_weights.as_ref() {
                    child["weights"] = weights.clone();
                }
                push(draft, "nodes", child);
                let root = &mut draft["nodes"][partition.node];
                if root.get("children").is_none() {
                    root["children"] = json!([]);
                }
                root["children"]
                    .as_array_mut()
                    .ok_or("原作者节点的子节点列表无效")?
                    .push(json!(node));
                copy_weight_channels(draft, &weight_channels, node, cancel)?;
                node
            };
            let vertices = append_mapping(
                draft,
                &mut output.bytes,
                part.vertices.iter().copied().map(Ok),
                cancel,
            )?;
            let elements = append_mapping(
                draft,
                &mut output.bytes,
                part.elements.iter().map(|&index| {
                    u32::try_from(index).map_err(|_| "源基本图元索引超出 GLB 可表示范围")
                }),
                cancel,
            )?;
            pieces.push(json!({"node": node, "mesh": part_mesh, "skin": part_skin,
                "primitive": part.primitive, "vertexMap": vertices, "elementMap": elements}));
        }
        if next_primitive != primitives.len() {
            return Err("分组没有覆盖所有源图元".into());
        }
        let allocation = allocation.map(|allocation| allocation.end(draft, output.bytes.len())).transpose()?;
        metadata.add(partition, author_rows, pieces, allocation)
    }

    fn partition_attributes<'a>(
        &self,
        primitive: &'a Value,
        rows: GlbWideWeights<'_>,
        cancel: &AtomicBool,
    ) -> Result<SourcePrimitive<'a>, String> {
        require_known_extensions(primitive, &["KHR_materials_variants"])?;
        let attributes = primitive
            .get("attributes")
            .and_then(Value::as_object)
            .ok_or("源图元缺少属性")?;
        let original_skin_fields = attributes.keys()
            .filter(|key| key.starts_with("JOINTS_") || key.starts_with("WEIGHTS_")).count();
        // 新绑骨的保留网格只有原几何，完整作者权重来自宽关节行；实际绘制片仍必须有标准蒙皮属性。
        // 调权或新顶点插值可能需要增加影响组。原窄表只提供历史来源，不能据此截断宽表。
        if !attributes.contains_key("POSITION")
            || original_skin_fields > rows.influence_sets * 2 || original_skin_fields % 2 != 0
            || !(0..original_skin_fields / 2).all(|set| {
                    attributes.contains_key(&format!("JOINTS_{set}"))
                        && attributes.contains_key(&format!("WEIGHTS_{set}"))
                })
        {
            return Err("作者权重未覆盖源图元的所有影响组".into());
        }
        let mut base = Vec::new();
        for (name, index) in attributes {
            active(cancel)?;
            if name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_") {
                continue;
            }
            base.push(self.partition_attribute(name, index, rows.count, cancel)?);
        }
        let mut targets = Vec::new();
        for target in list(primitive, "targets")? {
            active(cancel)?;
            let mut fields = Vec::new();
            for (name, index) in target.as_object().ok_or("原形态目标无效")? {
                fields.push(self.partition_attribute(name, index, rows.count, cancel)?);
            }
            targets.push(fields);
        }
        let topology = topology::SourceTopology::read(self, primitive, rows.count, cancel)?;
        let mode = u32::try_from(topology.output_mode()).map_err(|_| "源图元拓扑无效")?;
        let elements = topology.elements();
        Ok(SourcePrimitive {
            original: primitive,
            attributes: base,
            targets,
            mode,
            elements,
            topology,
        })
    }

    fn partition_attribute(
        &self,
        name: &str,
        index: &Value,
        count: usize,
        cancel: &AtomicBool,
    ) -> Result<SourceAttribute, String> {
        let accessor = index_value(index)?;
        let data = self.read_vertex_accessor_cancellable(accessor, cancel)?;
        if data.count != count {
            return Err(format!("源顶点属性 {name} 的顶点数不一致"));
        }
        let original = object_at(&self.json, "accessors", accessor)?;
        let bounds =
            name == "POSITION" || (original.get("min").is_some() && original.get("max").is_some());
        Ok(SourceAttribute {
            name: name.into(),
            accessor,
            data,
            bounds,
        })
    }

    fn write_partition_mesh(
        &self,
        draft: &mut Value,
        binary: &mut Vec<u8>,
        source_mesh: &Value,
        part: &GlbSkinPart<'_>,
        source: &SourcePrimitive<'_>,
        weights: GlbWideWeights<'_>,
        slots: usize,
        cancel: &AtomicBool,
    ) -> Result<usize, String> {
        let mut primitive = source.original.clone();
        primitive["attributes"] =
            self.partition_vertex_fields(draft, binary, &source.attributes, part.vertices, cancel)?;
        write_partition_weights(
            draft,
            binary,
            &mut primitive["attributes"],
            part,
            weights,
            slots,
            cancel,
        )?;
        if !source.targets.is_empty() {
            primitive["targets"] = Value::Array(
                source
                    .targets
                    .iter()
                    .map(|fields| {
                        self.partition_vertex_fields(draft, binary, fields, part.vertices, cancel)
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            );
        }
        let padding = (4 - binary.len() % 4) % 4;
        binary
            .try_reserve(padding)
            .map_err(|_| "无法分配 GLB 索引对齐空间")?;
        binary.resize(binary.len() + padding, 0);
        primitive["indices"] = json!(append_indices(draft, binary, part.indices)?);
        primitive["mode"] = json!(part.mode);
        let properties = source_mesh.as_object().ok_or("源网格不是 JSON 对象")?;
        let mut mesh = Value::Object(
            properties
                .iter()
                .filter(|(key, _)| *key != "primitives")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        );
        mesh["primitives"] = json!([primitive]);
        let index = list(draft, "meshes")?.len();
        push(draft, "meshes", mesh);
        Ok(index)
    }

    fn partition_vertex_fields(
        &self,
        draft: &mut Value,
        binary: &mut Vec<u8>,
        fields: &[SourceAttribute],
        vertices: &[u32],
        cancel: &AtomicBool,
    ) -> Result<Value, String> {
        let mut attributes = serde_json::Map::new();
        for field in fields {
            active(cancel)?;
            let width = field.data.component_size() * field.data.dimensions;
            let length = vertices
                .len()
                .checked_mul(width)
                .ok_or("片段顶点属性长度溢出")?;
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(length)
                .map_err(|_| "无法分配片段顶点属性")?;
            for (slot, &vertex) in vertices.iter().enumerate() {
                if slot % 4096 == 0 {
                    active(cancel)?;
                }
                bytes.extend_from_slice(field.data.element(vertex as usize)?);
            }
            let accessor = self.append_attribute_cancellable(
                draft,
                binary,
                field.accessor,
                &bytes,
                field.data.component_type,
                field.data.normalized,
                field.data.dimensions,
                vertices.len(),
                field.bounds,
                cancel,
            )?;
            attributes.insert(field.name.clone(), json!(accessor));
        }
        Ok(Value::Object(attributes))
    }
}

fn require_known_extensions(object: &Value, supported: &[&str]) -> Result<(), String> {
    if let Some(value) = object.get("extensions") {
        let extensions = value.as_object().ok_or("扩展不是 JSON 对象")?;
        if let Some(name) = extensions
            .keys()
            .find(|name| !supported.contains(&name.as_str()))
        {
            return Err(format!("图元分组无法安全解释扩展 {name}"));
        }
    }
    Ok(())
}

fn append_view(draft: &mut Value, binary: &mut Vec<u8>, bytes: &[u8]) -> Result<usize, String> {
    let padding = (4 - binary.len() % 4) % 4;
    let start = binary
        .len()
        .checked_add(padding)
        .ok_or("GLB 分组偏移溢出")?;
    start
        .checked_add(bytes.len())
        .and_then(|end| u32::try_from(end).ok())
        .ok_or("GLB 缓冲超过 4 GiB")?;
    binary
        .try_reserve(padding + bytes.len())
        .map_err(|_| "无法分配 GLB 蒙皮数据")?;
    binary.resize(start, 0);
    binary.extend_from_slice(bytes);
    let index = list(draft, "bufferViews")?.len();
    push(
        draft,
        "bufferViews",
        json!({"buffer": 0, "byteOffset": start, "byteLength": bytes.len()}),
    );
    Ok(index)
}

fn append_mapping(
    draft: &mut Value,
    binary: &mut Vec<u8>,
    indices: impl ExactSizeIterator<Item = Result<u32, &'static str>>,
    cancel: &AtomicBool,
) -> Result<usize, String> {
    // 【功能设计】作者宽索引只用于重开映射。glTF 仅允许索引访问器用 UNSIGNED_INT，
    // 因此这里按私有 bufferView 写原始数据，标准渲染完全依赖普通 JOINTS/WEIGHTS。
    let length = indices.len().checked_mul(4).ok_or("分组映射长度溢出")?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| "无法分配作者分组映射")?;
    for (position, index) in indices.enumerate() {
        if position % 4096 == 0 {
            active(cancel)?;
        }
        bytes.extend(index?.to_le_bytes());
    }
    append_view(draft, binary, &bytes)
}

fn write_partition_skin(
    draft: &mut Value,
    binary: &mut Vec<u8>,
    original: &Value,
    source_joints: &[Value],
    inverse_bindposes: &[Mat4],
    joints: &[usize],
    cancel: &AtomicBool,
) -> Result<usize, String> {
    if joints.is_empty() || joints.len() > usize::from(u16::MAX) + 1 {
        return Err("分片局部关节无法用 glTF JOINTS 访问器表示".into());
    }
    let mut local = Vec::new();
    let mut seen = HashSet::new();
    let mut matrix_bytes = Vec::new();
    local
        .try_reserve_exact(joints.len())
        .map_err(|_| "无法分配片段关节列表")?;
    let explicit_inverse = original.get("inverseBindMatrices").is_some();
    if explicit_inverse {
        let length = joints.len().checked_mul(64).ok_or("片段逆绑定矩阵长度溢出")?;
        matrix_bytes
            .try_reserve_exact(length)
            .map_err(|_| "无法分配片段逆绑定矩阵")?;
    }
    for (slot, &author) in joints.iter().enumerate() {
        if slot % 4096 == 0 {
            active(cancel)?;
        }
        if !seen.insert(author) {
            return Err("分组包含重复作者关节".into());
        }
        let node = source_joints.get(author).ok_or("分组作者关节越界")?;
        local.push(node.clone());
        let matrix = inverse_bindposes[author];
        if !matrix.is_finite() || (!explicit_inverse && matrix != Mat4::IDENTITY) {
            return Err("分组逆绑定与原文件不一致".into());
        }
        if explicit_inverse {
            for value in matrix.to_cols_array() {
                matrix_bytes.extend(value.to_le_bytes());
            }
        }
    }
    let mut part_skin = Value::Object(
        original
            .as_object()
            .ok_or("源蒙皮无效")?
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "joints" | "inverseBindMatrices"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    part_skin["joints"] = json!(local);
    if explicit_inverse {
        let view = append_view(draft, binary, &matrix_bytes)?;
        let index = list(draft, "accessors")?.len();
        push(
            draft,
            "accessors",
            json!({"bufferView": view, "componentType": 5126,
            "count": joints.len(), "type": "MAT4"}),
        );
        part_skin["inverseBindMatrices"] = json!(index);
    }
    let index = list(draft, "skins")?.len();
    push(draft, "skins", part_skin);
    Ok(index)
}

fn write_partition_weights(
    draft: &mut Value,
    binary: &mut Vec<u8>,
    attributes: &mut Value,
    part: &GlbSkinPart<'_>,
    weights: GlbWideWeights<'_>,
    slots: usize,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if part.vertices.len().checked_mul(slots) != Some(part.local_joints.len()) {
        return Err("分片局部关节槽数量与源权重不一致".into());
    }
    let length = part
        .vertices
        .len()
        .checked_mul(24)
        .ok_or("片段权重数据长度溢出")?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| "无法分配片段权重数据")?;
    for set in 0..weights.influence_sets {
        active(cancel)?;
        bytes.clear();
        let set_start = set * 4;
        let set_data = set_start * 4..(set_start + 4) * 4;
        for (position, (&source, local)) in part
            .vertices
            .iter()
            .zip(part.local_joints.chunks_exact(slots))
            .enumerate()
        {
            if position % 4096 == 0 {
                active(cancel)?;
            }
            let (source_joints, source_weights) = weights.row(source, slots)?;
            for (relative, &joint) in local[set_start..set_start + 4].iter().enumerate() {
                let offset = (set_start + relative) * 4;
                let weight = f32::from_le_bytes(
                    source_weights[offset..offset + 4]
                        .try_into()
                        .expect("已核验权重格式"),
                );
                let author = u32::from_le_bytes(
                    source_joints[offset..offset + 4]
                        .try_into()
                        .expect("已核验关节格式"),
                );
                if !weight.is_finite()
                    || weight < 0.
                    || usize::from(joint) >= part.joints.len()
                    || (weight > 0. && part.joints[usize::from(joint)] != author as usize)
                {
                    return Err("片段的非零影响与原作者关节不一致".into());
                }
                bytes.extend(joint.to_le_bytes());
            }
            bytes.extend_from_slice(&source_weights[set_data.clone()]);
        }
        let view = append_view(draft, binary, &bytes)?;
        draft["bufferViews"][view]["byteStride"] = json!(24);
        draft["bufferViews"][view]["target"] = json!(34962);
        let joints = list(draft, "accessors")?.len();
        push(
            draft,
            "accessors",
            json!({"bufferView": view, "componentType": 5123,
            "count": part.vertices.len(), "type": "VEC4"}),
        );
        let weights = list(draft, "accessors")?.len();
        push(
            draft,
            "accessors",
            json!({"bufferView": view, "byteOffset": 8, "componentType": 5126,
            "count": part.vertices.len(), "type": "VEC4"}),
        );
        attributes[format!("JOINTS_{set}")] = json!(joints);
        attributes[format!("WEIGHTS_{set}")] = json!(weights);
    }
    Ok(())
}

fn weight_channels(draft: &Value, source: usize) -> Result<Vec<(usize, Value)>, String> {
    let mut result = Vec::new();
    for (index, animation) in list(draft, "animations")?.iter().enumerate() {
        let channels = list(animation, "channels")?;
        if channels.iter().any(|channel| {
            pointer_node(channel).ok().flatten().is_some_and(|(node, path)| {
                node == source && (path == "weights" || path.starts_with("weights/"))
            })
        }) {
            return Err("源形态权重使用动画指针，需先支持将它同步到分片".into());
        }
        if let Some(channel) = channels.iter().find(|channel| {
            channel.pointer("/target/node").and_then(Value::as_u64) == Some(source as u64)
                && channel.pointer("/target/path").and_then(Value::as_str) == Some("weights")
        }) {
            result.push((index, channel.clone()));
        }
    }
    Ok(result)
}

fn copy_weight_channels(
    draft: &mut Value,
    channels: &[(usize, Value)],
    target: usize,
    cancel: &AtomicBool,
) -> Result<(), String> {
    for (animation, channel) in channels {
        active(cancel)?;
        let mut channel = channel.clone();
        channel["target"]["node"] = json!(target);
        draft["animations"][*animation]["channels"]
            .as_array_mut()
            .ok_or("GLB 动画通道无效")?
            .push(channel);
    }
    Ok(())
}
