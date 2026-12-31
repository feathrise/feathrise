//! 标准 glTF 分片的可选作者来源。整组核对成功后才折回原节点及原顶点。

#[cfg(test)]
#[path = "skin_partition_author_tests.rs"]
mod author_tests;
#[cfg(test)]
#[path = "skin_partition_external_tests.rs"]
mod external_tests;
#[cfg(test)]
#[path = "skin_partition_opaque_tests.rs"]
mod opaque_tests;

use super::{
    AppendBuffer, GlbSkinPartition, GlbStructure, GlbWideWeights, active, binding, fields,
    index_field, index_value, json, list, object_at, push, recovery, references, topology, weight_channels,
};
use serde_json::Value;
use bevy::prelude::Vec3;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::AtomicBool,
};

pub(super) const EXTENSION: &str = "FEATHRISE_skin_partitions";
const VERSION: usize = 1;

/// 运行时分片到作者图元的对应关系。映射是无访问器的 u32 小端行。
pub struct GlbSkinPartSource<'a> {
    pub node: usize,
    pub mesh: usize,
    pub skin: usize,
    pub primitive: usize,
    pub vertices: &'a [u8],
    pub elements: &'a [u8],
}

impl GlbSkinPartSource<'_> {
    /// 一个实际绘制顶点对应唯一作者顶点；映射随同一冻结文件失效。
    pub fn author_vertex(&self, local: usize) -> Option<u32> {
        mapping_value(self.vertices, local)
    }

    /// 一个实际绘制基本元对应唯一作者基本元。
    pub fn author_element(&self, local: usize) -> Option<u32> {
        mapping_value(self.elements, local)
    }
}

fn mapping_value(bytes: &[u8], index: usize) -> Option<u32> {
    let start = index.checked_mul(4)?;
    Some(u32::from_le_bytes(bytes.get(start..start.checked_add(4)?)?.try_into().ok()?))
}

/// 同一作者节点的完整网格、蒙皮和按原行存储的作者权重。
pub struct GlbAuthorSkinParts<'a> {
    pub mesh: usize,
    pub skin: usize,
    pub weights: BTreeMap<usize, GlbWideWeights<'a>>,
    pub parts: Vec<GlbSkinPartSource<'a>>,
}

#[derive(Default)]
pub struct GlbSkinParts<'a> {
    pub nodes: BTreeMap<usize, GlbAuthorSkinParts<'a>>,
    pub generated_nodes: BTreeSet<usize>,
    /// 可选作者关联失效时，所有消费者都读取实际的标准 GLB 节点。
    pub fallback_reason: Option<String>,
}

/// 同一冻结结构上的作者节点身份；只有完成整组核验时才折回原网格和蒙皮。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlbAuthoringNode {
    pub mesh: Option<usize>,
    pub skin: Option<usize>,
    pub partitioned: bool,
}

/// 树、建模和调权共用的只读视图。映射与数据来自同一 `GlbStructure`，不能跨文件拼接。
pub struct GlbAuthoringView<'a> {
    source: &'a GlbStructure,
    parts: GlbSkinParts<'a>,
    drawings: BTreeMap<usize, (usize, usize)>,
}

