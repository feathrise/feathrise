//! 编辑器从当前草稿冻结 SDK 骨架。单列人形定义、试播、粘贴和传权共用同一张对应表。
use crate::data::{AnimationDocument, Node};
use super::{JointProfile, sdk::{self, Joint, Mapping, OPTIONAL, Skeleton}};
use bevy::prelude::Vec3;
pub use feathrise_scene_content::humanoid::CORE_JOINTS;
use feathrise_scene_content::humanoid::Index;
use std::{collections::{BTreeMap, HashMap, HashSet}, sync::atomic::AtomicBool};

type SkinBounds = Vec<(usize, Vec3, Vec3)>;

/// 仅在绑定或映射任务中读取一次 Scene0。动画节点编号来自当前文档，名称和静置变换可以尚未保存。
pub(crate) fn snapshot(doc: &AnimationDocument) -> Result<(Skeleton, SkinBounds), String> {
    snapshot_for_skin(doc, None)
}

fn snapshot_for_skin(doc: &AnimationDocument, selected: Option<(usize, &AtomicBool)>) -> Result<(Skeleton, SkinBounds), String> {
    let (mut skin, bounds) = doc.scene_skin();
    if let Some((selected, cancel)) = selected {
        // 保留文件内真实下标、父链和静置姿势。只有本次选中的关节可以参与 SDK 的角色匹配。
        let joints = doc.clip_import_joints(selected, cancel)?;
        for (i, used) in skin.iter_mut().enumerate() { *used &= joints.contains(&i); }
    }
    let structure = doc.source_structure();
    let mut nodes = Vec::with_capacity(doc.nodes.len());
    for (index, node) in doc.nodes.iter().enumerate() {
        nodes.push(Joint {
            name: node.name.clone(),
            parent: node.parent,
            rest: node.rest_transform(),
            skin: skin[index],
            role: structure.joint_role(index)?.map(str::to_owned),
            animated_rotation: false,
        });
    }
    for channel in doc.clips.iter().flat_map(|clip| &clip.channels).filter(|c| c.path == "rotation") {
        nodes.get_mut(channel.node).ok_or("旋转轨引用了无效节点")?.animated_rotation = true;
    }
    let skeleton = Skeleton::from_draft(nodes, structure.json())?;
    Ok((skeleton, bounds))
}

pub fn mapped_parent(nodes: &[Node], node: usize, mapped: impl Fn(usize) -> bool,
    skipped: impl FnMut(usize)) -> Option<usize> {
    sdk::mapped_parent(nodes.len(), |i| nodes.get(i).and_then(|n| n.parent), node, mapped, skipped)
}

/// SDK 表持有可编辑的部位选择，骨架快照与取景范围在表单开闭期间共用。
pub struct Plan {
    table: sdk::Plan,
    source: Option<Skeleton>,
    target: Skeleton,
    pub target_bounds: SkinBounds,
}

impl std::ops::Deref for Plan {
    type Target = sdk::Plan;
    fn deref(&self) -> &Self::Target { &self.table }
}

impl std::ops::DerefMut for Plan {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.table }
}

/// 权重只需要实际参与的关节，允许非人形和局部蒙皮，缺失影响由传递器在插值时拒绝。
pub fn matched_joints(source: &AnimationDocument, target: &AnimationDocument) -> Result<HashMap<usize, usize>, String> {
    let plan = Plan::build(source, target, true, true, None)?;
    for (doc, choices) in [source, target].into_iter().zip(&plan.choices) {
        let nodes = &doc.source_structure().json()["nodes"];
        for &i in choices {
            if nodes[i]["name"].as_str().is_none_or(|s| s.trim().is_empty()) && doc.source_structure().joint_role(i)?.is_none() {
                return Err("跨文件传递权重需要为关节命名或指定部位".into());
            }
        }
    }
    let [from, to] = plan.resolve_pairs(false)?;
    Ok(from.into_iter().map(|(role, i)| (i, to[role])).collect())
}

impl Plan {
    pub fn definition(doc: &AnimationDocument, reuse: bool) -> Result<Self, String> {
        let (target, target_bounds) = snapshot(doc)?;
        let table = sdk::Plan::definition(&target, reuse)?;
        Ok(Self { table, source: None, target, target_bounds })
    }

