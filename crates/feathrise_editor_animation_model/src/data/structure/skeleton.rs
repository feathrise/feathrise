//! 静置骨架是节点树的一部分。所有结构编辑共用原文档后台事务，不改变既有节点和关节槽的编号。
use super::*;
use crate::data::{skeleton_mirror, verify_scene_mesh_edit};
use std::{collections::HashMap, sync::atomic::AtomicBool};

/// 位移使用直属父节点的局部空间。根关节位于模型空间，骨长为父子关节之间的距离。
#[derive(Clone, Copy, Debug)]
pub enum JointEdit {
    Add { parent: Option<usize>, offset: Vec3 },
    Rest { node: usize, translation: Vec3, rotation: Quat },
    Reparent { node: usize, parent: Option<usize> },
    Mirror { node: usize },
    Delete { node: usize },
}

pub fn is_manual_joint(node: &Value) -> bool {
    node["extras"]["feathrise_joint"] == true
}

fn joint_set(doc: &Value) -> Result<HashSet<usize>, String> {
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
        verify_scene_mesh_edit(self)?;
        let mut draft = self.clone();
        let joints = joint_set(&draft.json)?;
        let check = |node| if joints.contains(&node) { Ok(()) } else { Err("请先选择骨骼关节") };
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
            JointEdit::Rest { node, translation, rotation } => {
                check(node)?;
                let transform = Transform { translation, rotation, ..draft.node_transform(node)? };
                draft.change_rest(node, transform, &mut update)?;
                Some(node)
            }
            JointEdit::Delete { node } => {
                check(node)?;
                draft.delete_joint(node, &joints, &mut update)?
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
                draft.move_node_checked(node, parent, true)?;
                Some(node)
            }
            JointEdit::Mirror { node } => {
                check(node)?;
                draft.mirror_joint(node, &joints, &mut update)?;
                Some(node)
            }
        };
        draft.refresh_bindings(update)?;
        *self = draft;
        Ok(selected)
    }

    fn append_joint(&mut self, parent: Option<usize>, name: String, pose: Transform, edit: &mut BindingEdit)
        -> Result<usize, String>
    {
        let holder = if let Some(parent) = parent { GlbParent::Node(parent) } else { self.ensure_scene_zero()? };
        let node = list(&self.json, "nodes")?.len();
        if list(&self.json, "nodes")?.iter().any(|n| n["name"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(&name))) {
            return Err(format!("骨骼名称重复，无法创建 {name}"));
        }
        let mut value = json!({"name":name,"extras":{"feathrise_joint":true}});
        write_trs(&mut value, checked_trs(pose)?);
        push(&mut self.json, "nodes", value);
        attach(&mut self.json, holder, node);
        if let Some(parent) = parent {
            // 新子骨和父骨在静置时应产生相同的蒙皮变换。此时尚无权重指向新槽。
            edit.added.push((parent, node, invert(pose.to_matrix())?));
        }
        Ok(node)
    }

    fn change_rest(&mut self, node: usize, pose: Transform, edit: &mut BindingEdit) -> Result<(), String> {
        let before = self.node_transform(node)?;
        let pose = checked_trs(pose)?;
        if before == pose { return Err("关节静置姿态没有变化".into()); }
        // 子节点的局部姿态不变。保持新世界矩阵 × 新逆绑定 = 旧世界矩阵 × 旧逆绑定。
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
        self.set_node_transform(node, pose)
    }

    fn delete_joint(&mut self, node: usize, joints: &HashSet<usize>, edit: &mut BindingEdit) -> Result<Option<usize>, String> {
        let original = &self.json["nodes"][node];
        if !indices(original, "children")?.is_empty() || ["mesh", "camera", "skin", "extensions"].iter().any(|key| original.get(key).is_some()) {
            return Err("仅能删除不带附件的末端关节，请先处理子节点".into());
        }
        check_static_ancestors(&self.json, [node])?;
        for clip in list(&self.json, "animations")? {
            if list(clip, "channels")?.iter().any(|channel| channel["target"]["node"].as_u64() == Some(node as u64)) {
                return Err("该关节仍被动作引用".into());
            }
        }
        let parent = Hierarchy::read(&self.json)?.parent(node)?;
        for (skin, value) in list(&self.json, "skins")?.iter().enumerate() {
            let slots = indices(value, "joints")?;
            if value["skeleton"].as_u64() == Some(node as u64) { return Err("不能删除正在使用的骨架根".into()); }
            if let Some(slot) = slots.iter().position(|&joint| joint == node) {
                if slot == 0 || slot + 1 != slots.len() {
                    return Err("删除该关节会改变现有权重槽编号，只能删除未使用的末槽".into());
                }
                self.require_unused_slot(skin, slot)?;
                edit.removed = Some(node);
            }
        }
        detach(&mut self.json, parent, node);
        self.json["nodes"][node] = json!({}); // 保留节点号，不能改写同文件其他骨骼和动画的地址。
        Ok(match parent { GlbParent::Node(parent) if joints.contains(&parent) => Some(parent), _ => None })
    }

    fn require_unused_slot(&self, skin: usize, slot: usize) -> Result<(), String> {
        use bevy::gltf::gltf::{Gltf, Semantic};
        let model = Gltf::from_slice(&self.encode()?).map_err(|e| e.to_string())?;
        let buffers = self.read_buffers()?;
        for node in model.nodes().filter(|n| n.skin().is_some_and(|s| s.index() == skin)) {
            let mesh = node.mesh().ok_or("蒙皮缺少网格")?;
            for part in mesh.primitives() {
                let reader = part.reader(|buffer| buffers.get(buffer.index()).map(AsRef::as_ref));
                for (attribute, _) in part.attributes() {
                    let Semantic::Joints(set) = attribute else { continue };
                    let rows = reader.read_joints(set).ok_or("无法核对顶点关节槽")?.into_u16();
                    if rows.into_iter().flatten().any(|index| usize::from(index) == slot) {
                        return Err("该关节仍由网格引用，请先调整蒙皮".into());
                    }
                }
            }
        }
        Ok(())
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
        let mirror = skeleton_mirror(entries.iter().map(|&index| (
            nodes[index]["name"].as_str().unwrap_or_default(), world[index].w_axis.truncate()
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
        if skins.is_empty() || edit.is_empty() { return Ok(()); }
        if !self.partitioned_skin_sources()?.is_empty() {
            return Err("该模型包含分片蒙皮，不能仅修改局部骨架".into());
        }
        let buffers = self.read_buffers()?;
        let mut json = self.json.clone();
        let mut output = self.append_output()?;
        let mut changed = false;
        for (skin, original) in skins.iter().enumerate() {
            let mut joints = indices(original, "joints")?;
            let mut slots: HashMap<_, _> = joints.iter().enumerate().map(|(i, &node)| (node, i)).collect();
            if slots.len() != joints.len() { return Err("蒙皮包含重复关节".into()); }
            if !joints.iter().any(|index| edit.corrections.contains_key(index) || edit.removed == Some(*index))
                && !edit.added.iter().any(|(parent, _, _)| slots.contains_key(parent))
            { continue; }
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
            for &(parent, node, inverse) in &edit.added {
                if let Some(&slot) = slots.get(&parent) {
                    slots.insert(node, joints.len());
                    joints.push(node);
                    matrices.push(inverse * matrices[slot]);
                }
            }
            if edit.removed.is_some() && joints.last().copied() == edit.removed {
                joints.pop();
                matrices.pop();
            }
            let index = weights::append_inverses(&mut json, &mut output, accessor, matrices.into_iter(), &AtomicBool::new(false))?;
            json["skins"][skin]["inverseBindMatrices"] = index;
            json["skins"][skin]["joints"] = json!(joints);
            changed = true;
        }
        if changed { self.adopt_output(json, output)?; }
        Ok(())
    }
}

#[derive(Default)]
struct BindingEdit {
    corrections: HashMap<usize, Mat4>,
    added: Vec<(usize, usize, Mat4)>,
    removed: Option<usize>,
}

impl BindingEdit {
    fn is_empty(&self) -> bool {
        self.corrections.is_empty() && self.added.is_empty() && self.removed.is_none()
    }
}
