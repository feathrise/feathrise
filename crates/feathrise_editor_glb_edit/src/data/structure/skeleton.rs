//! 关节是标准 GLB 节点。只追加或断开节点，删除蒙皮槽时同步重排所有受影响的权重与逆绑定。
mod channels;
mod hierarchy;
mod influences;
#[cfg(test)]
mod tests;
#[cfg(any(test, feature = "runtime_test_support"))]
pub(super) mod fixture;
use super::*;
use crate::data::skeleton_mirror;
use std::{collections::HashMap, sync::atomic::AtomicBool};

/// 位移使用直属父节点的局部空间。根关节位于模型空间，骨长为父子关节之间的距离。
#[derive(Clone, Debug)]
pub enum JointEdit {
    Add { parent: Option<usize>, offset: Vec3 },
    /// 作者提供完整静置坐标系。关节原点可以与父级重合，旋转和蒙皮槽仍有独立含义。
    AddWorld { parent: usize, name: String, world: Mat4 },
    Rest { node: usize, translation: Vec3, rotation: Quat },
    /// 调整当前骨骼的世界静置姿态，子级和附件保持原世界姿态，另有移动时各自提交。
    RestWorld { node: usize, world: Mat4 },
    Reparent { node: usize, parent: Option<usize> },
    Mirror { node: usize },
    Rename { node: usize, name: String },
    RenameSet { names: Vec<(usize, String)> },
    RenameBranch { node: usize, prefix: String, suffix: String },
    /// 在父关节到所选关节的骨段上插入，factor 从父关节起算。
    Insert { node: usize, factor: f32 },
    /// 补偿直属子节点的静置姿态与曲线。滚转只改变选中关节的局部轴。
    Roll { node: usize, degrees: f32 },
    Delete { node: usize },
    Dissolve { node: usize },
    MergeParent { node: usize },
}

pub fn is_manual_joint(node: &Value) -> bool {
    node["extras"]["feathrise_joint"] == true
}

pub(in crate::data) fn joint_set(doc: &Value) -> Result<HashSet<usize>, String> {
    let mut joints = HashSet::new();
    for skin in list(doc, "skins")? { joints.extend(indices(skin, "joints")?); }
    for (index, node) in list(doc, "nodes")?.iter().enumerate() {
        if is_manual_joint(node) { joints.insert(index); }
    }
    Ok(joints)
}