impl GlbAuthoringView<'_> {
    /// 有效映射中的派生绘制节点不构成另一个作者对象；过期映射回退到完整标准节点。
    pub fn node(&self, index: usize) -> Result<Option<GlbAuthoringNode>, String> {
        let native = object_at(&self.source.json, "nodes", index)?;
        if self.parts.generated_nodes.contains(&index) { return Ok(None); }
        let author = self.parts.nodes.get(&index);
        Ok(Some(GlbAuthoringNode {
            mesh: match author {
                Some(author) => Some(author.mesh),
                None => native.get("mesh").map(index_value).transpose()?,
            },
            skin: match author {
                Some(author) => Some(author.skin),
                None => native.get("skin").map(index_value).transpose()?,
            },
            partitioned: author.is_some(),
        }))
    }

    pub fn parts(&self) -> &GlbSkinParts<'_> { &self.parts }

    /// 使用一次建立的文件内索引，识别原节点首片与派生片的共同作者对象。
    pub fn drawing(&self, node: usize) -> Option<(usize, &GlbSkinPartSource<'_>)> {
        let &(root, index) = self.drawings.get(&node)?;
        Some((root, self.parts.nodes.get(&root)?.parts.get(index)?))
    }

    /// 原图元的几何和普通 GLB 共用访问器解码；不把运行时分片拼成新的作者数据。
    pub fn primitive_geometry(&self, node: usize, primitive: usize) -> Result<(Vec<Vec3>, Vec<u32>), String> {
        let mesh = self.node(node)?.and_then(|node| node.mesh).ok_or("所选作者节点没有网格")?;
        self.source.primitive_geometry_for_mesh(mesh, primitive)
    }

    pub fn primitive_count(&self, node: usize) -> Result<usize, String> {
        let mesh = self.node(node)?.and_then(|node| node.mesh).ok_or("所选作者节点没有网格")?;
        self.source.primitive_count_for_mesh(mesh)
    }
}

