//! 普通对象批次和场景树移动共用层级、变换与动画移植。只有移动在目标完整采用后摘除源根。

use super::*;

impl GlbStructure {
    pub fn transfer_node_to(&mut self, index: usize, destination: &mut Self, parent: GlbParent) -> Result<usize, String> {
        self.transfer_node_to_in_space(index, destination, parent, Mat4::IDENTITY)
    }

    pub fn transfer_node_to_in_space(&mut self, index: usize, destination: &mut Self, parent: GlbParent,
        source_to_destination: Mat4) -> Result<usize, String> {
        self.transfer_node_in_project(index, destination, parent, source_to_destination, None)
    }

    pub fn transfer_node_in_project(&mut self, index: usize, destination: &mut Self, parent: GlbParent,
        source_to_destination: Mat4, root: Option<&Path>) -> Result<usize, String> {
        let hierarchy = Hierarchy::read(&self.json)?;
        let previous = hierarchy.parent(index)?;
        let cancel = AtomicBool::new(false);
        // 跨文件移动只改变源文件的显示归属，源动画仍须保有节点路径。先核对摘根后的
        // 私有副本，目的文件的资源重映射也成功后再一起采用，两端都不留下半笔修改。
        let mut source = self.json.clone();
        detach(&mut source, previous, index);
        feathrise_scene_glb::references::repair_document(&mut source)?;
        let (inserted, remaining) = destination.append_from(self, root, &cancel, |copier, target| {
            copier.subtrees(&[index], parent, target, &hierarchy, Some((previous, source_to_destination)))
        })?;
        if let Some(groups) = remaining { source["extras"][crate::data::bone_collections::KEY] = groups; }
        self.json = source;
        Ok(inserted[0])
    }

    /// 同一来源的重叠子树只挂接一次。返回值逐一对应原请求，调用方能定位重复根及被包含的子节点。
    pub fn copy_subtrees_from(&mut self, source: &Self, roots: &[usize], parent: GlbParent,
        asset_root: &Path, cancel: &AtomicBool) -> Result<Vec<usize>, String> {
        active(cancel)?;
        if roots.is_empty() { return Err("请选择要复制的模型节点".into()); }
        source.check_transfer_chunks()?;
        let hierarchy = Hierarchy::read(&source.json)?;
        self.append_from(source, Some(asset_root), cancel, |copier, target| {
            copier.subtrees(roots, parent, target, &hierarchy, None).map(|(nodes, _)| nodes)
        })
    }
}

/// 已校验的单父层级允许同一根挂在多个场景。按文件节点号遍历，避免父子同选时反复扫描。
pub(in crate::data::structure) fn collect_subtrees(json: &Value, roots: &[usize], cancel: &AtomicBool) -> Result<HashSet<usize>, String> {
    let mut nodes = HashSet::new();
    let mut visiting = HashSet::new();
    let mut pending = Vec::new();
    for &root in roots {
        pending.push((root, false));
        while let Some((node, exit)) = pending.pop() {
            active(cancel)?;
            if exit {
                visiting.remove(&node);
                nodes.insert(node);
                continue;
            }
            // 批次的层级已核实单父，允许父子同选；单根读取仍需拒绝同一子节点重复出现。
            if nodes.contains(&node) && roots.len() > 1 { continue; }
            if nodes.contains(&node) || !visiting.insert(node) {
                return Err(format!("GLB 子树包含循环或重复节点 nodes[{node}]"));
            }
            pending.push((node, true));
            let children = child_indices(json, GlbParent::Node(node)).map_err(|e| format!("nodes[{node}]/children {e}"))?;
            pending.extend(children.into_iter().map(|id| (id, false)));
        }
    }
    Ok(nodes)
}