impl GlbStructure {
    /// 失败只丢弃当前候选。返回新的活动关节下标，删除时回到仍在树中的父关节。
    pub fn edit_joint(&mut self, edit: JointEdit) -> Result<Option<usize>, String> {
        let partitioned = !self.partitioned_skin_sources()?.is_empty();
        if partitioned {
            if !matches!(edit, JointEdit::RenameSet { .. }) {
                return Err("该模型包含分片蒙皮，不能仅修改局部骨架".into());
            }
            // 统一按原关节编号改名，无需重切网格。改名前后核验实际的全部派生片与绑定。
            self.author_skin_parts(&AtomicBool::new(false))?;
        }
        if matches!(edit, JointEdit::Add { .. } | JointEdit::AddWorld { .. }
            | JointEdit::Insert { .. } | JointEdit::Mirror { .. }) {
            // 镜像整条分支时只在追加前校验一次，避免逐骨重复解析集合。
            Self::check_bone_collection_indices(&self.json)?;
        }
        let mut draft = self.clone();
        let joints = joint_set(&draft.json)?;
        let check = |node| {
            if !joints.contains(&node) { return Err("请先选择骨骼关节".into()); }
            self.ensure_bone_unlocked(node)
        };
        let mut update = BindingEdit::default();
        let selected = match edit {
            JointEdit::Add { parent, offset } => {
                if let Some(parent) = parent { check(parent)?; }
                if !offset.is_finite() || parent.is_some() && offset.length_squared() == 0. {
                    return Err("挤出需要非零的骨长".into());
                }
                let next = list(&draft.json, "nodes")?.len();
                let name = match parent {
                    Some(_) => format!("Bone.{next}.{}", if offset.x < 0. { "R" } else { "L" }),
                    None => format!("Root.{next}"),
                };
                Some(draft.append_joint(parent, name, Transform::from_translation(offset), &mut update)?)
            }
            JointEdit::AddWorld { parent, name, world } => {
                check(parent)?;
                let pose = decompose(invert(self.node_world_matrix(parent)?)? * world)?;
                Some(draft.append_joint(Some(parent), checked_name(&name)?.into(), pose, &mut update)?)
            }
            JointEdit::Rest { node, translation, rotation } => {
                check(node)?;
                let transform = Transform { translation, rotation, ..draft.node_transform(node)? };
                draft.change_rest(node, transform, &mut update)?;
                Some(node)
            }
            JointEdit::RestWorld { node, world } => {
                check(node)?;
                let before = self.node_transform(node)?;
                let local = before.to_matrix() * invert(self.node_world_matrix(node)?)? * world;
                let mut pose = decompose(local)?;
                if !pose.scale.abs_diff_eq(before.scale, 1e-5) {
                    return Err("静置坐标系包含缩放变化，无法保持蒙皮和动作".into());
                }
                pose.scale = before.scale;
                if pose.rotation.abs_diff_eq(before.rotation, 1e-6) || (-pose.rotation).abs_diff_eq(before.rotation, 1e-6) {
                    pose.rotation = before.rotation;
                }
                draft.compensate_rest(node, before, pose, &mut update)?;
                Some(node)
            }
            JointEdit::Rename { node, name } => {
                check(node)?;
                draft.rename_joints(vec![(node, name)])?;
                Some(node)
            }
            JointEdit::RenameSet { names } => {
                // rename_joints 在整组预检时只解码一次集合锁。
                if names.iter().any(|(node, _)| !joints.contains(node)) { return Err("改名目标不是骨骼关节".into()); }
                let first = names.first().map(|x| x.0);
                draft.rename_joints(names)?;
                first
            }
            JointEdit::RenameBranch { node, prefix, suffix } => {
                check(node)?;
                draft.rename_branch(node, &prefix, &suffix, &joints)?;
                Some(node)
            }
            JointEdit::Insert { node, factor } => {
                check(node)?;
                Some(draft.insert_joint(node, factor, &joints, &mut update)?)
            }
            JointEdit::Roll { node, degrees } => {
                check(node)?;
                draft.roll_joint(node, degrees, &joints, &mut update)?;
                Some(node)
            }
            JointEdit::Delete { node } | JointEdit::Dissolve { node } | JointEdit::MergeParent { node } => {
                check(node)?;
                draft.remove_joint(node, &joints, &edit, &mut update)?
            }
            JointEdit::Reparent { node, parent } => {
                check(node)?;
                if let Some(parent) = parent { check(parent)?; }
                for skin in list(&draft.json, "skins")? {
                    let slots = indices(skin, "joints")?;
                    if slots.contains(&node) != parent.is_some_and(|parent| slots.contains(&parent))
                        || skin["skeleton"].as_u64() == Some(node as u64)
                    {
                        return Err("换父级必须保留原蒙皮及其骨架根".into());
                    }
                }
                let parent = parent.map(GlbParent::Node).unwrap_or(GlbParent::Scene(0));
                draft.move_node_checked(node, parent, |glb, basis| update.reframe(glb, node, basis))?;
                Some(node)
            }
            JointEdit::Mirror { node } => {
                check(node)?;
                draft.mirror_joint(node, &joints, &mut update)?;
                Some(node)
            }
        };
        // 静置编辑会补偿后代的逆绑定或动画曲线，即使其局部变换没变，也不能绕开集合锁。
        self.ensure_bones_unlocked(update.corrections.keys().chain(update.frames.keys()).copied()
            .chain(update.added.iter().map(|slot| slot.reference)))?;
        draft.recheck_rig(self, update.removed)?;
        if let Some(node) = update.removed {
            // 溶解后可能保留动画过渡节点，集合只保留仍有骨骼身份的成员。
            draft.remove_bone_member(self, node)?;
        }
        draft.refresh_bindings(update)?;
        if partitioned { draft.author_skin_parts(&AtomicBool::new(false))?; }
        // 逆绑定和曲线会追加 BIN。只对原摘要有效、且已逐项验证未改变其他摆放的场景重绑摘要。
        if let Some(marker) = self.scene_marker()? && self.trusted_geometry(marker)? {
            draft.set_node_extra(marker, "feathrise_geometry_hash", Some(json!(draft.geometry_hash())))?;
            feathrise_scene_glb::verify_scene_author_geometry_preserved(&self.encode()?, &draft.encode()?)?;
        }
        *self = draft;
        Ok(selected)
    }