    pub fn joint_definition(&self, doc: &AnimationDocument) -> Result<BTreeMap<usize, String>, String> {
        // 只写手工保留的选择。把留空后按原名识别的关节也写回，会把自动识别意外固化。
        Ok(self.defined_joints(doc)?.into_iter().filter(|(_, node)| self.is_taken(1, *node))
            .map(|(role, node)| (node, role.to_owned())).collect())
    }

    pub fn defined_joints(&self, doc: &AnimationDocument) -> Result<HashMap<&str, usize>, String> {
        let mut names = self.resolve_side(1, true)?;
        // 取消显式指派会恢复按骨名识别。对照重开后的真实父链验证，防止用留空绕过错误的自动匹配。
        let unassigned = self.choices[1].iter().copied().filter(|node| !self.is_taken(1, *node));
        let automatic = Index::new(unassigned.map(|i| (i, doc.nodes[i].name.as_str())))?;
        for &role in OPTIONAL {
            if let Some(&Some(node)) = automatic.auto.get(role) { names.entry(role).or_insert(node); }
        }
        let core: HashSet<_> = CORE_JOINTS.iter().map(|&role| names[role]).collect();
        // 可选部位允许省略，腿脚交叉或模型转向也不改变左右父链。不能越过另一条肢体的主骨。
        for chain in [
            &["Hips", "Spine", "Spine1", "Spine2", "Neck", "Head"][..],
            &["Spine", "LeftShoulder", "LeftArm", "LeftForeArm", "LeftHand"],
            &["Spine", "RightShoulder", "RightArm", "RightForeArm", "RightHand"],
            &["Hips", "LeftUpLeg", "LeftLeg", "LeftFoot", "LeftToeBase"],
            &["Hips", "RightUpLeg", "RightLeg", "RightFoot", "RightToeBase"],
        ] {
            let mut parent = chain[0];
            for &role in &chain[1..] {
                let Some(&node) = names.get(role) else { continue; };
                let expected = names[parent];
                let found = mapped_parent(&doc.nodes, node, |i| i == expected || core.contains(&i), |_| {});
                if found != Some(expected) {
                    return Err(format!("人形定义中「{role}」应位于「{parent}」的骨链下"));
                }
                parent = role;
            }
        }
        Ok(names)
    }

    pub fn read(source: &AnimationDocument, target: &AnimationDocument) -> Result<Self, String> {
        Self::prepare(source, target, true)
    }

    pub fn prepare(source: &AnimationDocument, target: &AnimationDocument, reuse: bool) -> Result<Self, String> {
        Self::build(source, target, reuse, false, None)
    }

    pub fn read_for_skin(source: &AnimationDocument, target: &AnimationDocument, skin: usize, cancel: &AtomicBool) -> Result<Self, String> {
        Self::build(source, target, true, false, Some((skin, cancel)))
    }

    fn build(source: &AnimationDocument, target: &AnimationDocument, reuse: bool, strict: bool,
        skin: Option<(usize, &AtomicBool)>) -> Result<Self, String> {
        let (source, _) = snapshot(source)?;
        let (target, target_bounds) = snapshot_for_skin(target, skin)?;
        let table = sdk::Plan::build(&source, &target, reuse, strict)?;
        Ok(Self { table, source: Some(source), target, target_bounds })
    }

    /// 姿势映射独立于片段覆盖，纯位移片段仍可读取根／髋祖先及静置比例。
    pub fn mapping(&self) -> Result<Mapping, String> {
        let source = self.source.as_ref().ok_or("人形定义没有来源动作")?;
        Mapping::new(source.clone(), self.target.clone(), &self.table)
    }

    pub fn profile(&self, source: &AnimationDocument, target: &AnimationDocument) -> JointProfile {
        self.rows.iter().map(|pair| {
            let names = [0, 1].map(|side| pair.chosen[side]
                .map(|i| [source, target][side].nodes[i].name.clone()).unwrap_or_default());
            (pair.role.clone(), names)
        }).collect()
    }
}
