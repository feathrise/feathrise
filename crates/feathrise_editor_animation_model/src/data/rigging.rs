//! 控制骨骼是模型中可插帧的独立关节。约束只引用稳定节点编号，标准 GLB 轨道继续由原工作台处理。
mod bake;
pub use bake::check_cancel as check_bake_cancel;
mod mix;
pub use mix::MixLayer;
#[cfg(test)]
mod tests;

use super::{AnimationDocument, GlbParent, GlbStructure, Node, is_manual_joint, reader::read_nodes, verify_scene_mesh_edit};
use bevy::prelude::Vec3;
pub use feathrise_scene_content::rig::{BodyCollider, RigConstraint, RigDefinition, RigKind};
use serde_json::{Value, json};
use std::collections::HashSet;

const RIG: &str = "feathriseRig";
const BAKED: &str = "feathriseRigBaked";

#[derive(Clone, Debug, PartialEq)]
pub enum RigEdit {
    Add(RigConstraint),
    Replace { index: usize, constraint: RigConstraint },
    Remove { index: usize },
    AddController { name: String, translation: Vec3 },
    AddCollider(BodyCollider),
    ReplaceCollider { index: usize, collider: BodyCollider },
    RemoveCollider { index: usize },
}

impl AnimationDocument {
    /// 加载和结构事务已在后台解析并校验。视口和面板不重复读 JSON。
    pub fn rig(&self) -> &RigDefinition { &self.source.rig }

    /// 保存和结构变更后节点编号可能复用，弱引用只标识这一版骨架，不延长模型数据寿命。
    pub(crate) fn rig_source(&self) -> std::sync::Weak<GlbStructure> {
        std::sync::Arc::downgrade(&self.source.structure)
    }

    /// 复制、改名和撤销都按片段身份保留烘焙标记，避免在已求解的关键帧之上再解算一次。
    pub fn rig_is_baked(&self, clip: usize) -> bool {
        self.clips.get(clip).and_then(|clip| self.original_clip(clip.source_index))
            .is_some_and(|(_, raw)| raw["extras"][BAKED] == true)
    }
}

pub(super) fn read(json: &Value, nodes: &[Node]) -> Result<RigDefinition, String> {
    let rig = RigDefinition::decode(json)?;
    rig.validate(json, nodes)?;
    Ok(rig)
}

// 结构事务仍由编辑器负责，SDK 只识别配方、节点引用与拓扑。
trait RigStorage {
    fn validate(&self, json: &Value, nodes: &[Node]) -> Result<(), String>;
    fn write(&self, json: &mut Value) -> Result<(), String>;
}

impl RigStorage for RigDefinition {
    fn validate(&self, json: &Value, nodes: &[Node]) -> Result<(), String> {
        let mut seen = HashSet::new();
        for &i in &self.controllers {
            if !seen.insert(i) || !is_manual_joint(&json["nodes"][i]) {
                return Err("控制骨骼已失效或被重复登记".into());
            }
        }
        if !self.constraints.is_empty() || !self.colliders.is_empty() {
            crate::rig::validate_with_colliders(nodes, &self.constraints, &self.colliders)?;
        }
        Ok(())
    }

    fn write(&self, json: &mut Value) -> Result<(), String> {
        if self.controllers.is_empty() && self.constraints.is_empty() && self.colliders.is_empty() {
            if let Some(extras) = json.get_mut("extras").and_then(Value::as_object_mut) {
                extras.remove(RIG);
                if extras.is_empty() { json.as_object_mut().unwrap().remove("extras"); }
            }
            return Ok(());
        }
        if json.get("extras").is_none() { json["extras"] = json!({}); }
        let extras = json["extras"].as_object_mut().ok_or("GLB 的 extras 不是对象，不能安全写入约束")?;
        extras.insert(RIG.to_owned(), serde_json::to_value(self).map_err(|e| e.to_string())?);
        Ok(())
    }
}

impl GlbStructure {
    /// 移植和重组只摘离源节点，不会迁移文件级约束。仍在源文件中的索引不能指向孤立子树。
    pub(super) fn check_rig_detach(&self, contains: impl Fn(usize) -> bool) -> Result<(), String> {
        let rig = RigDefinition::decode(&self.json)?;
        if rig.references(&contains) {
            return Err("节点仍被骨骼约束或身体碰撞体引用，请先移除关联项".into());
        }
        if rig.controllers.iter().copied().any(contains) {
            return Err("控制器属于当前 GLB，不能随子树移出文件".into());
        }
        Ok(())
    }

