//! 手动关节的选择、静置变换草稿与结构操作。不会直接写入模型文档。
use bevy::prelude::*;
use feathrise_editor_animation_model::{data::{AnimationDocument, BONE_LOCKED, JointEdit, PreviewJoint}, media::AssetPreviewState};
use super::types::{LANDMARKS, ManualAction, ManualText};
use std::{path::PathBuf, sync::{Arc, Weak}};

#[derive(Default)]
pub struct Tool {
    pub root: PathBuf,
    pub path: String,
    pub tab: u64,
    pub source: Weak<AnimationDocument>,
    pub slot: usize,
    pub pending: Option<usize>,
    pub structure: bool,
    pub collections_open: bool,
    pub collection: usize,
    pub refresh_collection: bool,
    /// 仅在受检的集合事务采用后切换集合。批选以 GLB 节点号排序，和 skin 局部槽位无关。
    pub pending_collection: Option<usize>,
    pub selected_joints: Arc<[usize]>,
    pub refresh_names: bool,
    /// XYZ、局部欧拉角、父序号、插入位置百分比、增量滚转角。
    pub values: [f32; 9],
    pub refresh: bool,
    pub dragged: bool,
}

impl Tool {
    pub fn matches(&self, preview: &AssetPreviewState) -> bool {
        preview.selected_tab == Some(self.tab) && preview.selected_path.as_deref() == Some(&self.path)
            && preview.external_preview.is_none()
    }

    pub fn count(&self) -> usize {
        self.source.upgrade().map_or(0, |doc| doc.skin_preview_topology().len())
    }

    pub fn select(&mut self, slot: usize, doc: &Arc<AnimationDocument>) {
        self.focus(slot, doc);
        self.selected_joints = self.node_at(self.selected()).as_slice().into();
    }

    fn focus(&mut self, slot: usize, doc: &Arc<AnimationDocument>) {
        let joints = doc.skin_preview_topology();
        self.slot = slot.min(joints.len().saturating_sub(1));
        self.source = Arc::downgrade(doc);
        self.refresh = true;
        self.refresh_names = true;
        self.values = [0.; 9];
        if let Some(joint) = joints.get(self.slot) {
            let pose = doc.nodes[joint.node].rest_transform();
            let (x, y, z) = pose.rotation.to_euler(EulerRot::XYZ);
            self.values = [pose.translation.x, pose.translation.y, pose.translation.z,
                x.to_degrees(), y.to_degrees(), z.to_degrees(), joint.parent.map_or(0., |p| (p + 1) as f32), 50., 0.];
        }
    }

    pub fn translation(&self) -> Vec3 { Vec3::from_slice(&self.values[..3]) }

    /// 复用人形校正的标记池，显示当前关节所在页。翻页和点选均按当前文档的关节槽定位。
    fn start(&self) -> usize { self.slot / LANDMARKS.len() * LANDMARKS.len() }
    pub fn selected(&self) -> usize { self.slot - self.start() }

    pub fn selected_nodes(&self) -> &[usize] { &self.selected_joints }

    pub fn node_at(&self, dot: usize) -> Option<usize> {
        Some(self.source.upgrade()?.skin_preview_topology().get(self.start() + dot)?.node)
    }

    /// 集合编辑不重排骨骼。批选直接借用上一次选择，切换模型或修改骨架后重新按活动骨骼定位。
    pub fn follow_document(&mut self, doc: &Arc<AnimationDocument>) {
        let previous = self.node_at(self.selected());
        let previous_solo = self.source.upgrade().and_then(|old| old.bone_solo());
        let slot = self.pending.take().and_then(|node| doc.joint_slot(node))
            .or_else(|| previous.and_then(|node| doc.joint_slot(node))).unwrap_or(self.slot);
        if let Some(index) = self.pending_collection.take() {
            self.collection = index;
            self.focus(slot, doc);
        } else {
            self.select(slot, doc);
        }
        self.collection = self.collection.min(doc.bone_collections().len().saturating_sub(1));
        // 标记复用当前关节所在页。打开单显或移出当前页最后一名成员时，跟随仍可见的关节。
        if let Some(index) = doc.bone_solo() {
            if previous_solo != Some(index) { self.collection = index; }
            if self.node_at(self.selected()).is_none_or(|node| !doc.bone_visible(node))
                && let Some(slot) = doc.bone_collections()[index].nodes.first().and_then(|&node| doc.joint_slot(node))
            {
                self.select(slot, doc);
            }
        }
        self.refresh_collection = true;
        if self.count() == 0 { self.structure = false; }
    }