impl GlbStructure {
    /// 全量来源与分片校验只做一次；失败时保持标准 GLB 视图，取消仍中断当前后台任务。
    pub fn authoring_view(&self, cancel: &AtomicBool) -> Result<GlbAuthoringView<'_>, String> {
        let parts = self.authoring_skin_parts(cancel)?;
        let mut drawings = BTreeMap::new();
        for (&root, author) in &parts.nodes {
            for (index, part) in author.parts.iter().enumerate() {
                active(cancel)?;
                drawings.insert(part.node, (root, index));
            }
        }
        Ok(GlbAuthoringView { source: self, parts, drawings })
    }

    /// Logical node, mesh and skin references retained by split authoring data.
    pub fn partitioned_skin_sources(&self) -> Result<Vec<(usize, usize, usize)>, String> {
        entries(&self.json)?.iter().map(|entry| Ok((
            index_field(entry, "node")?, index_field(entry, "mesh")?, index_field(entry, "skin")?,
        ))).collect()
    }

    /// 派生节点不能带 name，原蒙皮和各片蒙皮的完整描述参与来源摘要。
    /// 预检只读取已有分片表，不为改名重新读取顶点或计算整份网格的摘要。
    pub(in crate::data::structure) fn partition_name_locks(
        &self, cancel: &AtomicBool,
    ) -> Result<(BTreeSet<usize>, BTreeSet<usize>), String> {
        let (mut generated, mut skins) = (BTreeSet::new(), BTreeSet::new());
        for entry in entries(&self.json)? {
            active(cancel)?;
            let root = index_field(entry, "node")?;
            skins.insert(index_field(entry, "skin")?);
            for part in list(entry, "parts")? {
                active(cancel)?;
                let node = index_field(part, "node")?;
                if node != root { generated.insert(node); }
                skins.insert(index_field(part, "skin")?);
            }
        }
        Ok((generated, skins))
    }

    /// 从冻结的数据校验所有分片。普通 glTF 加载器无需理解这些作者数据。
    pub fn author_skin_parts(&self, cancel: &AtomicBool) -> Result<GlbSkinParts<'_>, String> {
        let result = recovery::evaluate(self, cancel)?;
        if let Some(reason) = &result.fallback_reason { return Err(reason.clone()); }
        Ok(result)
    }

    /// 排除过期的作者索引后，标准 GLB 仍可打开。取消始终传回原载入任务。
    pub fn authoring_skin_parts(&self, cancel: &AtomicBool) -> Result<GlbSkinParts<'_>, String> {
        match recovery::evaluate(self, cancel) {
            Ok(parts) => Ok(parts),
            Err(reason) => {
                active(cancel)?;
                Ok(GlbSkinParts { fallback_reason: Some(reason), ..Default::default() })
            }
        }
    }

    /// 事务副本只移除已证实来源变化的分组，保留其他作者节点及其原权重。
    pub fn retain_verified_skin_partitions(&mut self, cancel: &AtomicBool) -> Result<(), String> {
        recovery::retain_verified(self, cancel)
    }

    /// 仅对待保存的副本删除过期的可选关联，标准资源和现有草稿保持原有身份。
    pub fn forget_skin_partition_metadata(&mut self) {
        let Some(root) = self.json.as_object_mut() else { return; };
        if let Some(extensions) = root.get_mut("extensions").and_then(Value::as_object_mut) {
            extensions.remove(EXTENSION);
            if extensions.is_empty() { root.remove("extensions"); }
        }
        if let Some(used) = root.get_mut("extensionsUsed").and_then(Value::as_array_mut) {
            used.retain(|item| item.as_str() != Some(EXTENSION));
            if used.is_empty() { root.remove("extensionsUsed"); }
        }
    }

    pub(super) fn checked_author_skin(
        &self,
        entry: &Value,
        generated_nodes: &mut BTreeSet<usize>,
        cancel: &AtomicBool,
    ) -> Result<GlbAuthorSkinParts<'_>, String> {
        let root = index_field(entry, "node")?;
        let mesh = index_field(entry, "mesh")?;
        let skin = index_field(entry, "skin")?;
        let author_mesh = object_at(&self.json, "meshes", mesh)?;
        let author_skin = object_at(&self.json, "skins", skin)?;
        let primitives = list(author_mesh, "primitives")?;
        let mut weights = BTreeMap::new();
        for row in list(entry, "weights")? {
            active(cancel)?;
            let primitive = index_field(row, "primitive")?;
            let definition = primitives
                .get(primitive)
                .ok_or("作者权重引用不存在的原图元")?;
            let actual_count = vertex_count(&self.json, definition)?;
            let input = GlbWideWeights {
                primitive,
                count: index_field(row, "count")?,
                influence_sets: index_field(row, "sets")?,
                bytes: view_bytes(self, index_field(row, "view")?)?,
            };
            input.slots()?;
            if input.count != actual_count || weights.insert(primitive, input).is_some() {
                return Err("原顶点数或作者权重来源已变化".into());
            }
        }
        if weights.len() != primitives.len() {
            return Err("蒙皮分组缺少原图元的完整作者权重".into());
        }
        let root_definition = object_at(&self.json, "nodes", root)?;
        let children = list(root_definition, "children")?
            .iter()
            .map(index_value)
            .collect::<Result<BTreeSet<_>, _>>()?;
        let mut parts = Vec::new();
        let mut generated = BTreeSet::new();
        let mut current = None;
        let mut next_primitive = 0usize;
        let mut next_element = 0usize;
        for (ordinal, piece) in list(entry, "parts")?.iter().enumerate() {
            active(cancel)?;
            let part = self.checked_part(piece, &weights, cancel)?;
            if part.primitive != next_primitive {
                return Err("分片缺少或改变了作者图元顺序".into());
            }
            let rows = *weights.get(&part.primitive).ok_or("分片缺少作者权重")?;
            if current.as_ref().is_none_or(|(primitive, _)| *primitive != part.primitive) {
                current = Some((part.primitive,
                    self.partition_attributes(&primitives[part.primitive], rows, cancel)?));
            }
            let (_, original) = current.as_ref().expect("当前作者图元已准备");
            let actual_mesh = object_at(&self.json, "meshes", part.mesh)?;
            let [actual] = list(actual_mesh, "primitives")? else { return Err("分片图元数已改变".into()); };
            fields::verify_mesh_properties(author_mesh, actual_mesh)?;
            fields::verify_primitive_fields(self, original, actual, part.vertices, cancel)?;
            let local_count = part.vertices.len() / 4;
            let actual_topology = topology::SourceTopology::read(self, actual, local_count, cancel)?;
            if !actual_topology.is_normalized_as(&original.topology) {
                return Err("分片绘制拓扑与作者图元不一致".into());
            }
            let count = part.elements.len() / 4;
            let end = next_element.checked_add(count).ok_or("源基本图元数量溢出")?;
            if end > original.elements { return Err("分片基本图元超出作者图元".into()); }
            for offset in 0..count {
                if offset % 4096 == 0 { active(cancel)?; }
                let expected = u32::try_from(next_element + offset).map_err(|_| "源基本图元索引超出 GLB 范围")?;
                if fields::mapped(part.elements, offset)? != expected {
                    return Err("分片缺少、重复或改序了作者基本图元".into());
                }
            }
            original.topology.verify_piece(next_element, count, local_count, actual_topology.index_count(),
                |local| fields::mapped(part.vertices, local), |corner| actual_topology.index(corner), cancel)?;
            let actual_skin = object_at(&self.json, "skins", part.skin)?;
            binding::verify_skin_piece(self, author_skin, actual_skin, actual, part.vertices, rows, cancel)?;
            next_element = end;
            if next_element == original.elements {
                next_primitive += 1;
                next_element = 0;
            }
            let native = object_at(&self.json, "nodes", part.node)?;
            if ordinal == 0 {
                if part.node != root {
                    return Err("蒙皮首片未保留原作者节点".into());
                }
            } else {
                let child = native.as_object().ok_or("分片节点数据无效")?;
                if part.node == root
                    || !children.contains(&part.node)
                    || !generated_nodes.insert(part.node)
                    || !generated.insert(part.node)
                    || child
                        .keys()
                        .any(|key| !matches!(key.as_str(), "mesh" | "skin" | "weights"))
                    || native.get("weights") != root_definition.get("weights")
                {
                    return Err("派生节点已被改变，无法安全折回作者场景".into());
                }
            }
            parts.push(part);
        }
        if parts.is_empty() {
            return Err("作者蒙皮分组没有实际绘制片".into());
        }
        if next_primitive != primitives.len() {
            return Err("分片没有完整覆盖全部作者图元".into());
        }
        check_channels(&self.json, root, &generated, cancel)?;
        Ok(GlbAuthorSkinParts {
            mesh,
            skin,
            weights,
            parts,
        })
    }

    fn checked_part(
        &self,
        piece: &Value,
        weights: &BTreeMap<usize, GlbWideWeights<'_>>,
        cancel: &AtomicBool,
    ) -> Result<GlbSkinPartSource<'_>, String> {
        let node = index_field(piece, "node")?;
        let mesh = index_field(piece, "mesh")?;
        let skin = index_field(piece, "skin")?;
        let primitive = index_field(piece, "primitive")?;
        let native = object_at(&self.json, "nodes", node)?;
        if index_field(native, "mesh")? != mesh || index_field(native, "skin")? != skin {
            return Err("分片的实际网格或蒙皮已被替换".into());
        }
        let vertices = view_bytes(self, index_field(piece, "vertexMap")?)?;
        let elements = view_bytes(self, index_field(piece, "elementMap")?)?;
        let rendered_mesh = object_at(&self.json, "meshes", mesh)?;
        let [rendered] = list(rendered_mesh, "primitives")? else {
            return Err("派生网格图元数已改变".into());
        };
        let count = vertex_count(&self.json, rendered)?;
        let author_count = weights.get(&primitive).ok_or("分片源图元越界")?.count;
        if count.checked_mul(4) != Some(vertices.len())
            || elements.is_empty()
            || elements.len() % 4 != 0
        {
            return Err("原顶点或原基本图元映射损坏".into());
        }
        for (index, raw) in vertices.chunks_exact(4).enumerate() {
            if index % 4096 == 0 {
                active(cancel)?;
            }
            if u32::from_le_bytes(raw.try_into().expect("已核验映射宽度")) as usize >= author_count
            {
                return Err("派生顶点引用不存在的作者顶点".into());
            }
        }
        Ok(GlbSkinPartSource {
            node,
            mesh,
            skin,
            primitive,
            vertices,
            elements,
        })
    }
}