    /// GLB 树内拖动保留编号。仅模拟实际受影响的换父，先查环和受控链再写入原节点。
    pub(super) fn check_rig_move(&self, subtree: &HashSet<usize>, node: usize, parent: GlbParent) -> Result<(), String> {
        let rig = RigDefinition::decode(&self.json)?;
        if !rig.references(|i| subtree.contains(&i)) { return Ok(()); }
        let before = read_nodes(&self.json)?;
        let mut after = before.clone();
        after[node].parent = match parent { GlbParent::Node(i) => Some(i), GlbParent::Scene(_) => None };
        crate::rig::validate_with_colliders(&after, &rig.constraints, &rig.colliders)?;
        crate::rig::preserve_chains(&before, &after, &rig.constraints)
    }

    /// 与其他结构操作共用事务，任何失败均不替换作者草稿。仅创建控制器时返回新增的节点编号。
    pub fn edit_rig(&mut self, edit: RigEdit) -> Result<Option<usize>, String> {
        verify_scene_mesh_edit(self)?;
        let mut draft = self.clone();
        let mut rig = RigDefinition::decode(&draft.json)?;
        // 碰撞端点只读，允许来自锁定集合。修改公共碰撞体会改变所有弹簧受控骨的约束。
        if matches!(&edit, RigEdit::AddCollider(_) | RigEdit::ReplaceCollider { .. } | RigEdit::RemoveCollider { .. }) {
            self.ensure_bones_unlocked(rig.constraints.iter()
                .filter(|c| matches!(c.kind, RigKind::Spring { .. })).map(|c| c.node))?;
        }
        let mut selected = None;
        let changed = match edit {
            RigEdit::Add(constraint) => {
                rig.constraints.push(constraint);
                [Some(constraint), None]
            }
            RigEdit::Replace { index, constraint } => {
                let previous = rig.constraints.get_mut(index).ok_or("约束已改变，请重新选择")?;
                if *previous == constraint { return Err("约束设置没有变化".into()); }
                [Some(std::mem::replace(previous, constraint)), Some(constraint)]
            }
            RigEdit::Remove { index } => {
                if index >= rig.constraints.len() { return Err("约束已改变，请重新选择".into()); }
                [Some(rig.constraints.remove(index)), None]
            }
            RigEdit::AddCollider(collider) => {
                rig.colliders.push(collider);
                [None, None]
            }
            RigEdit::ReplaceCollider { index, collider } => {
                let previous = rig.colliders.get_mut(index).ok_or("身体碰撞体已改变，请重新选择")?;
                if *previous == collider { return Err("身体碰撞体设置没有变化".into()); }
                *previous = collider;
                [None, None]
            }
            RigEdit::RemoveCollider { index } => {
                if index >= rig.colliders.len() { return Err("身体碰撞体已改变，请重新选择".into()); }
                rig.colliders.remove(index);
                [None, None]
            }
            RigEdit::AddController { name, translation } => {
                let node = draft.append_controller(name, translation)?;
                rig.controllers.push(node);
                selected = Some(node);
                [None, None]
            }
        };
        let nodes = read_nodes(&draft.json)?;
        // 约束可继续读取锁定的目标。只保护修改前后的受控骨与 IK 末端，求值和播放不受影响。
        for constraint in changed.into_iter().flatten() {
            let driven = crate::rig::driven(&nodes, constraint)?;
            self.ensure_bones_unlocked(std::iter::once(constraint.node).chain(driven))?;
        }
        rig.validate(&draft.json, &nodes)?;
        rig.write(&mut draft.json)?;
        *self = draft;
        Ok(selected)
    }

    /// 删除保留节点占位，不能仅靠索引有没有越界判定安全。约束仍在引用时应保留原关节。
    pub(super) fn recheck_rig(&mut self, previous: &Self, removed: Option<usize>) -> Result<(), String> {
        if self.json["extras"].get(RIG).is_none() { return Ok(()); }
        let mut rig = RigDefinition::decode(&self.json)?;
        if let Some(node) = removed {
            if rig.references(|i| i == node) {
                return Err("节点仍被骨骼约束或身体碰撞体引用，请先移除关联项".into());
            }
            if let Some(index) = rig.controllers.iter().position(|&id| id == node) {
                rig.controllers.remove(index);
                rig.write(&mut self.json)?;
            }
        }
        let nodes = read_nodes(&self.json)?;
        rig.validate(&self.json, &nodes)?;
        if !rig.constraints.is_empty() {
            crate::rig::preserve_chains(&read_nodes(&previous.json)?, &nodes, &rig.constraints)?;
        }
        Ok(())
    }
}
