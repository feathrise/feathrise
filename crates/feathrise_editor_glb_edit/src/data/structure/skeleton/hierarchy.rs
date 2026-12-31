//! 原节点地址和同级顺序保持稳定；插骨、溶解只在已核实的父链上替换一条边。
use super::*;
use crate::data::{ContentItem, ContentKind};
use feathrise_scene_content::humanoid;

fn bone_parent(tree: &Hierarchy, joints: &HashSet<usize>, node: usize) -> Result<usize, String> {
    let parent = tree.parent(node)?;
    tree.lineage(parent)?;
    match parent {
        GlbParent::Node(parent) if joints.contains(&parent) => Ok(parent),
        _ => Err("请选择带直属父关节的骨段".into()),
    }
}

impl GlbStructure {
    pub(super) fn rename_branch(&mut self, node: usize, prefix: &str, suffix: &str, joints: &HashSet<usize>)
        -> Result<(), String> {
        if prefix.is_empty() && suffix.is_empty() { return Err("请填写骨架分支的前缀或后缀".into()); }
        let names = subtree_indices(&self.json, node)?.into_iter().filter(|i| joints.contains(i))
            .map(|i| {
                let name = self.json["nodes"][i]["name"].as_str().unwrap_or_default();
                (i, if name.trim().is_empty() { format!("{prefix}Bone.{i}{suffix}") }
                    else { format!("{prefix}{name}{suffix}") })
            }).collect();
        self.rename_joints(names)
    }

    pub(super) fn rename_joints(&mut self, names: Vec<(usize, String)>) -> Result<(), String> {
        self.ensure_bones_unlocked(names.iter().map(|&(node, _)| node))?;
        let rows = names.into_iter().map(|(id, name)| ContentRename {
            item: ContentItem { kind: ContentKind::Node, id },
            old_name: self.json["nodes"][id]["name"].as_str().unwrap_or_default().into(),
            new_name: name.trim().into(),
            conflict: None,
        }).collect::<Vec<_>>();
        let cancel = AtomicBool::new(false);
        if let Some(error) = self.name_conflicts(&rows, &[], &cancel)?.into_iter().flatten().next() {
            return Err(error);
        }
        if rows.iter().all(|row| row.old_name == row.new_name) { return Err("骨骼名称没有变化".into()); }
        self.remap_joint_profiles(&rows, None)?;
        self.write_content_names(&rows, &cancel)
    }

    /// 人形方案的左列和方案键指向另一份源资产，只有右列属于本骨架。按改名前的整组名称一次替换，
    /// 否则两个关节对调会让两个部位都指向最后一个名字。删除有映射的骨骼须先明确重定向。
    fn remap_joint_profiles(&mut self, renamed: &[ContentRename], removed: Option<usize>) -> Result<(), String> {
        let Some(profiles) = self.json["asset"]["extras"].get(humanoid::retarget::MAPPINGS_KEY) else { return Ok(()); };
        let malformed = "角色文件中的人形映射方案格式不受支持";
        let mut originals = HashMap::new();
        for id in joint_set(&self.json)? {
            if let Some(name) = self.json["nodes"][id]["name"].as_str() {
                originals.entry(name).and_modify(|i| *i = None).or_insert(Some(id));
            }
        }
        let replacements: HashMap<_, _> = renamed.iter().map(|r| (r.item.id, &r.new_name)).collect();
        let mut changes = Vec::new();
        for key in profiles.as_object().ok_or(malformed)?.keys() {
            let mut profile = humanoid::retarget::humanoid_profile(profiles, key)?.ok_or(malformed)?;
            let mut changed = false;
            for [_, target] in profile.values_mut() {
                if target.is_empty() { continue; }
                let id = originals.get(target.as_str()).copied().flatten()
                    .ok_or_else(|| format!("人形映射的目标骨骼缺失或重名：{target}"))?;
                if Some(id) == removed { return Err(format!("骨骼 {target} 仍被人形映射引用，请先修改映射")); }
                if let Some(name) = replacements.get(&id) {
                    target.clone_from(name);
                    changed = true;
                }
            }
            if changed { changes.push((key.clone(), profile)); }
        }
        for (key, profile) in changes { self.set_humanoid_profile(&key, &profile)?; }
        Ok(())
    }

    pub(super) fn insert_joint(&mut self, node: usize, factor: f32, joints: &HashSet<usize>,
        edit: &mut BindingEdit) -> Result<usize, String> {
        if !(factor > 0. && factor < 1.) { return Err("插骨比例必须在 0 与 1 之间，不含两端".into()); }
        let parent = bone_parent(&Hierarchy::read(&self.json)?, joints, node)?;
        let offset = self.node_transform(node)?.translation * factor;
        if !offset.is_finite() || offset.length_squared() == 0. { return Err("零长度骨段无法插骨".into()); }
        let name = format!("Bone.{}", list(&self.json, "nodes")?.len());
        let added = self.new_joint(name, Transform::from_translation(offset))?;
        self.replace_child(parent, node, &[added])?;
        attach(&mut self.json, GlbParent::Node(added), node);
        edit.reframe(self, node, Mat4::from_translation(-offset))?;
        // 从末端关节回推新槽的逆绑定，另一套仅含首端或末端的蒙皮保持原结构。
        edit.added.push(NewSlot { node: added, reference: node, basis: self.node_transform(node)?.to_matrix(),
            segment_parent: Some(parent) });
        Ok(added)
    }