pub(super) struct Writer {
    entries: BTreeMap<usize, Value>,
    changed: BTreeSet<usize>,
    retired: Vec<Value>,
}

impl Writer {
    /// 仅用于调用方已核验过同一不可变来源后的普通重分片。
    pub(super) fn from_verified(source: &GlbStructure) -> Result<Self, String> {
        let entries = entries(&source.json)?
            .iter()
            .map(|entry| Ok((index_field(entry, "node")?, entry.clone())))
            .collect::<Result<_, String>>()?;
        Ok(Self {
            entries,
            changed: BTreeSet::new(),
            retired: Vec::new(),
        })
    }

    pub(super) fn protect_retired_extras(&self, json: &Value, roots: impl Iterator<Item = usize>,
        cancel: &AtomicBool) -> Result<(), String> {
        let mut retired = BTreeSet::new();
        let mut changed = false;
        for root in roots {
            let Some(entry) = self.entries.get(&root) else { continue; };
            changed = true;
            for part in list(entry, "parts")?.iter().skip(1) {
                active(cancel)?;
                retired.insert(index_field(part, "node")?);
            }
        }
        if changed && let Some(field) = references::opaque_extras(json, &retired, cancel)? {
            return Err(format!("附加数据 {field} 可能引用旧分片资源，当前无法安全重分片；草稿已保留"));
        }
        Ok(())
    }

