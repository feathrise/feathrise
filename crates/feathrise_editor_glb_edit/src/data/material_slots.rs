//! 以节点和图元定位实例槽。本地覆盖与导入共用槽写入，其他实例继续引用原网格。

use super::{AnimationDocument, reader::array};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MaterialSlot {
    pub node: usize,
    pub primitive: usize,
}

/// 拖入纹理时由作者明确指定。颜色空间取决于槽位，同一张图也可能有不同的采样器。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextureSlot {
    BaseColor,
    Normal,
    MetallicRoughness,
    Occlusion,
    Emissive,
}

impl MaterialSlot {
    /// 调用方已取得该实例独占的网格描述。只写明示图元，默认材质在 glTF 中省略字段。
    pub(super) fn write(self, mesh: &mut Value, material: Option<usize>) -> Result<(), String> {
        let primitive = mesh.get_mut("primitives")
            .and_then(|list| list.get_mut(self.primitive))
            .and_then(Value::as_object_mut)
            .ok_or("所选对象或图元槽已改变")?;
        if let Some(material) = material {
            primitive.insert("material".into(), json!(material));
        } else {
            primitive.remove("material");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MaterialChange {
    slot: MaterialSlot,
    before: Option<usize>,
    after: usize,
}

impl MaterialChange {
    /// 只读历史要指向操作当时的节点和图元，不能借用当前选择。
    pub fn slot(&self) -> MaterialSlot { self.slot }
}

type Overrides = BTreeMap<MaterialSlot, Option<usize>>;

/// 仅第一次编辑时在后台冻结网格 JSON 和实例引用。跨保存撤销仍能还原原先的共享关系。
#[derive(Debug)]
struct MeshOrigin {
    meshes: Vec<Value>,
    references: Vec<Option<usize>>,
    users: Vec<usize>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct MaterialDraft {
    origin: Option<Arc<MeshOrigin>>,
    current: Arc<Overrides>,
    written: Arc<Overrides>,
}

fn index(value: &Value) -> Option<usize> {
    usize::try_from(value.as_u64()?).ok()
}

impl MeshOrigin {
    fn read(file: &Value) -> Result<Self, String> {
        let meshes = array(file, "meshes").to_vec();
        let mut users = vec![0; meshes.len()];
        let mut references = Vec::with_capacity(array(file, "nodes").len());
        for node in array(file, "nodes") {
            let mesh = node
                .get("mesh")
                .map(|mesh| index(mesh).ok_or("节点网格索引无效"))
                .transpose()?;
            if let Some(id) = mesh {
                *users.get_mut(id).ok_or("节点引用不存在的网格")? += 1;
            }
            references.push(mesh);
        }
        Ok(Self {
            meshes,
            users,
            references,
        })
    }
}

pub(super) fn has_material_choices(json: &Value) -> bool {
    !array(json, "materials").is_empty() && !array(json, "meshes").is_empty()
}

impl AnimationDocument {
    /// 面材质工具和原图元槽都从当前文档读材质表。切换目标不复制整份材质目录。
    pub fn material_count(&self) -> usize {
        array(&self.source.json, "materials").len()
    }

    pub fn material_name(&self, material: usize) -> Option<&str> {
        array(&self.source.json, "materials").get(material)?.get("name")?.as_str()
    }

    /// 配方跟随材质，运行端只需要标准 glTF 通道。借用当前版本，避免在 UI 线程复制外部数据。
    pub fn material_nodes(&self, material: usize) -> Option<&Value> {
        array(&self.source.json, "materials").get(material)?.pointer("/extras/feathriseMaterialNodes")
    }

    /// 独立文件允许接收另一个标签的材质。是否已有本地可选材质只影响场景内替换。
    pub fn can_replace_material(&self, node: usize) -> bool {
        !self.read_only && self.material_slot_count(node) > 0
    }

    fn material_mesh(&self, node: usize) -> Option<&Value> {
        if let Some(origin) = &self.materials.origin {
            return origin.meshes.get((*origin.references.get(node)?)?);
        }
        let mesh = self.disk_mesh_index(node)?;
        array(&self.source.json, "meshes").get(mesh)
    }

    pub fn disk_mesh_index(&self, node: usize) -> Option<usize> {
        index(self.source.json.get("nodes")?.get(node)?.get("mesh")?)
    }

    pub fn material_slot_count(&self, node: usize) -> usize {
        self.material_mesh(node)
            .map_or(0, |mesh| array(mesh, "primitives").len())
    }

    /// 外层 None 表示槽不存在，内层 None 是 glTF 合法的默认材质。
    pub fn slot_material(&self, slot: MaterialSlot) -> Option<Option<usize>> {
        let primitive = array(self.material_mesh(slot.node)?, "primitives").get(slot.primitive)?;
        Some(
            self.materials
                .current
                .get(&slot)
                .copied()
                .unwrap_or_else(|| primitive.get("material").and_then(index)),
        )
    }

    pub fn material_changes(&self) -> &Arc<BTreeMap<MaterialSlot, Option<usize>>> {
        &self.materials.current
    }

    pub fn has_material_draft(&self) -> bool {
        self.materials.origin.is_some()
    }

    pub fn plan_material(
        &self,
        slot: MaterialSlot,
        material: usize,
    ) -> Result<MaterialChange, String> {
        if self.read_only {
            return Err("该文件只读，不能替换材质槽".into());
        }
        array(&self.source.json, "materials")
            .get(material)
            .ok_or("所选材质不存在")?;
        let before = self.slot_material(slot).ok_or("所选对象或图元槽已改变")?;
        if before == Some(material) {
            return Err("该图元已经使用所选材质".into());
        }
        Ok(MaterialChange {
            slot,
            before,
            after: material,
        })
    }

    pub(crate) fn apply_material(
        &mut self,
        edit: &MaterialChange,
        forward: bool,
    ) -> Result<(), String> {
        let (from, to) = if forward {
            (edit.before, Some(edit.after))
        } else {
            (Some(edit.after), edit.before)
        };
        if self.slot_material(edit.slot) != Some(from) {
            return Err("材质槽已经改变，请重新选择".into());
        }
        if self.materials.origin.is_none() {
            self.materials.origin = Some(Arc::new(MeshOrigin::read(&self.source.json)?));
        }
        let origin = self.material_mesh(edit.slot.node).ok_or("缺少原网格")?["primitives"]
            [edit.slot.primitive]
            .get("material")
            .and_then(index);
        let changes = Arc::make_mut(&mut self.materials.current);
        if to == origin {
            changes.remove(&edit.slot);
        } else {
            changes.insert(edit.slot, to);
        }
        Ok(())
    }
}

impl MaterialDraft {
    pub(super) fn rebase(&mut self) {
        self.written = self.current.clone();
    }

    pub(super) fn changed(&self) -> bool {
        !Arc::ptr_eq(&self.current, &self.written) && self.current != self.written
    }

    pub(super) fn encode(&self, json: &mut Value) -> Result<bool, String> {
        if !self.changed() {
            return Ok(false);
        }
        let origin = self.origin.as_ref().ok_or("缺少原材质槽布局")?;
        let mut meshes = origin.meshes.clone();
        let nodes = json["nodes"].as_array_mut().ok_or("GLB 节点列表无效")?;
        for (node, mesh) in nodes.iter_mut().zip(&origin.references) {
            if let Some(mesh) = mesh {
                node["mesh"] = json!(mesh);
            }
        }
        let mut instance = None;
        let mut mesh_id = 0;
        for (&slot, &material) in self.current.iter() {
            if instance != Some(slot.node) {
                let source = origin.references[slot.node].ok_or("图元所属节点缺少网格")?;
                mesh_id = if origin.users[source] > 1 {
                    // 只复制 mesh/primitive 描述。其他节点及所有 accessor 的原索引都保持。
                    meshes.push(origin.meshes[source].clone());
                    meshes.len() - 1
                } else {
                    source
                };
                nodes[slot.node]["mesh"] = json!(mesh_id);
                instance = Some(slot.node);
            }
            slot.write(&mut meshes[mesh_id], material)?;
        }
        json["meshes"] = Value::Array(meshes);
        Ok(true)
    }
}