    fn replace_child(&mut self, parent: usize, node: usize, replacements: &[usize]) -> Result<(), String> {
        // 溶解零偏移关节时无需换算 TRS，但提级仍然改变子关节的直属父级。
        self.ensure_bones_unlocked(std::iter::once(parent).chain(replacements.iter().copied()))?;
        let source = &mut self.json["nodes"][parent];
        let children = source["children"].as_array_mut().ok_or("父骨骼缺少子节点列表")?;
        let slot = children.iter().position(|v| v.as_u64() == Some(node as u64)).ok_or("父骨骼缺少目标关节")?;
        children.splice(slot..=slot, replacements.iter().map(|&i| json!(i)));
        if children.is_empty() { source.as_object_mut().unwrap().remove("children"); }
        Ok(())
    }

    pub(super) fn remove_joint(&mut self, node: usize, joints: &HashSet<usize>, action: &JointEdit,
        edit: &mut BindingEdit) -> Result<Option<usize>, String> {
        let leaf_only = matches!(action, JointEdit::Delete { .. });
        let merge = matches!(action, JointEdit::MergeParent { .. });
        self.remap_joint_profiles(&[], Some(node))?;
        let original = &self.json["nodes"][node];
        let children = indices(original, "children")?;
        if leaf_only && !children.is_empty() { return Err("仅能删除末端关节，中间骨请使用溶解或合并到父级".into()); }
        // 只有已识别的部位指派可以随关节一同删除，损坏定义与第三方属性仍须保留。
        self.joint_role(node)?;
        if ["mesh", "camera", "skin", "weights", "extensions"].iter().any(|key| original.get(key).is_some())
            || original.get("extras").is_some_and(|extras| !extras.as_object().is_some_and(|o|
                o.keys().all(|k| matches!(k.as_str(), "feathrise_joint" | "feathriseJointLimit" | humanoid::KEY)))) {
            return Err("关节带有附件或额外数据，无法安全删除".into());
        }
        if list(&self.json, "skins")?.iter().any(|s| s["skeleton"].as_u64() == Some(node as u64)) {
            return Err("不能删除正在使用的骨架根".into());
        }
        let tree = Hierarchy::read(&self.json)?;
        let parent = tree.parent(node)?;
        edit.removed = Some(node);
        if leaf_only {
            tree.lineage(parent)?;
            if let GlbParent::Node(parent) = parent { self.ensure_bone_unlocked(parent)?; }
            detach(&mut self.json, parent, node);
        } else {
            let parent = bone_parent(&tree, joints, node)?;
            // 骨骼存在独立动作时，提级子树会丢失随时间变化的父空间。仅溶解关节身份，
            // 保留普通 TRS 过渡节点及原曲线。若仍有顶点权重，后续整笔事务会拒绝采用。
            let animated = list(&self.json, "animations")?.iter().any(|clip| clip["channels"].as_array()
                .is_some_and(|channels| channels.iter().any(|c| c["target"]["node"].as_u64() == Some(node as u64))));
            if animated {
                if merge { return Err("带有独立动画的关节无法无损合并权重，请先调权再溶解".into()); }
                self.set_node_extra(node, "feathrise_joint", None)?;
                self.set_node_extra(node, humanoid::KEY, None)?;
                self.set_node_extra(node, "feathrise_joint_bridge", Some(json!(true)))?;
                return Ok(Some(parent));
            }
            let basis = local_matrix(original)?;
            for &child in &children { edit.reframe(self, child, basis)?; }
            self.replace_child(parent, node, &children)?;
            if merge { edit.merge = Some((parent, basis)); }
        }
        // 空占位保留所有其他节点、蒙皮、动画和扩展的下标。校验失败只废弃事务副本。
        self.json["nodes"][node] = json!({});
        Ok(match parent { GlbParent::Node(i) if joints.contains(&i) => Some(i), _ => None })
    }

    pub(super) fn roll_joint(&mut self, node: usize, degrees: f32, joints: &HashSet<usize>,
        edit: &mut BindingEdit) -> Result<(), String> {
        if !degrees.is_finite() || degrees % 360. == 0. { return Err("请输入有效的非整圈滚转角度".into()); }
        bone_parent(&Hierarchy::read(&self.json)?, joints, node)?;
        let pose = self.node_transform(node)?;
        let axis = pose.translation.try_normalize().ok_or("零长度骨段无法滚转")?;
        let roll = Quat::from_axis_angle((pose.rotation.inverse() * axis).normalize(), (degrees % 360.).to_radians());
        self.compensate_rest(node, pose, Transform { rotation: (pose.rotation * roll).normalize(), ..pose }, edit)
    }
}
