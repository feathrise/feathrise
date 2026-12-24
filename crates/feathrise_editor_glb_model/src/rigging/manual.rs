//! 手动关节的选择、静置变换草稿与结构操作。不会直接写入模型文档。
use bevy::prelude::*;
use feathrise_editor_animation_model::{data::{AnimationDocument, JointEdit, PreviewJoint}, media::AssetPreviewState};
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

    pub fn point(&self, dot: usize) -> Option<Vec3> {
        let doc = self.source.upgrade()?;
        let slot = self.start() + dot;
        let joint = *doc.skin_preview_topology().get(slot)?;
        let local = if slot == self.slot { self.translation() } else { Vec3::from_array(doc.nodes[joint.node].translation) };
        Some(doc.joint_parent_world(slot)?.transform_point3(local))
    }

    pub fn name(&self) -> Option<String> {
        let doc = self.source.upgrade()?;
        Some(doc.nodes[doc.skin_preview_topology().get(self.slot)?.node].name.clone())
    }

    pub fn pick(&mut self, dot: usize) {
        if let Some(doc) = self.source.upgrade() { self.select(self.start() + dot, &doc); }
    }

    pub fn move_to(&mut self, position: Vec3) {
        let Some(parent) = self.source.upgrade().and_then(|doc| doc.joint_parent_world(self.slot)) else { return; };
        let local = parent.inverse().transform_point3(position);
        if local.is_finite() {
            self.values[..3].copy_from_slice(&local.to_array());
            self.refresh = true;
        }
    }

    pub fn command(&self, action: ManualAction, joints: &[PreviewJoint],
        text: impl Fn(ManualText) -> Result<String, String>) -> Result<JointEdit, String> {
        use ManualAction::*;
        if action == Root { return Ok(JointEdit::Add { parent: None, offset: Vec3::ZERO }); }
        let node = joints.get(self.slot).ok_or("当前模型尚无选中关节")?.node;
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