    pub(super) fn restore_node(
        &mut self,
        draft: &mut Value,
        root: usize,
        mesh: usize,
        skin: usize,
    ) -> Result<(), String> {
        let Some(previous) = self.entries.remove(&root) else {
            return Ok(());
        };
        if let Some(allocation) = previous.get("allocation") {
            self.retired.push(allocation.clone());
        }
        if index_field(&previous, "mesh")? != mesh || index_field(&previous, "skin")? != skin {
            return Err("需要重新编辑已替换的原作者网格或蒙皮".into());
        }
        let generated = list(&previous, "parts")?
            .iter()
            .skip(1)
            .map(|part| index_field(part, "node"))
            .collect::<Result<BTreeSet<_>, _>>()?;
        let node = &mut draft["nodes"][root];
        node["mesh"] = json!(mesh);
        node["skin"] = json!(skin);
        if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
            children
                .retain(|child| !index_value(child).is_ok_and(|child| generated.contains(&child)));
            if children.is_empty() {
                node.as_object_mut().expect("已核验作者节点").remove("children");
            }
        }
        for &child in &generated {
            // 保留表下标，避免改变同文件其他节点、关节和动画目标。
            draft["nodes"][child] = json!({});
        }
        if let Some(animations) = draft.get_mut("animations") {
            for animation in animations.as_array_mut().ok_or("GLB animations 不是数组")? {
                let channels = animation["channels"]
                    .as_array_mut()
                    .ok_or("GLB 动画通道无效")?;
                channels.retain(|channel| {
                    !target_node(channel).is_some_and(|target| generated.contains(&target))
                });
            }
        }
        Ok(())
    }

    pub(super) fn add(
        &mut self,
        partition: &GlbSkinPartition<'_>,
        weights: Vec<Value>,
        parts: Vec<Value>,
        allocation: Option<Value>,
    ) -> Result<(), String> {
        let node = partition.node;
        let mut entry = json!({"node":node,"mesh":partition.mesh,"skin":partition.skin,
            "weights":weights,"parts":parts});
        if let Some(allocation) = allocation {
            entry["allocation"] = allocation;
        }
        if self.entries.insert(node, entry).is_some() {
            return Err("蒙皮分组已登记".into());
        }
        self.changed.insert(node);
        Ok(())
    }

    pub(super) fn reclaim(&mut self, draft: &mut Value, bytes: usize, cancel: &AtomicBool) -> Result<usize, String> {
        super::reclaim::reclaim(draft, &mut self.retired, bytes, cancel)
    }

    pub(super) fn finish(
        mut self,
        source: &GlbStructure,
        draft: Value,
        output: AppendBuffer,
        cancel: &AtomicBool,
    ) -> Result<GlbStructure, String> {
        let mut staged = source.clone();
        staged.adopt_output(draft, output)?;
        if staged
            .json
            .get("extensions")
            .is_some_and(|value| !value.is_object())
        {
            return Err("GLB 根扩展不是 JSON 对象".into());
        }
        for node in self.changed {
            active(cancel)?;
            let entry = self.entries.get_mut(&node).ok_or("缺少蒙皮分组来源")?;
            entry["fingerprint"] = json!(fingerprint(&staged, entry, cancel)?);
        }
        staged.json["extensions"][EXTENSION] =
            json!({"version":VERSION,"nodes":self.entries.into_values().collect::<Vec<_>>()});
        if !list(&staged.json, "extensionsUsed")?
            .iter()
            .any(|item| item.as_str() == Some(EXTENSION))
        {
            push(&mut staged.json, "extensionsUsed", json!(EXTENSION));
        }
        active(cancel)?;
        Ok(staged)
    }
}