    pub(in crate::data) fn append_controller(&mut self, name: String, translation: Vec3) -> Result<usize, String> {
        let name = checked_name(&name)?.to_owned();
        Self::check_bone_collection_indices(&self.json)?;
        self.append_joint(None, name, Transform::from_translation(translation), &mut BindingEdit::default())
    }

    fn append_joint(&mut self, parent: Option<usize>, name: String, pose: Transform, edit: &mut BindingEdit)
        -> Result<usize, String>
    {
        let holder = if let Some(parent) = parent { GlbParent::Node(parent) } else { self.ensure_scene_zero()? };
        let node = self.new_joint(name, pose)?;
        attach(&mut self.json, holder, node);
        if let Some(parent) = parent {
            // 新子骨和父骨在静置时应产生相同的蒙皮变换。此时尚无权重指向新槽。
            edit.added.push(NewSlot {node, reference:parent, basis:invert(pose.to_matrix())?, segment_parent:None});
        }
        Ok(node)
    }

    fn new_joint(&mut self, name: String, pose: Transform) -> Result<usize, String> {
        let node = list(&self.json, "nodes")?.len();
        let key = name.to_lowercase();
        if list(&self.json, "nodes")?.iter().any(|n| n["name"].as_str().is_some_and(|s| s.trim().to_lowercase() == key)) {
            return Err(format!("骨骼名称重复，无法创建 {name}"));
        }
        let mut value = json!({"name":name,"extras":{"feathrise_joint":true}});
        write_trs(&mut value, checked_trs(pose)?);
        push(&mut self.json, "nodes", value);
        Ok(node)
    }

    fn change_rest(&mut self, node: usize, pose: Transform, edit: &mut BindingEdit) -> Result<(), String> {
        let before = self.node_transform(node)?;
        let pose = checked_trs(pose)?;
        if before == pose { return Err("关节静置姿态没有变化".into()); }
        if self.branch_has_motion(node)? { return self.compensate_rest(node, before, pose, edit); }
        // 无动作分支沿用挤出后的静置编辑语义：子节点跟随移动，原蒙皮形状不变。
        let mut stack = vec![(node, invert(pose.to_matrix())? * before.to_matrix())];
        while let Some((index, correction)) = stack.pop() {
            if edit.corrections.insert(index, correction).is_some() {
                return Err("骨架层级重复或成环".into());
            }
            for child in indices(&self.json["nodes"][index], "children")? {
                let local = local_matrix(object_at(&self.json, "nodes", child)?)?;
                stack.push((child, invert(local)? * correction * local));
            }
        }
        self.write_node_transform(node, pose)
    }

