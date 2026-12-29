//! 主场景的对象级建模。来源文件保留原节点供联合保存核验，摆放变动和几何共用一次历史。

use super::*;
use feathrise_scene_content::{ScenePlacementRecord, ScenePlacementsAsset};
use feathrise_scene_glb::{read_scene_placements, replace_scene_author_placements};

/// 仅主场景需要同时修改摆放。外链和文件标签直接由同一份 GLB 管理节点。
pub enum MainMeshChange {
    Origin(Vec3),
    Separate,
    Consume { index: usize, record: ScenePlacementRecord },
}

pub struct Companion {
    index: usize,
    pub record: ScenePlacementRecord,
    added: bool,
}

impl Companion {
    pub fn adding(&self, undoing: bool) -> bool { self.added != undoing }
}

impl SurfaceState {
    /// B 在 A 前面时，删除后 A 的下标会改变。撤销时必须先校验新下标，再按原顺序恢复。
    pub fn after_index(&self) -> usize {
        match &self.companion {
            Some(other) if other.added && other.index <= self.index => self.index + 1,
            Some(other) if !other.added && other.index < self.index => self.index - 1,
            _ => self.index,
        }
    }

    pub fn validate_records(&self, records: &[ScenePlacementRecord], undoing: bool) -> Result<(), String> {
        let (index, current) = if undoing { (self.after_index(), &self.after) } else { (self.index, &self.before) };
        if records.get(index) != Some(current) { return Err("网格历史的目标对象已变化".into()); }
        if let Some(other) = &self.companion {
            if other.adding(undoing) {
                if other.index > records.len() || records.iter().any(|r| r.id == other.record.id) {
                    return Err("网格历史的对象位置或 ID 已失效".into());
                }
            } else if records.get(other.index) != Some(&other.record) || other.index == index {
                return Err("网格历史的另一对象已变化".into());
            }
        }
        Ok(())
    }

    /// 仅在同帧 validate_records 和预览检查成功后调用，不留只替换了 A 的中间状态。
    pub fn apply_records(&self, records: &mut Vec<ScenePlacementRecord>, undoing: bool) {
        if let Some(other) = &self.companion {
            if other.adding(undoing) { records.insert(other.index, other.record.clone()); }
            else { records.remove(other.index); }
        }
        if undoing { records[self.index] = self.before.clone(); }
        else { records[self.after_index()] = self.after.clone(); }
    }
}

impl MainMeshChange {
    pub(super) fn resolve(self, structure: &GlbStructure, staged: &ScenePlacementsAsset,
        active: &mut ScenePlacementRecord, active_index: usize, node: usize)
        -> Result<Option<Companion>, String> {
        let companion = match self {
            Self::Origin(local) => {
                // 以本次冻结的摆放为准。未保存的姿态可能与源节点不同。
                if active.height_mode != feathrise_scene_content::ScenePlacementHeightMode::FixedHeight {
                    return Err("请先将摆放设为固定高度，再设置原点".into());
                }
                let shift = active.rotation() * (Vec3::from_array(active.scale) * local);
                let origin = Vec3::from_array(active.translation) + shift;
                if !origin.is_finite() || origin.to_array() == active.translation {
                    return Err("原点超出当前摆放可保存的精度".into());
                }
                active.translation = origin.to_array();
                return Ok(None);
            }
            Self::Consume { index, record } => Companion { index, record, added: false },
            Self::Separate => {
                // SDK 按节点树前序保存。新兄弟紧邻叶子，存在后代时放在 A 之前，避免打断子树。
                let index = active_index + usize::from(structure.node(node)?.children.is_empty());
                // 分离约定追加一个兄弟节点。覆盖未保存的变换、分组等属性，不复制活动对象的玩法组件。
                let id = structure.json()["nodes"].as_array().and_then(|nodes| nodes.last())
                    .and_then(|node| node["extras"]["feathrise_id"].as_str()).ok_or("分离节点缺少场景 ID")?;
                let created = staged.placements.iter().find(|r| r.id == id && r.id != active.id)
                    .ok_or("分离后场景未识别新网格")?;
                let mut record = with_native_mesh(active, created);
                record.id = created.id.clone();
                let editor = Arc::make_mut(&mut record.editor);
                editor.components.clear();
                editor.name = created.editor.name.clone();
                Companion { index, record, added: true }
            }
        };
        Ok(Some(companion))
    }
}

/// 打开 A 和补入 B 走相同的 SDK 物化逻辑，不假定两个未保存对象各自打开时的节点号不同。
pub(super) fn materialize_builtin(base: &[u8], path: &str, staged: &mut ScenePlacementsAsset,
    record: &ScenePlacementRecord) -> Result<Option<Vec<u8>>, String> {
    if let Some(target) = staged.placements.iter_mut().find(|r| r.id == record.id) {
        if !target.asset_target.is_builtin_mesh() { return Err("内置网格配方已变化".into()); }
        target.asset_target = record.asset_target.clone();
    } else {
        staged.placements.push(record.clone());
    }
    replace_scene_author_placements(base, path, staged)
}

impl SurfaceDraft {
    pub fn with_operand(&self, record: &ScenePlacementRecord, cancel: &AtomicBool)
        -> Result<(Arc<AnimationDocument>, usize), String> {
        check_edit_cancel(cancel)?;
        let input = &self.input;
        if record.id == input.record.id || !record.editor.selectable() { return Err("请选择另一可编辑的网格作为 B".into()); }
        if !record.editor.components.is_empty() || record.courtyard.is_some() || record.building_preset_id.is_some()
            || record.terrain_patch.is_some() || input.motion.has_placement_track(&record.id) {
            return Err("B 含组件、场景动画或专用对象绑定，不能随合并删除".into());
        }
        let base = self.document.encode()?;
        let mut staged = read_scene_placements(&base, &input.path)?;
        if staged.scene_id != input.object.scene_id { return Err("网格来源场景已变化".into()); }
        let bytes = if record.asset_target.is_builtin_mesh() {
            materialize_builtin(&base, &input.path, &mut staged, record)?
        } else { None };
        check_edit_cancel(cancel)?;
        let directory = input.motion.refresh_file(self.document.source_path(), bytes.as_deref().unwrap_or(&base), &staged)?;
        let file = directory.main_file().ok_or("主场景目录不可用")?;
        if file.scene_node(&input.record.id).is_none_or(|n| n.index != self.node) { return Err("活动网格身份已变化".into()); }
        let node = file.scene_node(&record.id).ok_or("主场景找不到 B")?.index;
        let document = if let Some(bytes) = bytes {
            let mut document = self.frozen.external.open_document(bytes)?;
            document.follow_structure_disk(&self.document);
            Arc::new(document)
        } else { self.document.clone() };
        Ok((document, node))
    }
}