    pub fn select_collection(&mut self, doc: &Arc<AnimationDocument>) {
        let Some(group) = doc.bone_collections().get(self.collection) else { return; };
        if let Some(slot) = group.nodes.first().and_then(|&node| doc.joint_slot(node)) {
            self.focus(slot, doc);
        }
        self.selected_joints = group.nodes.clone();
    }

    pub fn point(&self, dot: usize) -> Option<Vec3> {
        let doc = self.source.upgrade()?;
        let slot = self.start() + dot;
        let joint = *doc.skin_preview_topology().get(slot)?;
        if !doc.bone_visible(joint.node) { return None; }
        let local = if slot == self.slot { self.translation() } else { Vec3::from_array(doc.nodes[joint.node].translation) };
        Some(doc.joint_parent_world(slot)?.transform_point3(local))
    }

    pub fn name(&self) -> Option<String> {
        let doc = self.source.upgrade()?;
        Some(doc.nodes[doc.skin_preview_topology().get(self.slot)?.node].name.clone())
    }

    pub fn pick(&mut self, dot: usize) {
        self.pick_joint(dot, false);
    }

    pub fn pick_joint(&mut self, dot: usize, extend: bool) {
        if let Some(doc) = self.source.upgrade() {
            self.select_slot(self.start() + dot, extend, &doc);
        }
    }

    pub fn select_slot(&mut self, slot: usize, extend: bool, doc: &Arc<AnimationDocument>) {
        if !extend { return self.select(slot, doc); }
        let Some(&joint) = doc.skin_preview_topology().get(slot) else { return; };
        let mut nodes = self.selected_joints.to_vec();
        let focus = match nodes.binary_search(&joint.node) {
            Ok(at) => {
                nodes.remove(at);
                // 反选后不能让属性页继续编辑已移出选区的关节。
                nodes.first().and_then(|&id| doc.joint_slot(id)).unwrap_or(slot)
            }
            Err(at) => { nodes.insert(at, joint.node); slot }
        };
        self.focus(focus, doc);
        self.selected_joints = nodes.into();
    }

    pub fn move_to(&mut self, position: Vec3) {
        let Some(parent) = self.source.upgrade().and_then(|doc| doc.joint_parent_world(self.slot)) else { return; };
        let local = parent.inverse().transform_point3(position);
        if local.is_finite() {
            self.values[..3].copy_from_slice(&local.to_array());
            self.refresh = true;
        }
    }

    /// 输入值和画布标记共享静置草稿，先检查权限，拒绝时两者都保持文档值。
    pub fn editable_joint(&self, joints: &[PreviewJoint]) -> Result<usize, String> {
        let node = joints.get(self.slot).ok_or("当前模型尚无选中关节")?.node;
        if self.selected_joints.binary_search(&node).is_err() { return Err("请先选择骨骼关节".into()); }
        let doc = self.source.upgrade().ok_or("骨架文档已切换")?;
        if !doc.bone_visible(node) { return Err("请先显示选中的骨骼关节".into()); }
        if doc.bone_locked(node) { return Err(BONE_LOCKED.into()); }
        Ok(node)
    }

    pub fn command(&self, action: ManualAction, joints: &[PreviewJoint],
        text: impl Fn(ManualText) -> Result<String, String>) -> Result<JointEdit, String> {
        use ManualAction::*;
        if action == Root { return Ok(JointEdit::Add { parent: None, offset: Vec3::ZERO }); }
        let node = self.editable_joint(joints)?;
        Ok(match action {
            Extrude => JointEdit::Add { parent: Some(node), offset: Vec3::Y * 0.2 },
            Apply => JointEdit::Rest { node, translation: self.translation(), rotation: Quat::from_euler(
                EulerRot::XYZ, self.values[3].to_radians(), self.values[4].to_radians(), self.values[5].to_radians()) },
            Parent => {
                let p = self.values[6];
                if p.fract() != 0. || p < 0. || p > joints.len() as f32 { return Err("父关节序号不存在".into()); }
                let parent = (p as usize).checked_sub(1).map(|slot| joints[slot].node);
                JointEdit::Reparent { node, parent }
            }
            Rename => JointEdit::Rename { node, name: text(ManualText::Name)? },
            RenameBranch => JointEdit::RenameBranch {
                node, prefix: text(ManualText::Prefix)?, suffix: text(ManualText::Suffix)?,
            },
            Insert => JointEdit::Insert { node, factor: self.values[7] / 100. },
            Roll => JointEdit::Roll { node, degrees: self.values[8] },
            Dissolve => JointEdit::Dissolve { node },
            MergeParent => JointEdit::MergeParent { node },
            Delete => JointEdit::Delete { node },
            Mirror => JointEdit::Mirror { node },
            _ => return Err("无效的关节操作".into()),
        })
    }
}
