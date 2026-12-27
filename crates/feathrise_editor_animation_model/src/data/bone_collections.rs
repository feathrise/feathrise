//! 骨骼集合只描述作者视图。成员引用 GLB 节点，蒙皮槽、动画通道和骨骼层级均沿用原身份。

use super::{AnimationDocument, GlbStructure, structure::joint_set};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::{HashMap, HashSet}, sync::Arc};

#[cfg(test)]
mod tests;

pub(super) const KEY: &str = "feathriseBoneCollections";
pub const BONE_LOCKED: &str = "骨骼集合已锁定，请先解锁再编辑";
const MISSING: &str = "骨骼集合已改变，请重新选择";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoneCollection {
    pub name: String,
    #[serde(with = "members")]
    pub nodes: Arc<[usize]>,
    pub color: [u8; 3],
    pub visible: bool,
    pub locked: bool,
}

// 只在文件和文档交接时分配成员表，批量选择直接共享已排序的快照。
mod members {
    use super::*;

    pub fn serialize<S: serde::Serializer>(nodes: &[usize], serializer: S) -> Result<S::Ok, S::Error> {
        nodes.serialize(serializer)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Arc<[usize]>, D::Error> {
        let mut nodes = Vec::<usize>::deserialize(de)?;
        nodes.sort_unstable();
        nodes.dedup();
        Ok(nodes.into())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoneCollectionEdit {
    Create { name: String, color: [u8; 3] },
    Rename { index: usize, name: String },
    Delete { index: usize },
    SetVisible { index: usize, visible: bool },
    SetLocked { index: usize, locked: bool },
    SetColor { index: usize, color: [u8; 3] },
    SetSolo { index: usize, solo: bool },
    Add { index: usize, nodes: Arc<[usize]> },
    Remove { index: usize, nodes: Arc<[usize]> },
}

#[derive(Clone, Debug, Default)]
struct BoneDisplay {
    color: Option<[u8; 3]>,
    locked: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BoneCollections {
    groups: Vec<BoneCollection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    solo: Option<usize>,
    #[serde(skip)]
    by_node: HashMap<usize, BoneDisplay>,
}

impl AnimationDocument {
    pub fn bone_collections(&self) -> &[BoneCollection] { &self.source.bone_collections.groups }
    pub fn bone_solo(&self) -> Option<usize> { self.source.bone_collections.solo }
    pub fn bone_locked(&self, node: usize) -> bool {
        self.source.bone_collections.by_node.get(&node).is_some_and(|state| state.locked)
    }
    pub fn bone_visible(&self, node: usize) -> bool {
        // 单显只过滤预览骨骼。普通动画目标和独立挂点继续沿用原有手柄与拾取。
        self.source.bone_collections.by_node.get(&node)
            .map_or_else(|| self.bone_solo().is_none() || self.joint_slot(node).is_none(),
                |state| state.color.is_some())
    }
    pub fn bone_color(&self, node: usize) -> Option<[u8; 3]> {
        self.source.bone_collections.by_node.get(&node)?.color
    }
}

impl BoneCollections {
    fn decode(json: &Value) -> Result<Self, String> {
        let Some(value) = json["extras"].get(KEY) else { return Ok(Self::default()); };
        let data = Self::deserialize(value).map_err(|e| format!("无法读取骨骼集合：{e}"))?;
        if data.solo.is_some_and(|index| index >= data.groups.len()) { return Err(MISSING.into()); }
        data.check_names()?;
        Ok(data)
    }

    fn check_names(&self) -> Result<(), String> {
        let mut names = HashSet::new();
        for group in &self.groups {
            let name = group.name.trim();
            if name.is_empty() { return Err("请输入骨骼集合名称".into()); }
            if !names.insert(name.to_lowercase()) { return Err(format!("骨骼集合名称重复：{name}")); }
        }
        Ok(())
    }

    fn check_members(&self, json: &Value, added: &[usize]) -> Result<(), String> {
        if added.is_empty() && self.groups.iter().all(|group| group.nodes.is_empty()) { return Ok(()); }
        let joints = joint_set(json)?;
        let count = super::reader::array(json, "nodes").len();
        if self.groups.iter().flat_map(|group| group.nodes.iter()).chain(added)
            .any(|id| *id >= count || !joints.contains(id)) {
            return Err("集合成员必须是当前模型中的骨骼".into());
        }
        Ok(())
    }

    fn checked(json: &Value, added: &[usize]) -> Result<Self, String> {
        let data = Self::decode(json)?;
        data.check_members(json, added)?;
        Ok(data)
    }

    pub(super) fn read(json: &Value) -> Result<Self, String> {
        let mut data = Self::checked(json, &[])?;
        // 只在后台加载文档时构建反查表。重叠成员取首个可见颜色，任一集合锁定都禁止修改。
        for (index, group) in data.groups.iter().enumerate() {
            let visible = data.solo.map_or(group.visible, |solo| solo == index);
            for &node in group.nodes.iter() {
                let state = data.by_node.entry(node).or_default();
                state.locked |= group.locked;
                if visible { state.color.get_or_insert(group.color); }
            }
        }
        Ok(data)
    }

    fn write(&self, json: &mut Value) -> Result<bool, String> {
        if self.groups.is_empty() {
            let Some(extras) = json.get_mut("extras").and_then(Value::as_object_mut) else { return Ok(false); };
            let changed = extras.remove(KEY).is_some();
            if changed && extras.is_empty() { json.as_object_mut().unwrap().remove("extras"); }
            return Ok(changed);
        }
        let value = serde_json::to_value(self).map_err(|e| e.to_string())?;
        if json["extras"].get(KEY) == Some(&value) { return Ok(false); }
        if json.get("extras").is_none() { json["extras"] = json!({}); }
        json["extras"].as_object_mut().ok_or("GLB 的 extras 不是对象，无法安全写入骨骼集合")?
            .insert(KEY.to_owned(), value);
        Ok(true)
    }

    fn group(&mut self, index: usize) -> Result<&mut BoneCollection, String> {
        self.groups.get_mut(index).ok_or_else(|| MISSING.into())
    }

    fn edit(&mut self, edit: BoneCollectionEdit) -> Result<(), String> {
        use BoneCollectionEdit::*;
        match edit {
            Create { name, color } => self.groups.push(BoneCollection {
                name: name.trim().into(), color, nodes: Arc::default(), visible: true, locked: false,
            }),
            Rename { index, name } => self.group(index)?.name = name.trim().into(),
            Delete { index } => {
                self.group(index)?;
                self.groups.remove(index);
                self.solo = self.solo.filter(|&id| id != index).map(|id| if id > index { id - 1 } else { id });
            }
            SetVisible { index, visible } => self.group(index)?.visible = visible,
            SetLocked { index, locked } => self.group(index)?.locked = locked,
            SetColor { index, color } => self.group(index)?.color = color,
            SetSolo { index, solo } => {
                self.group(index)?;
                if solo { self.solo = Some(index); }
                else if self.solo == Some(index) { self.solo = None; }
            }
            Add { index, nodes } => {
                let group = self.group(index)?;
                let mut next = group.nodes.to_vec();
                next.extend_from_slice(&nodes);
                next.sort_unstable();
                next.dedup();
                group.nodes = next.into();
            }
            Remove { index, nodes } => {
                let group = self.group(index)?;
                let removed: HashSet<_> = nodes.iter().copied().collect();
                group.nodes = group.nodes.iter().copied().filter(|id| !removed.contains(id)).collect();
            }
        }
        self.check_names()
    }

    fn remove_members(&mut self, removed: impl Fn(usize) -> bool) {
        for group in &mut self.groups {
            if group.nodes.iter().copied().any(&removed) {
                group.nodes = group.nodes.iter().copied().filter(|&id| !removed(id)).collect();
            }
        }
    }

    /// 另存与跨文件移动共用节点映射。仅保留在目标仍是关节的成员，不让同名集合覆盖目标的锁和显隐。
    pub(super) fn project(&self, mapping: &HashMap<usize, usize>, destination: &mut Value,
        existing: Option<Self>) -> Result<bool, String> {
        if !self.groups.iter().any(|group| group.nodes.iter().any(|id| mapping.contains_key(id))) {
            return Ok(false);
        }
        let joints = joint_set(destination)?;
        let copy_solo = existing.is_none();
        let mut target = existing.unwrap_or_default();
        let mut names: HashSet<_> = target.groups.iter().map(|g| g.name.trim().to_lowercase()).collect();
        let first = target.groups.len();
        for (index, group) in self.groups.iter().enumerate() {
            // 两种输出流程都按原节点序号递增分配新编号，映射后成员仍有序。
            let nodes: Arc<[usize]> = group.nodes.iter().filter_map(|id| mapping.get(id).copied())
                .filter(|node| joints.contains(node)).collect();
            if nodes.is_empty() { continue; }
            let mut name = group.name.clone();
            let mut suffix = 1;
            while !names.insert(name.trim().to_lowercase()) {
                name = format!("{}.{suffix:03}", group.name);
                suffix += 1;
            }
            if copy_solo && self.solo == Some(index) { target.solo = Some(target.groups.len()); }
            target.groups.push(BoneCollection { name, nodes, ..group.clone() });
        }
        if target.groups.len() == first { return Ok(false); }
        target.write(destination)
    }
}

impl GlbStructure {
    /// 手工骨架与原生绑骨都在追加前检查旧表，避免失效编号意外引用新关节。
    pub fn check_bone_collection_indices(json: &Value) -> Result<(), String> {
        BoneCollections::checked(json, &[]).map(drop)
    }

    /// 在现有结构事务的候选内完成校验与替换，无变化时跳过历史和文件重编码。
    pub fn edit_bone_collection(&mut self, edit: BoneCollectionEdit) -> Result<bool, String> {
        // 先校验既有成员和新增成员，删除也不能覆盖只读保留的未知或失效定义。
        let added: &[usize] = match &edit { BoneCollectionEdit::Add { nodes, .. } => nodes, _ => &[] };
        let mut data = BoneCollections::checked(&self.json, added)?;
        data.edit(edit)?;
        data.write(&mut self.json)
    }

    pub fn ensure_bone_unlocked(&self, node: usize) -> Result<(), String> {
        self.ensure_bones_unlocked([node])
    }

    pub fn ensure_bones_unlocked(&self, nodes: impl IntoIterator<Item = usize>) -> Result<(), String> {
        if self.json["extras"].get(KEY).is_none() { return Ok(()); }
        // 与文档读取一致，无法识别的集合只读保留，不影响普通网格、挂点等无关编辑。
        let Ok(data) = BoneCollections::decode(&self.json) else { return Ok(()); };
        if nodes.into_iter().any(|node| data.groups.iter().any(|group|
            group.locked && group.nodes.binary_search(&node).is_ok()))
            && data.check_members(&self.json, &[]).is_ok() {
            return Err(BONE_LOCKED.into());
        }
        Ok(())
    }

    pub(super) fn remove_bone_member(&mut self, previous: &Self, node: usize) -> Result<(), String> {
        if previous.json["extras"].get(KEY).is_some() {
            let mut data = BoneCollections::checked(&previous.json, &[])?;
            data.remove_members(|id| id == node);
            data.write(&mut self.json)?;
        }
        Ok(())
    }

    /// 预先准备源集合的替换值，目标文件完整采用后才能从源集合移出成员。
    pub(super) fn transfer_bone_collections(&self, mapping: &HashMap<usize, usize>,
        target: &Self, destination: &mut Value) -> Result<Option<Value>, String> {
        // 上游已排除蒙皮骨骼，普通子树的移动不需要解释或写入任何未知集合。
        if (self.json["extras"].get(KEY).is_none() && target.json["extras"].get(KEY).is_none())
            || !mapping.keys().any(|&id| super::is_manual_joint(&self.json["nodes"][id])) {
            return Ok(None);
        }
        let existing = BoneCollections::checked(&target.json, &[])?;
        let mut data = BoneCollections::checked(&self.json, &[])?;
        if !data.project(mapping, destination, Some(existing))? { return Ok(None); }
        data.remove_members(|id| mapping.contains_key(&id));
        serde_json::to_value(data).map(Some).map_err(|e| e.to_string())
    }
}
