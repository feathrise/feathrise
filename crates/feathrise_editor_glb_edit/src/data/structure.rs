//! 以源 GLB 的节点索引编辑真实层级和局部变换。文件事务由作者宿主统一处理。

use super::{
    reader::{BIN_CHUNK, JSON_CHUNK, float_array, index_field, read_chunks},
    types::{AnimationDocument, Chunk},
    writer::AppendBuffer,
};
#[cfg(any(test, feature = "runtime_test_support"))]
use super::writer::encode_chunks;
use bevy::prelude::{Mat4, Quat, Transform, Vec3};
use feathrise_scene_content::rig::{checked_trs, decompose};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::{Arc, atomic::AtomicBool}};

#[cfg(test)]
mod tests;
mod geometry_buffer;
mod mesh;
mod surface_work;
mod extensions;
pub use mesh::{EditFace, MeshEditingData};
pub use mesh::{MeshModifierEdit, MeshModifiers};
mod loose_placements;
pub(super) use loose_placements::pointer_node;
mod author_mesh; // 场景作者配方沿用同一完整 GLB 草稿与历史，不退化成三角网格。
mod morph;
mod weights;
mod skeleton;
#[cfg(any(test, feature = "runtime_test_support"))]
pub use skeleton::fixture::source as skeleton_fixture;
mod sockets;
mod rename;
pub use rename::ContentRename;
mod retarget;
mod garment;
pub use skeleton::{JointEdit, is_manual_joint};
pub(super) use skeleton::joint_set;
mod material_import;
mod transfer;
pub(super) use transfer::check_transfer_metadata;
pub use transfer::{GlbCleanupItem, GlbCleanupPreview};
pub use transfer::{
    GlbDependencies, GlbDependency, GlbDependencyIssue, GlbResourceId, GlbResourceUse, visit_material_textures,
    visit_texture_images,
};
pub use mesh::{BevelCorner, ExtrusionSide, MeshGeometry, PrimitivePositionEdit, PrimitivePositionTransform, PrimitiveTopologyEdit, PrimitiveVertexSource, VertexSource};
pub use mesh::{GlbAuthorSkinParts, GlbAuthoringNode, GlbAuthoringView, GlbSkinPart, GlbSkinPartSource, GlbSkinPartition, GlbSkinParts, GlbWideWeights};
pub use weights::{GlbSkinRemap, GlbWeightUpdate};
pub use mesh::{HumanoidPose, HumanoidSpec, MeshSurfaceEdit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlbParent {
    Scene(usize),
    Node(usize),
}

impl GlbParent {
    fn node(self) -> Option<usize> {
        match self { Self::Node(index) => Some(index), Self::Scene(_) => None }
    }

    fn location(self) -> (&'static str, usize, &'static str) {
        match self {
            Self::Scene(index) => ("scenes", index, "nodes"),
            Self::Node(index) => ("nodes", index, "children"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlbNodeInfo {
    pub index: usize,
    pub name: String,
    pub mesh: Option<usize>,
    pub children: Vec<usize>,
    pub folder: bool,
}

/// JSON 始终记录标准 GLB 的绝对偏移。草稿只持有新增的几何块，不复制原始 BIN。
#[derive(Clone, Debug)]
pub struct GlbStructure {
    pub(super) json: Value,
    pub(super) chunks: Vec<Chunk>,
    pub(super) binary: Arc<[u8]>,
    geometry: Vec<geometry_buffer::GeometryBlock>,
    // 外链缓冲来自文档快照；未提供快照时只允许做不读取对应数据的结构核对。
    pub(super) buffers: Vec<Option<Arc<[u8]>>>,
    pub(super) external: Arc<[super::external::FrozenExternal]>,
}

enum StructureEdit<'a> {
    General(Option<&'a AtomicBool>),
    Mesh(usize),
    Cleanup,
}

impl AnimationDocument {
    pub fn has_structure_draft(&self) -> bool { self.structure_disk.is_some() }

    /// 草稿是否直接持有未打包的几何快照。保存重读后为 false，撤销或重做跟随目标版本。
    pub fn has_deferred_geometry(&self) -> bool { self.source.deferred_geometry }

    /// 原保存事务实际核验的磁盘基线；交接时共享字节，摘要或比较在后台完成。
    pub fn disk_bytes(&self) -> &Arc<[u8]> {
        self.structure_disk.as_ref().unwrap_or(&self.source.bytes)
    }

    /// 共用建模器在后台读取与结构写入同一份完整草稿，保留尚未保存的动画和材质。
    pub fn inspect_structure<T>(
        &self,
        inspect: impl FnOnce(&GlbStructure) -> Result<T, String>,
    ) -> Result<T, String> {
        let snapshot = self.structure_snapshot()?;
        inspect(&snapshot)
    }
    /// 在后台编辑当前完整草稿。编码前合入未保存的动画和材质，节点和资源身份继续沿用结构操作的下标。
    pub fn edit_structure(&self, edit: impl FnOnce(&mut GlbStructure) -> Result<(), String>) -> Result<Self, String> {
        self.edit_structure_if_changed(|structure| { edit(structure)?; Ok(true) })?
            .ok_or_else(|| "结构操作未产生文档".into())
    }

    /// 无实际变更时跳过重新编码和文档历史，避免面外缩放等手势产生空提交。
    pub fn edit_structure_if_changed(&self, edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String>) -> Result<Option<Self>, String> {
        self.edit_structure_checked(StructureEdit::General(None), edit)
    }

    /// 复制命令在临时结构上完成后，还要编码并重读目标。整个过程使用队列中同一个取消信号。
    pub fn edit_transfer_if_changed(&self, cancel: &AtomicBool,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String>) -> Result<Option<Self>, String> {
        self.edit_structure_checked(StructureEdit::General(Some(cancel)), edit)
    }

    /// 原生网格和场景作者配方共存时，只在节点级追加事务验证通过后刷新作者校验。
    pub fn edit_mesh_structure_if_changed(&self, node: usize, edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String>) -> Result<Option<Self>, String> {
        // 创建参数属于当前文档，调用者不能根据入口或过期的面板状态选择写入方式。
        // 仅首次有效改形进入受检转换，随后直接编辑已转换的结构快照。
        if self.scene_author_mesh_node(node)?.is_some() {
            return self.edit_surface_if_changed(node, edit);
        }
        self.edit_structure_checked(StructureEdit::Mesh(node), edit)
    }

    fn edit_structure_checked(&self, kind: StructureEdit<'_>, edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String>) -> Result<Option<Self>, String> {
        let cancel = match kind { StructureEdit::General(cancel) => cancel, _ => None };
        let previous = self.structure_snapshot_checked(cancel)?;
        super::writer::check_cancel(cancel)?;
        let mut structure = previous.as_ref().clone();
        let changed = edit(&mut structure)?;
        super::writer::check_cancel(cancel)?;
        if !changed { return Ok(None); }
        if let StructureEdit::Mesh(node) = kind {
            // 带场景配方的原生节点也只改结构。内存中先核验追加范围并刷新可信摘要，
            // 文件交接时再由 SDK 对照最后一次通过校验的完整版本复核所有作者配方。
            // 只有持有作者几何摘要的场景才能重绑。仅有场景 ID 的普通模型仍允许
            // 共享蒙皮写时复制和关节重排，局部画面另由提交事务严格核验几何范围。
            if let Some(marker) = previous.scene_marker()?
                && previous.node_extra(marker, "feathrise_geometry_hash")?.is_some()
            {
                previous.finish_mesh_geometry_change(&mut structure, node)?;
            }
            return self.adopt_document(self.from_draft_structure(structure)?);
        }
        // 清理只重排四张资源表和引用，不改节点、关节、采样器或 BIN。未合并其他
        // 草稿的内嵌模型可以共享原曲线基线，直到实际保存才打包。场景及外链仍完整复核。
        if matches!(kind, StructureEdit::Cleanup) && Arc::ptr_eq(&previous, &self.source.structure)
            && previous.external.is_empty() && !previous.has_scene_marker()?
        {
            let mut next = self.clone();
            let source = Arc::make_mut(&mut next.source);
            source.structure = Arc::new(structure);
            source.deferred_geometry = true;
            next.materials = Default::default();
            next.follow_structure_disk(self);
            return Ok(Some(next));
        }
        let updated = structure.encode_checked(cancel)?;
        // 已采用的结构快照可能包含合法的表面转换，磁盘只用于保存冲突。
        feathrise_scene_glb::verify_scene_author_geometry_preserved(&self.source.bytes, &updated)?;
        if previous.has_scene_marker()? && !Arc::ptr_eq(&previous, &self.source.structure) {
            feathrise_scene_glb::verify_scene_author_geometry_preserved(&previous.encode_checked(cancel)?, &updated)?;
        }
        super::writer::check_cancel(cancel)?;
        let next = self.rebase_structure(updated)?;
        super::writer::check_cancel(cancel)?;
        Ok(next)
    }

    /// 表面转换可合法移除目标节点的内置配方。将验证过的场景作为新基线，供后续原生几何延迟编码。
    fn adopt_structure(&self, next: GlbStructure) -> Result<Option<Self>, String> {
        if next.has_scene_marker()? { return self.rebase_structure(next.encode()?); }
        self.adopt_document(self.from_draft_structure(next)?)
    }

    fn rebase_structure(&self, updated: Vec<u8>) -> Result<Option<Self>, String> {
        self.adopt_document(self.from_frozen_bytes(updated)?)
    }

    /// 已合入结构的槽位覆盖必须清空，防止后续拖材质时用旧网格整表覆盖新 UV 和图元。
    fn adopt_document(&self, document: Self) -> Result<Option<Self>, String> {
        let mut next = self.rebase(document)?;
        next.materials = Default::default();
        next.follow_structure_disk(self);
        Ok(Some(next))
    }

    /// 历史恢复前后文档时保留现在的磁盘身份，允许在一次成功保存之后继续撤销。
    pub fn follow_structure_disk(&mut self, current: &Self) {
        let disk = current.disk_bytes();
        self.disk_identity.clone_from(&current.disk_identity);
        self.structure_disk = (self.has_deferred_geometry() || !Arc::ptr_eq(&self.source.bytes, disk))
            .then(|| disk.clone());
    }
}

impl GlbStructure {
    /// 目录和工作台直接读取同一作者版本，避免为查看结构而临时生成 GLB。
    pub fn json(&self) -> &Value { &self.json }

    /// 供后台历史预算估算当前草稿的增量持有量。外链、未知块与磁盘基线均由原版共享。
    pub fn draft_heap_bytes(&self) -> usize {
        fn value_bytes(value: &Value) -> usize {
            let extra = match value {
                Value::Array(items) => items.iter().map(value_bytes).sum(),
                Value::Object(items) => items.iter().map(|(key, item)|
                    size_of::<String>() + key.capacity() + value_bytes(item)).sum(),
                Value::String(text) => text.capacity(),
                _ => 0,
            };
            size_of::<Value>() + extra
        }
        value_bytes(&self.json) + self.geometry_heap_bytes()
    }

    /// 在后台使用本次作者事务已经冻结的原始字节，避免为结构操作解释整份动画曲线。
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if !bytes.starts_with(b"glTF") {
            return Err("仅支持编辑独立 GLB 文件".into());
        }
        let chunks = read_chunks(bytes)?;
        let json_chunk = chunks
            .first()
            .filter(|chunk| chunk.kind == JSON_CHUNK)
            .ok_or("GLB 缺少 JSON 数据块")?;
        let json: Value = serde_json::from_slice(&json_chunk.bytes)
            .map_err(|error| format!("GLB JSON 无效：{error}"))?;
        if json.pointer("/asset/version").and_then(Value::as_str) != Some("2.0") {
            return Err("仅支持 glTF 2.0 的节点结构".into());
        }
        let binary = chunks
            .iter()
            .find(|chunk| chunk.kind == BIN_CHUNK)
            .map_or_else(Arc::default, |chunk| chunk.bytes.clone());
        let mut capture = super::external::ExternalCapture::new(std::path::Path::new("."), None);
        let mut buffers = Vec::new();
        for (index, buffer) in list(&json, "buffers")?.iter().enumerate() {
            let data = match buffer.get("uri") {
                Some(uri) => {
                    let uri = uri.as_str().ok_or("GLB 缓冲 URI 无效")?;
                    if uri.starts_with("data:") {
                        Some(super::reader::read_external_buffer(&mut capture, uri)?)
                    } else { None }
                }
                None if index == 0 => Some(binary.clone()),
                None => return Err("只有第一个 GLB 缓冲可以使用内嵌 BIN".into()),
            };
            if data.as_ref().is_some_and(|data| index_field(buffer, "byteLength").is_ok_and(|len| len > data.len())) {
                return Err("GLB 缓冲数据短于声明长度".into());
            }
            index_field(buffer, "byteLength")?;
            buffers.push(data);
        }
        Ok(Self::from_parts(json, chunks, binary, buffers, Arc::default()))
    }

    pub(super) fn from_parts(json: Value, chunks: Vec<Chunk>, binary: Arc<[u8]>,
        buffers: Vec<Option<Arc<[u8]>>>, external: Arc<[super::external::FrozenExternal]>) -> Self {
        Self { json, chunks, binary, geometry: Vec::new(), buffers, external }
    }

    pub(super) fn from_document(document: &AnimationDocument) -> Result<Self, String> {
        if document.source.chunks.is_empty() { return Err("仅支持编辑独立 GLB 文件".into()); }
        Ok(document.source.structure.as_ref().clone())
    }

    /// 只返回冻结的基础缓冲。草稿里的几何须按 buffer_range 读取，才能命中新属性。
    fn base_buffer(&self, index: usize) -> Result<&Arc<[u8]>, String> {
        let definition = object_at(&self.json, "buffers", index)?;
        if index == 0 && definition.get("uri").is_none() { return Ok(&self.binary); }
        self.buffers.get(index).and_then(Option::as_ref).ok_or_else(|| "GLB 外链缓冲尚未冻结".into())
    }

    /// 原始缓冲只供未改动的动画和按块读取的几何使用。外链永远使用冻结版本。
    pub(super) fn base_buffers(&self) -> Result<Vec<Arc<[u8]>>, String> {
        (0..list(&self.json, "buffers")?.len()).map(|index| self.base_buffer(index).cloned()).collect()
    }

    /// 需要连续地址的调用方（例如跨文件迁移）在后台获取当前完整版本。
    pub fn read_buffers(&self) -> Result<Vec<Arc<[u8]>>, String> {
        let mut buffers = self.base_buffers()?;
        if !self.geometry.is_empty() { buffers[0] = self.complete_binary(); }
        Ok(buffers)
    }

    pub(super) fn append_output(&self) -> Result<AppendBuffer, String> {
        AppendBuffer::from_structure(self, &self.json, None)
    }

    pub(super) fn adopt_output(&mut self, mut draft: Value, output: AppendBuffer) -> Result<(), String> {
        let old_buffers = list(&self.json, "buffers")?.len();
        let (binary, appended) = output.finish(&mut draft)?;
        if let Some(buffer) = appended {
            if self.buffers.len() > old_buffers { return Err("GLB 缓冲快照数量无效".into()); }
            self.buffers.resize(old_buffers, None);
            self.buffers.push(Some(buffer));
        }
        self.json = draft;
        self.binary = binary;
        self.geometry.clear();
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.encode_checked(None)
    }

    pub(super) fn encode_checked(&self, cancel: Option<&AtomicBool>) -> Result<Vec<u8>, String> {
        super::writer::encode_parts(&self.chunks, &self.json, self.binary_parts(), cancel)
    }

    /// 仅在后台的临时文档去掉关节属性。共享网格必须保留给仍在使用蒙皮的节点。
    /// 基础形态的其他属性、材质和形态目标仍由同一 GLB 加载器解析。
    pub fn prepare_unskinned_preview(&mut self, node: usize) -> Result<(), String> {
        let mesh_index = self.node(node)?.mesh.ok_or("预览节点没有网格")?;
        let mut mesh = list(&self.json, "meshes")?.get(mesh_index).cloned().ok_or("预览网格不存在")?;
        let primitives = mesh.get_mut("primitives").and_then(Value::as_array_mut).ok_or("预览网格没有图元")?;
        for primitive in primitives {
            if primitive.pointer("/extensions/KHR_draco_mesh_compression").is_some() {
                return Err("压缩蒙皮网格暂不能生成安全的基础姿态预览".into());
            }
            let attributes = primitive.get_mut("attributes").and_then(Value::as_object_mut).ok_or("预览图元缺少顶点属性")?;
            attributes.retain(|name, _| !name.starts_with("JOINTS_") && !name.starts_with("WEIGHTS_"));
        }
        // 独占网格直接替换，否则加载器还会读到一个没有蒙皮节点引用的旧网格。
        let shared = self.mesh_is_shared(mesh_index)?;
        // 只读预览不进入作者事务，不能把去掉蒙皮后的临时图元误当成可编辑的修改器结果。
        if let Some(extras) = mesh.get_mut("extras").and_then(Value::as_object_mut) {
            extras.remove(mesh::modifiers::KEY);
        }
        publish_node_resource(&mut self.json, node, mesh_index, mesh, shared, NodeResource::Mesh)?;
        self.json["nodes"][node].as_object_mut().ok_or("预览节点不存在")?.remove("skin");
        Ok(())
    }

    pub fn scene_index(&self) -> Option<usize> {
        let index = index_field(&self.json, "scene").unwrap_or(0);
        list(&self.json, "scenes").ok()?.get(index).map(|_| index)
    }

    /// 动画源可以只有节点和曲线；首次创建网格才补一个 Scene0，既有多场景和默认项保持原样。
    pub fn ensure_scene_zero(&mut self) -> Result<GlbParent, String> {
        ensure_scene_zero(&mut self.json)?;
        Ok(GlbParent::Scene(0))
    }

    pub fn children(&self, parent: GlbParent) -> Result<Vec<GlbNodeInfo>, String> {
        child_indices(&self.json, parent)?
            .into_iter()
            .map(|index| self.node(index))
            .collect()
    }

    pub fn node(&self, index: usize) -> Result<GlbNodeInfo, String> {
        let node = object_at(&self.json, "nodes", index)?;
        Ok(GlbNodeInfo {
            index,
            name: node
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("GltfNode{index}")),
            mesh: node.get("mesh").map(index_value).transpose()?,
            children: indices(node, "children")?,
            folder: node
                .pointer("/extras/feathrise_folder")
                .and_then(Value::as_bool)
                == Some(true),
        })
    }

    pub fn mesh_name(&self, index: usize) -> Result<Option<&str>, String> {
        Ok(object_at(&self.json, "meshes", index)?
            .get("name")
            .and_then(Value::as_str))
    }

    pub fn node_transform(&self, index: usize) -> Result<Transform, String> {
        let node = object_at(&self.json, "nodes", index)?;
        if node.get("matrix").is_some() {
            decompose(local_matrix(node)?)
        } else {
            read_trs(node)
        }
    }

    pub fn node_extra(&self, index: usize, key: &str) -> Result<Option<&Value>, String> {
        Ok(object_at(&self.json, "nodes", index)?.get("extras").and_then(|extras| extras.get(key)))
    }

    /// 把临时生成的几何导入其他文件之前，去掉源节点专用的非标准协议。
    pub fn clear_node_extras(&mut self, index: usize) -> Result<(), String> {
        object_at(&self.json, "nodes", index)?;
        self.json["nodes"][index].as_object_mut().unwrap().remove("extras");
        Ok(())
    }

    /// 只更新指定的 extras 字段，保留其他工具写入的数据。
    pub fn set_node_extra(&mut self, index: usize, key: &str, value: Option<Value>) -> Result<(), String> {
        object_at(&self.json, "nodes", index)?;
        let node = self.json["nodes"][index].as_object_mut().unwrap();
        if let Some(value) = value {
            let extras = node.entry("extras").or_insert_with(|| json!({}));
            extras.as_object_mut().ok_or("GLB 节点的 extras 不是对象，无法保留原数据并写入属性")?
                .insert(key.to_owned(), value);
        } else if let Some(extras) = node.get_mut("extras").and_then(Value::as_object_mut) {
            if extras.remove(key).is_some() && extras.is_empty() {
                node.remove("extras");
            }
        }
        Ok(())
    }

    /// 以明确场景重建节点路径，外部重导出后用来复核树行所见的真实身份。
    pub fn node_path_in_scene(
        &self,
        scene: usize,
        index: usize,
    ) -> Result<Vec<String>, String> {
        self.node_lineage_in_scene(scene, index)?.into_iter().map(|index| Ok(self.node(index)?.name)).collect()
    }

    fn node_lineage_in_scene(&self, scene: usize, mut index: usize) -> Result<Vec<usize>, String> {
        let hierarchy = Hierarchy::read(&self.json)?;
        let mut path = Vec::new();
        loop {
            let parent = hierarchy.parents.get(index).ok_or("GLB 节点索引越界")?;
            if path.len() == hierarchy.parents.len() {
                return Err("GLB 父节点形成循环".into());
            }
            path.push(index);
            let Some(parent) = parent else {
                break;
            };
            index = *parent;
        }
        if !hierarchy.roots[index].contains(&scene) {
            return Err("GLB 节点不在此场景中".into());
        }
        path.reverse();
        Ok(path)
    }

    pub fn set_node_transform(&mut self, index: usize, transform: Transform) -> Result<(), String> {
        self.ensure_bone_unlocked(index)?;
        self.write_node_transform(index, transform)
    }

    // 骨架事务通过 BindingEdit 一次核对整批关节，避免逐个补偿子骨时反复解析集合。
    fn write_node_transform(&mut self, index: usize, transform: Transform) -> Result<(), String> {
        object_at(&self.json, "nodes", index)?;
        let transform = checked_trs(transform)?;
        write_trs(&mut self.json["nodes"][index], transform);
        Ok(())
    }

    pub fn node_world_matrix(&self, index: usize) -> Result<Mat4, String> {
        let hierarchy = Hierarchy::read(&self.json)?;
        let lineage = hierarchy.lineage(GlbParent::Node(index))?;
        accumulate(&self.json, &lineage)
    }

    /// 返回直属父节点相对 GLB 根的完整矩阵。不反求所选节点，因此也支持它已有零缩放。
    pub fn node_parent_matrix(&self, scene: usize, index: usize) -> Result<Mat4, String> {
        let mut lineage = self.node_lineage_in_scene(scene, index)?;
        lineage.pop(); // 节点自身旋转和缩放由独立的局部姿态读取。
        accumulate(&self.json, &lineage)
    }

    /// 复用 GLB 局部变换的精确检查，编辑器换坐标时也不能把剪切默默丢弃。
    pub fn decompose_node_matrix(matrix: Mat4) -> Result<Transform, String> {
        decompose(matrix)
    }

    /// 新建网格、人形与分离网格共用父节点检查和同级名称分配规则。
    pub fn new_mesh_name(&self, parent: GlbParent, label: &str) -> Result<String, String> {
        if let GlbParent::Node(parent) = parent { self.ensure_bone_unlocked(parent)?; }
        let children = self.children(parent)?;
        let names: HashSet<_> = children.iter().map(|node| node.name.as_str()).collect();
        (0..=children.len()).map(|ordinal| {
            if ordinal == 0 { label.to_owned() } else { format!("{label}.{ordinal:03}") }
        }).find(|name| !names.contains(name.as_str())).ok_or("无法为新网格分配名称".into())
    }

    pub fn create_folder(&mut self, parent: GlbParent, name: &str) -> Result<usize, String> {
        self.append_node(parent, json!({
            "name": checked_name(name)?, "extras": { "feathrise_folder": true },
        }))
    }

    fn append_node(&mut self, parent: GlbParent, node: Value) -> Result<usize, String> {
        if let GlbParent::Node(parent) = parent { self.ensure_bone_unlocked(parent)?; }
        child_indices(&self.json, parent)?;
        let index = list(&self.json, "nodes")?.len();
        push(&mut self.json, "nodes", node);
        attach(&mut self.json, parent, index);
        Ok(index)
    }

    /// 从场景层级移除空作者文件夹，保留其余 glTF 节点的索引。
    pub fn remove_empty_folder(&mut self, index: usize) -> Result<(), String> {
        let folder = self.node(index)?;
        let value = object_at(&self.json, "nodes", index)?;
        if !folder.folder || folder.mesh.is_some() || !folder.children.is_empty()
            || value.get("camera").is_some() || value.get("extensions").is_some()
        {
            return Err("只能删除没有内容的源 GLB 文件夹".into());
        }
        self.detach_empty_node(index)
    }

    fn detach_empty_node(&mut self, index: usize) -> Result<(), String> {
        check_unbound(&self.json, &HashSet::from([index]))?;
        self.check_rig_detach(|i| i == index)?;
        if loose_placements::animation_targets(&self.json)?.contains(&index) {
            return Err("此节点仍被动画引用，不能删除".into());
        }
        if list(&self.json, "nodes")?.iter().any(|node| node["extras"]["feathrise_detached_anchor"].as_u64() == Some(index as u64)) {
            return Err("此节点仍是待恢复摆放的锚点，不能删除".into());
        }
        let parent = Hierarchy::read(&self.json)?.parent(index)?;
        self.ensure_bones_unlocked([Some(index), parent.node()].into_iter().flatten())?;
        detach(&mut self.json, parent, index);
        Ok(())
    }

    pub fn rename_node(&mut self, index: usize, name: &str) -> Result<(), String> {
        self.ensure_bone_unlocked(index)?;
        let name = checked_name(name)?;
        // 旧模型的普通骨骼或网格也可能叫 Socket_*。只有新名称要成为挂点时才检查挂点约定。
        if name.starts_with(feathrise_scene_content::sockets::PREFIX) {
            self.check_socket_name(name, Some(index))?;
        }
        self.write_display_name("nodes", index, name)
    }

    pub fn rename_mesh(&mut self, index: usize, name: &str) -> Result<(), String> {
        let name = checked_name(name).map_err(|_| "请输入网格名称")?;
        self.write_display_name("meshes", index, name)
    }

    fn write_display_name(&mut self, key: &str, index: usize, name: &str) -> Result<(), String> {
        object_at(&self.json, key, index)?;
        self.json[key][index]["name"] = Value::String(name.into());
        Ok(())
    }

    /// 文件内移动保留节点序号、其余场景和所有资源。只有可无损变换父空间时才接纳换父。
    pub fn move_node(&mut self, index: usize, parent: GlbParent) -> Result<(), String> {
        self.move_node_checked(index, parent, |glb, basis| {
            let subtree = subtree_indices(&glb.json, index)?;
            check_unbound(&glb.json, &subtree)?;
            glb.check_rig_move(&subtree, index, parent)?;
            if let Some(transform) = preserved_local(&glb.json, index, basis)? {
                write_trs(&mut glb.json["nodes"][index], transform);
            }
            Ok(())
        })
    }

    /// 普通节点只改静置变换；关节还需用同一个父空间换算动作曲线。
    fn move_node_checked(&mut self, index: usize, parent: GlbParent,
        preserve: impl FnOnce(&mut Self, Mat4) -> Result<(), String>) -> Result<(), String> {
        child_indices(&self.json, parent)?;
        let hierarchy = Hierarchy::read(&self.json)?;
        let previous = hierarchy.parent(index)?;
        if previous == parent {
            return Ok(());
        }
        // 换父会同时修改两端的子节点表，源树拖放与骨骼工具必须遵守同一把集合锁。
        self.ensure_bones_unlocked([Some(index), previous.node(), parent.node()].into_iter().flatten())?;
        let previous_lineage = hierarchy.lineage(previous)?;
        let next_lineage = hierarchy.lineage(parent)?;
        if next_lineage.contains(&index) {
            return Err("不能将节点移动到自身或其子节点下".into());
        }
        let shared = previous_lineage
            .iter()
            .zip(&next_lineage)
            .take_while(|(a, b)| a == b)
            .count();
        let source = &previous_lineage[shared..];
        let destination = &next_lineage[shared..];
        check_static_ancestors(&self.json, source.iter().chain(destination).copied())?;
        // 同一动画祖先下改换静态父节点时，共有祖先的姿态相消；子树内的曲线可原样保留。
        let basis = invert(accumulate(&self.json, destination)?)? * accumulate(&self.json, source)?;
        preserve(self, basis)?;
        detach(&mut self.json, previous, index);
        attach(&mut self.json, parent, index);
        Ok(())
    }
}

fn ensure_scene_zero(json: &mut Value) -> Result<(), String> {
    if list(json, "scenes")?.is_empty() {
        json["scenes"] = json!([{ "nodes": [] }]);
        json["scene"] = json!(0);
    }
    Ok(())
}

struct Hierarchy {
    parents: Vec<Option<usize>>,
    roots: Vec<Vec<usize>>,
    scene_count: usize,
}

impl Hierarchy {
    fn read(json: &Value) -> Result<Self, String> {
        let nodes = list(json, "nodes")?;
        let scenes = list(json, "scenes")?;
        let mut parents = vec![None; nodes.len()];
        let mut roots = vec![Vec::new(); nodes.len()];
        for (index, node) in nodes.iter().enumerate() {
            for child in indices(node, "children")? {
                let parent = parents.get_mut(child).ok_or("GLB 子节点索引越界")?;
                if parent.replace(index).is_some() {
                    return Err("GLB 节点的父节点不唯一".into());
                }
            }
        }
        for (scene, value) in scenes.iter().enumerate() {
            for index in indices(value, "nodes")? {
                let node_roots = roots.get_mut(index).ok_or("GLB 场景根节点索引越界")?;
                if parents[index].is_some() || node_roots.last() == Some(&scene) {
                    return Err("GLB 场景根节点已经处于另一层级或在同一场景重复使用".into());
                }
                node_roots.push(scene);
            }
        }
        Ok(Self {
            parents,
            roots,
            scene_count: scenes.len(),
        })
    }

    fn parent(&self, node: usize) -> Result<GlbParent, String> {
        let parent = self.parents.get(node).ok_or("GLB 节点索引越界")?;
        match (parent, self.roots[node].as_slice()) {
            (Some(index), _) => Ok(GlbParent::Node(*index)),
            (None, [scene]) => Ok(GlbParent::Scene(*scene)),
            _ => Err("节点的所属场景不唯一".into()),
        }
    }

    fn lineage(&self, parent: GlbParent) -> Result<Vec<usize>, String> {
        let mut next = parent;
        let mut reverse = Vec::new();
        while let GlbParent::Node(node) = next {
            if reverse.len() == self.parents.len() {
                return Err("GLB 父节点形成循环".into());
            }
            reverse.push(node);
            next = self.parent(node)?;
        }
        let GlbParent::Scene(scene) = next else {
            unreachable!()
        };
        if scene >= self.scene_count {
            return Err("GLB 场景索引越界".into());
        }
        reverse.reverse();
        Ok(reverse)
    }
}

fn preserved_local(json: &Value, index: usize, basis: Mat4) -> Result<Option<Transform>, String> {
    let node = object_at(json, "nodes", index)?;
    if basis.abs_diff_eq(Mat4::IDENTITY, 1.0e-6) {
        return Ok(None);
    }
    check_static_ancestors(json, [index])?;
    decompose(basis * local_matrix(node)?).map(Some)
}

fn check_static_ancestors(
    json: &Value,
    nodes: impl IntoIterator<Item = usize>,
) -> Result<(), String> {
    let nodes: HashSet<_> = nodes.into_iter().collect();
    if nodes.is_empty() {
        return Ok(());
    }
    for clip in list(json, "animations")? {
        for channel in list(clip, "channels")? {
            let target = &channel["target"];
            let controlled = match transfer::animation_pointer(channel)? {
                Some(id) => (id.kind == "nodes").then_some(id.index),
                None if matches!(target["path"].as_str(), Some("translation" | "rotation" | "scale")) => {
                    index_field(target, "node").ok()
                }
                None => None,
            };
            if let Some(id) = controlled.filter(|id| nodes.contains(id)) {
                return Err(format!("父空间变化会改变已有动画姿态，受控节点 nodes[{id}]，请将节点移动到相同变换空间"));
            }
        }
    }
    Ok(())
}

fn check_unbound(json: &Value, subtree: &HashSet<usize>) -> Result<(), String> {
    for skin in list(json, "skins")? {
        let mut nodes = indices(skin, "joints")?;
        nodes.extend(skin.get("skeleton").map(index_value).transpose()?);
        if let Some(id) = nodes.into_iter().find(|node| subtree.contains(node)) {
            return Err(format!("该子树含蒙皮关节 nodes[{id}]，不能自动更改骨架层级"));
        }
    }
    for &index in subtree {
        if object_at(json, "nodes", index)?.get("skin").is_some() {
            return Err(format!("该子树含蒙皮网格 nodes[{index}]，不能自动移动绑定关系"));
        }
    }
    Ok(())
}

pub(super) fn subtree_indices(json: &Value, root: usize) -> Result<HashSet<usize>, String> {
    transfer::collect_subtrees(json, &[root], &std::sync::atomic::AtomicBool::new(false))
}

fn checked_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("请输入节点名称".into());
    }
    Ok(name)
}

fn accumulate(json: &Value, nodes: &[usize]) -> Result<Mat4, String> {
    nodes.iter().try_fold(Mat4::IDENTITY, |matrix, &node| {
        Ok(matrix * local_matrix(object_at(json, "nodes", node)?)?)
    })
}

fn read_trs(node: &Value) -> Result<Transform, String> {
    checked_trs(Transform {
        translation: Vec3::from_array(float_array(node.get("translation"), [0.0; 3])?),
        rotation: Quat::from_array(float_array(node.get("rotation"), [0.0, 0.0, 0.0, 1.0])?),
        scale: Vec3::from_array(float_array(node.get("scale"), [1.0; 3])?),
    })
}

pub(super) fn local_matrix(node: &Value) -> Result<Mat4, String> {
    if let Some(matrix) = node.get("matrix") {
        if ["translation", "rotation", "scale"]
            .iter()
            .any(|key| node.get(key).is_some())
        {
            return Err("GLB 节点同时使用了 matrix 与 TRS".into());
        }
        return Ok(Mat4::from_cols_array(&float_array(
            Some(matrix),
            [0.0; 16],
        )?));
    }
    Ok(read_trs(node)?.to_matrix())
}

fn invert(matrix: Mat4) -> Result<Mat4, String> {
    let determinant = matrix.determinant();
    if !determinant.is_finite() || determinant == 0.0 {
        return Err("目标父节点的变换不可逆".into());
    }
    Ok(matrix.inverse())
}

fn write_trs(node: &mut Value, transform: Transform) {
    node.as_object_mut()
        .expect("已校验 GLB 节点")
        .remove("matrix");
    node["translation"] = json!(transform.translation.to_array());
    node["rotation"] = json!(transform.rotation.to_array());
    node["scale"] = json!(transform.scale.to_array());
}

fn index_value(value: &Value) -> Result<usize, String> {
    value
        .as_u64()
        .and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| "GLB 索引无效".into())
}