    fn mirror_joint(&mut self, node: usize, joints: &HashSet<usize>, edit: &mut BindingEdit) -> Result<(), String> {
        let tree = Hierarchy::read(&self.json)?;
        let nodes = list(&self.json, "nodes")?;
        let mut world = vec![Mat4::IDENTITY; nodes.len()];
        let mut entries = Vec::new();
        let mut stack = child_indices(&self.json, GlbParent::Scene(0))?;
        while let Some(index) = stack.pop() {
            let base = tree.parents[index].map_or(Mat4::IDENTITY, |parent| world[parent]);
            world[index] = base * local_matrix(&nodes[index])?;
            if joints.contains(&index) { entries.push(index); }
            stack.extend(indices(&nodes[index], "children")?);
        }
        let mirror = skeleton_mirror(self, entries.iter().map(|&index| (
            index, nodes[index]["name"].as_str().unwrap_or_default(), world[index].w_axis.truncate()
        )), &AtomicBool::new(false))?;
        let pairs: HashMap<_, _> = entries.iter().zip(mirror.opposite)
            .filter_map(|(&index, pair)| pair.map(|i| (index, entries[i]))).collect();
        let path = tree.lineage(GlbParent::Node(node))?;
        let root = path.iter().find(|index| joints.contains(index)).ok_or("未找到骨架根")?;
        // 自建骨架以根的局部 YZ 面为准。否则只建一对手臂时，移动左臂也会移动
        // 推算出的中面，第二次镜像就会把右臂精确地写回其原位置。
        let root_plane = (world[*root].w_axis.truncate(), world[*root].x_axis.truncate().normalize_or(Vec3::X));
        let (center, axis) = if is_manual_joint(&nodes[*root]) { root_plane } else { mirror.plane.unwrap_or(root_plane) };
        let reflect = |v: Vec3| v - 2. * axis.dot(v) * axis;
        // 世界空间先反射位置和轴，再反转局部 X，保持右手坐标系，避免写入负缩放。
        let reflected = |m: Mat4| Mat4::from_cols(
            (-reflect(m.x_axis.truncate())).extend(0.),
            reflect(m.y_axis.truncate()).extend(0.),
            reflect(m.z_axis.truncate()).extend(0.),
            (center + reflect(m.w_axis.truncate() - center)).extend(1.),
        );
        if let Some(&other) = pairs.get(&node) {
            let base = tree.parents[other].map_or(Mat4::IDENTITY, |parent| world[parent]);
            return self.change_rest(other, decompose(invert(base)? * reflected(world[node]))?, edit);
        }
        let parent = tree.parents[node].filter(|p| joints.contains(p)).ok_or("请选择需要镜像的子骨骼")?;
        let parent = pairs.get(&parent).copied().unwrap_or(parent);
        let mut copies = vec![(node, parent, world[parent])];
        while let Some((source, parent, base)) = copies.pop() {
            let original = &self.json["nodes"][source];
            let name = original["name"].as_str().unwrap_or_default();
            let name = if let Some(prefix) = name.strip_suffix(".L") { format!("{prefix}.R") }
                else if let Some(prefix) = name.strip_suffix(".R") { format!("{prefix}.L") }
                else { crate::data::opposite_name(name).ok_or("镜像新分支需选择带左右名称的关节")? };
            let children = indices(original, "children")?;
            let target = reflected(world[source]);
            let next = self.append_joint(Some(parent), name, decompose(invert(base)? * target)?, edit)?;
            for child in children.into_iter().filter(|child| joints.contains(child)) {
                copies.push((child, next, target));
            }
        }
        Ok(())
    }