pub(super) fn check_node_references(
    json: &Value,
    parts: &GlbSkinParts<'_>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let owners = parts
        .nodes
        .iter()
        .flat_map(|(&root, part)| {
            part.parts
                .iter()
                .skip(1)
                .map(move |piece| (piece.node, root))
        })
        .collect::<BTreeMap<_, _>>();
    let mut located = BTreeSet::new();
    for (node, value) in list(json, "nodes")?.iter().enumerate() {
        if node % 256 == 0 {
            active(cancel)?;
        }
        for child in list(value, "children")? {
            let child = index_value(child)?;
            if let Some(&root) = owners.get(&child)
                && (root != node || !located.insert(child))
            {
                return Err("派生分片被另一个层级引用".into());
            }
        }
    }
    if located.len() != owners.len() || parts.nodes.keys().any(|node| owners.contains_key(node)) {
        return Err("派生分片的原作者节点已变化".into());
    }
    for scene in list(json, "scenes")? {
        active(cancel)?;
        for node in list(scene, "nodes")? {
            if owners.contains_key(&index_value(node)?) {
                return Err("派生分片另作了场景根节点".into());
            }
        }
    }
    for skin in list(json, "skins")? {
        active(cancel)?;
        for joint in list(skin, "joints")?.iter().chain(skin.get("skeleton")) {
            if owners.contains_key(&index_value(joint)?) {
                return Err("派生分片另作了骨架节点".into());
            }
        }
    }
    references::check_external_references(json, parts, cancel)
}

pub(super) fn entries(json: &Value) -> Result<&[Value], String> {
    let Some(extension) = json
        .get("extensions")
        .and_then(|extensions| extensions.get(EXTENSION))
    else {
        return Ok(&[]);
    };
    if index_field(extension, "version")? != VERSION {
        return Err("当前蒙皮作者数据版本不受支持".into());
    }
    list(extension, "nodes")
}

pub(super) fn vertex_count(json: &Value, primitive: &Value) -> Result<usize, String> {
    let position = index_field(&primitive["attributes"], "POSITION")?;
    index_field(object_at(json, "accessors", position)?, "count")
}

fn target_node(channel: &Value) -> Option<usize> {
    channel
        .pointer("/target/node")
        .and_then(|node| index_value(node).ok())
}

fn check_channels(
    json: &Value,
    root: usize,
    generated: &BTreeSet<usize>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let owned = weight_channels(json, root)?
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    for (index, animation) in list(json, "animations")?.iter().enumerate() {
        active(cancel)?;
        let mut matched = BTreeSet::new();
        for channel in list(animation, "channels")? {
            if super::pointer_node(channel).ok().flatten().is_some_and(|(node, _)| generated.contains(&node)) {
                return Err("派生分片带有额外的动画指针".into());
            }
            let Some(target) = target_node(channel).filter(|node| generated.contains(node)) else {
                continue;
            };
            let mut canonical = channel.clone();
            canonical["target"]["node"] = json!(root);
            if Some(&canonical) != owned.get(&index) || !matched.insert(target) {
                return Err("分片的形态动画已单独改写，无法用原通道覆盖".into());
            }
        }
        if owned.contains_key(&index) && matched.len() != generated.len() {
            return Err("分片缺少与作者节点同步的形态动画".into());
        }
    }
    Ok(())
}