fn list<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], String> {
    value.get(key).map_or(Ok(&[][..]), |value| {
        value
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| format!("GLB {key} 不是数组"))
    })
}

fn indices(value: &Value, key: &str) -> Result<Vec<usize>, String> {
    list(value, key)?.iter().map(index_value).collect()
}

fn object_at<'a>(json: &'a Value, key: &str, index: usize) -> Result<&'a Value, String> {
    list(json, key)?
        .get(index)
        .filter(|value| value.is_object())
        .ok_or_else(|| format!("GLB {key}[{index}] 不存在或无效"))
}

fn child_indices(json: &Value, parent: GlbParent) -> Result<Vec<usize>, String> {
    let (key, index, children) = parent.location();
    indices(object_at(json, key, index)?, children)
}

/// 网格与蒙皮均按节点独立发布，其他节点继续引用原资源。
#[derive(Clone, Copy)]
enum NodeResource { Mesh, Skin }

fn publish_node_resource(json: &mut Value, node: usize, original: usize, value: Value,
    shared: bool, kind: NodeResource) -> Result<(), String> {
    let (field, collection) = match kind { NodeResource::Mesh => ("mesh", "meshes"), NodeResource::Skin => ("skin", "skins") };
    if index_field(object_at(json, "nodes", node)?, field)? != original {
        return Err("模型节点的源网格或蒙皮已变化".into());
    }
    if shared {
        let replacement = list(json, collection)?.len();
        push(json, collection, value);
        json["nodes"][node][field] = json!(replacement);
    } else {
        json[collection][original] = value;
    }
    Ok(())
}