    fn refresh_bindings(&mut self, edit: BindingEdit) -> Result<(), String> {
        let skins = list(&self.json, "skins")?;
        if edit.is_empty() { return Ok(()); }
        // 位置草稿不会改动逆绑定矩阵。
        let buffers = self.base_buffers()?;
        let mut json = self.json.clone();
        let mut output = self.append_output()?;
        let mut changed = edit.compensate_tracks(self, &mut json, &mut output)?;
        let mut removals = HashMap::new();
        for (skin, original) in skins.iter().enumerate() {
            let mut joints = indices(original, "joints")?;
            let mut slots: HashMap<_, _> = joints.iter().enumerate().map(|(i, &node)| (node, i)).collect();
            if slots.len() != joints.len() { return Err("蒙皮包含重复关节".into()); }
            if !joints.iter().any(|index| edit.corrections.contains_key(index) || edit.removed == Some(*index))
                && !edit.added.iter().any(|added| added.reference_slot(&slots).is_some())
            { continue; }
            if original.get("extensions").is_some() { return Err("蒙皮含扩展，无法安全修改关节槽".into()); }
            let (accessor, mut matrices) = if let Some(array) = original.get("inverseBindMatrices") {
                let index = index_value(array)?;
                let meta = object_at(&self.json, "accessors", index)?;
                if index_field(meta, "count")? != joints.len() || meta.get("extensions").is_some() {
                    return Err("逆绑定数量或扩展不支持安全修改".into());
                }
                let values = super::super::reader::read_accessor(&self.json, &buffers, index, 16)?;
                (Some(meta), values.chunks_exact(16).map(Mat4::from_cols_slice).collect::<Vec<_>>())
            } else { (None, vec![Mat4::IDENTITY; joints.len()]) };
            for (&joint, matrix) in joints.iter().zip(&mut matrices) {
                if let Some(delta) = edit.corrections.get(&joint) { *matrix = *delta * *matrix; }
            }
            for added in &edit.added {
                if let Some(slot) = added.reference_slot(&slots) {
                    slots.insert(added.node, joints.len());
                    joints.push(added.node);
                    matrices.push(added.basis * matrices[slot]);
                }
            }
            if let Some(removed) = edit.removed && let Some(&slot) = slots.get(&removed) {
                if joints.len() == 1 { return Err("不能移除蒙皮的最后一个关节".into()); }
                let parent = edit.merge.map(|(parent, basis)| {
                    let parent = slots.get(&parent).copied().ok_or("父关节不属于同一蒙皮，无法合并权重")?;
                    // 只有父子两槽在静置时的蒙皮变换一致，权重合并才能对所有父级姿态保真。
                    if !(basis * matrices[slot]).abs_diff_eq(matrices[parent], 1e-4) {
                        return Err("父子关节的绑定姿态不同，合并权重会改变模型".to_owned());
                    }
                    Ok(parent)
                }).transpose()?;
                removals.insert(skin, influences::SlotRemoval { slot, parent, count: joints.len() });
                joints.remove(slot);
                matrices.remove(slot);
            }
            let index = weights::append_inverses(&mut json, &mut output, accessor, matrices.into_iter(), &AtomicBool::new(false))?;
            json["skins"][skin]["inverseBindMatrices"] = index;
            json["skins"][skin]["joints"] = json!(joints);
            changed = true;
        }
        if !removals.is_empty() { self.remap_joint_slots(&removals, &mut json, &mut output)?; }
        if changed { self.adopt_output(json, output)?; }
        Ok(())
    }
}

/// 挤出靠父骨确定归属。插骨还需确认原骨段两端都在这套蒙皮中，不能跨越另一套蒙皮的根。
struct NewSlot {
    node: usize,
    reference: usize,
    basis: Mat4,
    segment_parent: Option<usize>,
}

impl NewSlot {
    fn reference_slot(&self, slots: &HashMap<usize, usize>) -> Option<usize> {
        if let Some(parent) = self.segment_parent { slots.get(&parent)?; }
        slots.get(&self.reference).copied()
    }
}

#[derive(Default)]
struct BindingEdit {
    corrections: HashMap<usize, Mat4>,
    added: Vec<NewSlot>,
    removed: Option<usize>,
    merge: Option<(usize, Mat4)>,
    frames: HashMap<usize, channels::JointFrame>,
}

impl BindingEdit {
    fn is_empty(&self) -> bool {
        self.corrections.is_empty() && self.added.is_empty() && self.removed.is_none() && self.frames.is_empty()
    }
}