fn view_bytes(structure: &GlbStructure, index: usize) -> Result<&[u8], String> {
    let view = object_at(&structure.json, "bufferViews", index)?;
    let buffer_index = index_field(view, "buffer")?;
    let start = view
        .get("byteOffset")
        .map(index_value)
        .transpose()?
        .unwrap_or(0);
    let end = start
        .checked_add(index_field(view, "byteLength")?)
        .ok_or("源缓冲视图长度溢出")?;
    let declared = index_field(object_at(&structure.json, "buffers", buffer_index)?, "byteLength")?;
    if end > declared { return Err("源缓冲视图超出 GLB 声明长度".into()); }
    structure.buffer_range(buffer_index, start..end)
}

fn hash_value(hash: &mut Sha256, value: &Value) -> Result<(), String> {
    let bytes =
        serde_json::to_vec(value).map_err(|error| format!("无法核验蒙皮来源结构：{error}"))?;
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(&bytes);
    Ok(())
}

pub(super) fn fingerprint(
    structure: &GlbStructure,
    entry: &Value,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let mut hash = Sha256::new();
    let json = &structure.json;
    let mut accessors = BTreeSet::new();
    let mut views = BTreeSet::new();
    let mut unsealed = entry.clone();
    unsealed
        .as_object_mut()
        .ok_or("蒙皮来源数据无效")?
        .remove("fingerprint");
    hash_value(&mut hash, &unsealed)?;
    for row in list(entry, "weights")? {
        views.insert(index_field(row, "view")?);
    }
    for piece in list(entry, "parts")? {
        views.insert(index_field(piece, "vertexMap")?);
        views.insert(index_field(piece, "elementMap")?);
    }
    for binding in std::iter::once(entry).chain(list(entry, "parts")?) {
        active(cancel)?;
        let skin = object_at(json, "skins", index_field(binding, "skin")?)?;
        let mesh = object_at(json, "meshes", index_field(binding, "mesh")?)?;
        hash_value(&mut hash, skin)?;
        hash_value(&mut hash, mesh)?;
        if let Some(inverse) = skin.get("inverseBindMatrices") {
            accessors.insert(index_value(inverse)?);
        }
        for primitive in list(mesh, "primitives")? {
            if let Some(indices) = primitive.get("indices") {
                accessors.insert(index_value(indices)?);
            }
            for attributes in
                std::iter::once(&primitive["attributes"]).chain(list(primitive, "targets")?)
            {
                for value in attributes.as_object().ok_or("源图元属性无效")?.values() {
                    accessors.insert(index_value(value)?);
                }
            }
        }
    }
    for accessor in accessors {
        active(cancel)?;
        let definition = object_at(json, "accessors", accessor)?;
        hash_value(&mut hash, definition)?;
        for view in [
            definition.get("bufferView"),
            definition.pointer("/sparse/indices/bufferView"),
            definition.pointer("/sparse/values/bufferView"),
        ]
        .into_iter()
        .flatten()
        {
            views.insert(index_value(view)?);
        }
    }
    for view in views {
        active(cancel)?;
        hash_value(&mut hash, object_at(json, "bufferViews", view)?)?;
        let bytes = view_bytes(structure, view)?;
        hash.update((bytes.len() as u64).to_le_bytes());
        for block in bytes.chunks(1024 * 1024) {
            active(cancel)?;
            hash.update(block);
        }
    }
    Ok(super::reclaim::hex(hash.finalize().into()))
}