fn publish_node_mesh(json: &mut Value, node: usize, original: usize, mesh: Value, shared: bool) -> Result<(), String> {
    GlbStructure::check_mesh_modifier_write(object_at(json, "meshes", original)?)?;
    publish_node_resource(json, node, original, mesh, shared, NodeResource::Mesh)
}
fn push(value: &mut Value, key: &str, item: Value) {
    value
        .as_object_mut()
        .expect("已校验 GLB 对象")
        .entry(key)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .expect("已校验 GLB 数组")
        .push(item);
}

fn attach(json: &mut Value, parent: GlbParent, node: usize) {
    let (key, index, children) = parent.location();
    push(&mut json[key][index], children, json!(node));
}

fn detach(json: &mut Value, parent: GlbParent, node: usize) {
    let (key, index, children) = parent.location();
    let entry = json[key][index].as_object_mut().expect("已校验 GLB 父级");
    let values = entry
        .get_mut(children)
        .and_then(Value::as_array_mut)
        .expect("已确认旧父级关系");
    values.retain(|value| value.as_u64() != Some(node as u64));
    // Bevy 使用的 glTF 解析器要求场景保留 nodes，节点的 children 可以省略。
    if values.is_empty() && matches!(parent, GlbParent::Node(_)) {
        entry.remove(children);
    }
}