impl Copier<'_> {
    fn subtrees(&mut self, roots: &[usize], parent: GlbParent, target: &GlbStructure, hierarchy: &Hierarchy,
        movement: Option<(GlbParent, Mat4)>) -> Result<(Vec<usize>, Option<Value>), String> {
        let json = &self.source.json;
        let all = collect_subtrees(json, roots, self.cancel)?;
        // 只有场景移动要求源父级唯一；复制同一节点不会给它在目标中建立两个父级。
        if let Some((previous, _)) = movement {
            self.source.ensure_bones_unlocked(all.iter().copied().chain(previous.node()))?;
        }
        check_unbound(json, &all)?;
        self.source.check_rig_detach(|id| all.contains(&id))?;
        if let GlbParent::Node(id) = parent { target.ensure_bone_unlocked(id)?; }
        if parent == GlbParent::Scene(0) && list(self.draft, "scenes")?.is_empty() {
            ensure_scene_zero(self.draft)?;
        }
        child_indices(self.draft, parent)?;
        let destination_lineage = Hierarchy::read(self.draft)?.lineage(parent)?;
        check_static_ancestors(self.draft, destination_lineage.iter().copied())?;
        let destination = invert(accumulate(self.draft, &destination_lineage)?)?
            * movement.map_or(Mat4::IDENTITY, |(_, basis)| basis);
        let mut top = Vec::new();
        let mut seen = HashSet::new();
        let mut ancestors = HashSet::new();
        let mut transforms = HashMap::new();
        let mut offsets = HashMap::new();
        let mut parent_matrices = HashMap::new();
        for &id in roots {
            active(self.cancel)?;
            if !seen.insert(id) || hierarchy.parents[id].is_some_and(|p| all.contains(&p)) { continue; }
            top.push(id);
            let mut chain = Vec::new();
            let mut next = hierarchy.parents[id];
            let mut basis = destination;
            while let Some(node) = next {
                if let Some(&matrix) = parent_matrices.get(&node) { basis = matrix; break; }
                if chain.len() >= hierarchy.parents.len() { return Err(format!("nodes[{id}] 父节点形成循环")); }
                chain.push(node);
                next = hierarchy.parents[node];
            }
            for node in chain.into_iter().rev() {
                active(self.cancel)?;
                ancestors.insert(node);
                basis *= local_matrix(object_at(json, "nodes", node)?)?;
                parent_matrices.insert(node, basis);
            }
            let delta = basis.w_axis.truncate();
            if !basis.abs_diff_eq(Mat4::IDENTITY, 1.0e-6) {
                if basis.abs_diff_eq(Mat4::from_translation(delta), 1.0e-6) {
                    let mut pose = self.source.node_transform(id)?;
                    pose.translation += delta;
                    transforms.insert(id, checked_trs(pose)?);
                    offsets.insert(id, delta);
                } else {
                    // 非纯平移不能仅给关键帧加常量。与父级一起批量检查 TRS 通道。
                    ancestors.insert(id);
                    transforms.insert(id, decompose(basis * local_matrix(object_at(json, "nodes", id)?)?)?);
                }
            }
        }
        if top.is_empty() { return Err("所选子树形成循环".into()); }
        check_static_ancestors(json, ancestors)?;
        let ordered: BTreeSet<_> = all.iter().copied().collect();
        let mapped = self.copy_nodes(&ordered, &all, &HashMap::new(), &transforms)?;
        for &node in &top { attach(self.draft, parent, mapped[&node]); }
        for (i, clip) in list(json, "animations")?.iter().enumerate() {
            self.copy_animation(clip, &mapped, &offsets, movement.is_none(), true)
                .map_err(|e| format!("animations[{i}] {e}"))?;
        }
        let remaining = self.source.transfer_bone_collections(&mapped, target, self.draft)?;
        Ok((roots.iter().map(|index| mapped[index]).collect(), remaining))
    }

    /// 所选另存可只保留必要祖先的变换，完整子树复制和移动则带走其余可重排属性。
    pub(super) fn copy_nodes(&mut self, nodes: &BTreeSet<usize>, full: &HashSet<usize>,
        skins: &HashMap<usize, usize>, transforms: &HashMap<usize, Transform>) -> Result<HashMap<usize, usize>, String> {
        let first = list(self.draft, "nodes")?.len();
        let mapped: HashMap<_, _> = nodes.iter().enumerate().map(|(i, &node)| (node, first + i)).collect();
        for &index in nodes {
            active(self.cancel)?;
            let mut node = object_at(&self.source.json, "nodes", index)?.clone();
            let name = node["name"].as_str().unwrap_or_default().to_owned();
            let context = |e: String| format!("nodes[{index}] {name} {e}");
            references::portable_node(&node).map_err(context)?;
            if full.contains(&index) {
                self.remap_field(&mut node, "mesh", "meshes").map_err(context)?;
                self.remap_field(&mut node, "camera", "cameras").map_err(context)?;
                if let Some(skin) = node.get_mut("skin") {
                    let old = index_value(skin)?;
                    *skin = json!(skins.get(&old).ok_or_else(|| context(format!("缺少 skins[{old}] 映射")))?);
                }
            } else {
                node.as_object_mut().ok_or("节点无效")?.retain(|key, _| matches!(key.as_str(),
                    "name" | "translation" | "rotation" | "scale" | "matrix" | "children" | "extras"));
            }
            let children: Vec<_> = indices(&node, "children")?.iter().filter_map(|id| mapped.get(id)).collect();
            if children.is_empty() {
                node.as_object_mut().ok_or("节点无效")?.remove("children");
            } else { node["children"] = json!(children); }
            if let Some(&pose) = transforms.get(&index) { write_trs(&mut node, pose); }
            push(self.draft, "nodes", node);
        }
        Ok(mapped)
    }

    pub(super) fn copy_animation(&mut self, animation: &Value, nodes: &HashMap<usize, usize>,
        offsets: &HashMap<usize, Vec3>, complete: bool, append: bool) -> Result<(), String> {
        active(self.cancel)?;
        let mut channels = Vec::new();
        let mut samplers = Vec::new();
        let mut sampler_indices = HashMap::new();
        let mut outside = None;
        let mut material_inside = false;
        for (_, id) in references::material_targets(animation)? {
            if nodes.contains_key(&id) { material_inside = true; } else { outside = Some(GlbResourceId { kind: "nodes", index: id }); }
        }
        for (i, channel) in list(animation, "channels")?.iter().enumerate() {
            active(self.cancel)?;
            let target = &channel["target"];
            // 独立指针片段完全留在来源。命中已带入资源或与入选轨道混合时不能静默丢弃通道。
            if let Some(id) = animation_pointer(channel).map_err(|e| format!("channels[{i}] {e}"))? {
                if (id.kind == "nodes" && nodes.contains_key(&id.index)) || self.indices.contains_key(&id) {
                    return Err(format!("channels[{i}] 不能安全重映射指向 {}[{}] 的 KHR_animation_pointer", id.kind, id.index));
                }
                outside = Some(id);
                continue;
            }
            let original = index_field(target, "node").map_err(|e| format!("channels[{i}].target.node {e}"))?;
            let Some(&node) = nodes.get(&original) else {
                outside = Some(GlbResourceId { kind: "nodes", index: original });
                continue;
            };
            references::plain(channel)?;
            references::plain(target)?;
            let original_sampler = index_field(channel, "sampler")?;
            let offset = offsets.get(&original).copied().filter(|_| target["path"] == "translation");
            // 同一个采样器可能同时驱动多个根。只有真实补偿向量也相同才能合用处理后的输出。
            let key = (original_sampler, offset.map(|v| v.to_array().map(f32::to_bits)));
            let sampler = if let Some(&sampler) = sampler_indices.get(&key) {
                sampler
            } else {
                let mut value = object_at(animation, "samplers", original_sampler)?.clone();
                references::plain(&value)?;
                if let Some(offset) = offset {
                    value["output"] = json!(self.offset_animation_output(&value, offset)?);
                } else {
                    self.remap_field(&mut value, "output", "accessors")?;
                }
                self.remap_field(&mut value, "input", "accessors")?;
                let sampler = samplers.len();
                samplers.push(value);
                sampler_indices.insert(key, sampler);
                sampler
            };
            let mut channel = channel.clone();
            channel["target"]["node"] = json!(node);
            channel["sampler"] = json!(sampler);
            channels.push(channel);
        }
        if channels.is_empty() && !material_inside { return Ok(()); }
        if complete && let Some(id) = outside {
            return Err(format!("片段还驱动选区外的 {}[{}]，请一起选择对应资源", id.kind, id.index));
        }
        if channels.is_empty() {
            return Err("只有材质轨道落在选区内，无法独立保留整个片段".into());
        }
        // 移动允许只带入所选节点的通道，但场景摆放身份不能按普通节点号猜测或丢弃。
        references::check_transfer_metadata("animations", animation)?;
        let mut value = animation.clone();
        if append { crate::data::clips::renew_scene_clip(&mut value); }
        crate::data::material_animation::remap_material_tracks(&mut value, nodes);
        value["channels"] = Value::Array(channels);
        value["samplers"] = Value::Array(samplers);
        list(self.draft, "animations")?;
        push(self.draft, "animations", value);
        Ok(())
    }

    fn offset_animation_output(&mut self, sampler: &Value, offset: Vec3) -> Result<usize, String> {
        let (stride, value_start) = match sampler["interpolation"].as_str().unwrap_or("LINEAR") {
            "STEP" | "LINEAR" => (3, 0),
            "CUBICSPLINE" => (9, 3),
            _ => return Err("该平移动画的插值方式无法补偿换父偏移".into()),
        };
        let json = &self.source.json;
        let output = index_field(sampler, "output")?;
        let accessor = object_at(json, "accessors", output)?;
        references::plain(accessor)?;
        let view = index_field(accessor, "bufferView")?;
        self.checked_view(object_at(json, "bufferViews", view)?)
            .map_err(|e| format!("output → accessors[{output}] → bufferViews[{view}] {e}"))?;
        let count = index_field(object_at(json, "accessors", index_field(sampler, "input")?)?, "count")?;
        if self.animation_buffers.is_none() { self.animation_buffers = Some(self.source.read_buffers()?); }
        let buffers = self.animation_buffers.as_deref().ok_or("动画缓冲缺失")?;
        let mut values = read_accessor(json, buffers, output, 3)?;
        if count.checked_mul(stride) != Some(values.len()) { return Err("关键帧时间与平移输出数量不一致".into()); }
        for key in values.chunks_exact_mut(stride) {
            active(self.cancel)?;
            // 三次曲线只平移中间的值，入切线和出切线仍表示速度。
            let value = &mut key[value_start..value_start + 3];
            let shifted = Vec3::from_slice(value) + offset;
            if !shifted.is_finite() { return Err("补偿后的动画位置超出有限浮点范围".into()); }
            value.copy_from_slice(&shifted.to_array());
        }
        append_accessor_cancellable(self.draft, self.output, &values, 3, false, self.cancel)
    }
}
