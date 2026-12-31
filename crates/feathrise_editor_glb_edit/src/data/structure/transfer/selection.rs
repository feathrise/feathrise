//! 所选另存、显式骨架复制和依赖检查共用选区。形态键和材质轨道需要完整网格。

use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Purpose { Inspect, Export, Append }

#[derive(Default)]
pub(super) struct Selection {
    pub selected: BTreeSet<GlbResourceId>,
    pub full_nodes: HashSet<usize>,
    pub nodes: BTreeSet<usize>,
    pub skins: BTreeSet<usize>,
    // 沿用来源草稿中的显示名，避免裁掉前一段后无名片段的名称改变。
    animations: std::collections::BTreeMap<usize, String>,
}

impl Selection {
    pub fn read(document: &AnimationDocument, glb: &GlbStructure, items: &[ContentItem], cancel: &AtomicBool)
        -> Result<Self, String> {
        Self::collect(document, glb, items, Purpose::Inspect, cancel)
    }

    fn collect(document: &AnimationDocument, glb: &GlbStructure, items: &[ContentItem], purpose: Purpose, cancel: &AtomicBool)
        -> Result<Self, String> {
        active(cancel)?;
        if items.is_empty() { return Err("请在独立 GLB 中选择要检查的内容".into()); }
        let independent = purpose == Purpose::Append;
        let mut plan = Self::default();
        let mut roots = Vec::new();
        let json = &glb.json;
        // 草稿可能重排过展示行或删除过片段，稳定编号只能在编码采用的文件顺序里解析。
        let mut ordered = None;
        let mut unbaked = None;
        for &item in items {
            active(cancel)?;
            let kind = item.kind.key();
            let index = if item.kind == ContentKind::Animation {
                ordered.get_or_insert_with(|| document.clips_in_file_order())
                    .binary_search_by_key(&item.id, |clip| clip.source_index).map_err(|_| "所选动画已改变")?
            } else { item.id };
            if !plan.selected.insert(GlbResourceId { kind, index }) { continue; }
            let value = object_at(json, kind, index)?;
            match item.kind {
                ContentKind::Node => roots.push(index),
                ContentKind::Skin => { plan.skins.insert(index); }
                ContentKind::Animation => {
                    let clip = ordered.as_ref().and_then(|clips| clips.get(index)).ok_or("所选动画已改变")?;
                    // 同批明确选出的骨架和子树先定义合法目标，动作不能反向扩大允许的节点范围。
                    if !independent {
                        plan.full_nodes.extend(clip.channels.iter().filter(|c| c.is_material() && !c.keys.is_empty()).map(|c| c.node));
                    }
                    for (i, channel) in list(value, "channels")?.iter().enumerate() {
                        active(cancel)?;
                        if let Some(id) = animation_pointer(channel).map_err(|e| format!("animations[{index}]/channels/{i} {e}"))? {
                            return Err(format!("animations[{index}]/channels/{i} 无法安全重映射指向 {}[{}] 的 KHR_animation_pointer", id.kind, id.index));
                        }
                        if independent { continue; }
                        let target = index_field(&channel["target"], "node")
                            .map_err(|e| format!("animations[{index}]/channels/{i}/target/node {e}"))?;
                        plan.nodes.insert(target);
                        if channel["target"]["path"] == "weights" { plan.full_nodes.insert(target); }
                    }
                    // 依赖检查要保留能解析的引用。写出或跨文件复制前再校验原轨和元数据。
                    if purpose != Purpose::Inspect {
                        document.check_transfer_channels(clip).map_err(|e| format!("animations[{index}] {e}"))?;
                        plan.animations.insert(index, clip.name.clone());
                        if unbaked.is_none() && !document.rig().constraints.is_empty()
                            && !document.rig_is_baked(document.clip_position(item.id).ok_or("所选动画已改变")?)
                        {
                            unbaked = Some(index);
                        }
                    }
                }
                _ => {}
            }
        }
        plan.full_nodes.extend(nodes::collect_subtrees(json, &roots, cancel)?);
        for &node in &plan.full_nodes {
            active(cancel)?;
            plan.nodes.insert(node);
            if let Some(skin) = object_at(json, "nodes", node)?.get("skin") {
                let index = index_value(skin).map_err(|e| format!("nodes[{node}]/skin {e}"))?;
                if independent && !plan.skins.contains(&index) {
                    return Err(format!("nodes[{node}]/skin 需要明确选择同源的 skins[{index}]，不能改绑到其他骨架"));
                }
                plan.skins.insert(index);
            }
        }
        for &index in &plan.skins {
            active(cancel)?;
            let skin = object_at(json, "skins", index)?;
            plan.nodes.extend(indices(skin, "joints").map_err(|e| format!("skins[{index}]/joints {e}"))?);
            if let Some(root) = skin.get("skeleton") {
                plan.nodes.insert(index_value(root).map_err(|e| format!("skins[{index}]/skeleton {e}"))?);
            }
        }
        for node in plan.nodes.clone() {
            active(cancel)?;
            let mut parent = document.nodes.get(node).ok_or_else(|| format!("所选内容引用了不存在的 nodes[{node}]"))?.parent;
            while let Some(id) = parent {
                active(cancel)?;
                if !plan.nodes.insert(id) { break; }
                parent = document.nodes.get(id).ok_or_else(|| format!("父节点 nodes[{id}] 不存在"))?.parent;
            }
        }
        let rig = document.rig();
        // 读取器允许损坏的根配方只读保留，并回退到空缓存。不能据此认定动作或骨架没有约束。
        if purpose != Purpose::Inspect && (!plan.animations.is_empty() || !plan.skins.is_empty())
            && json["extras"].get("feathriseRig").is_some() && *rig == crate::data::RigDefinition::default()
        {
            crate::data::rigging::read(json, &document.nodes).map_err(|e| format!("来源 feathriseRig 无法核对。{e}"))?;
        }
        // 文件级约束不会进入独立副本。沿用烘焙器的实际写入范围，含 IK 驱动的祖先。
        // 仅被读作目标的节点、零权重与禁用约束，以及已经烘焙的动作均无需阻止。
        if let Some(index) = unbaked
            && let Some((node, _)) = crate::rig::channels_with_colliders(&document.nodes, &rig.constraints, &rig.colliders)?
                .into_iter().find(|(node, _)| plan.nodes.contains(node))
        {
            return Err(format!("animations[{index}]「{}」依赖 nodes[{node}] 的骨骼约束，请先「烘焙新动作」并选择烘焙片段",
                plan.animations[&index]));
        }
        if independent && let Some(node) = rig.controllers.iter().copied().find(|node| plan.nodes.contains(node)) {
            return Err(format!("控制器 nodes[{node}] 属于当前 GLB，不能随骨架复制到其他文件"));
        }
        if purpose != Purpose::Inspect { plan.check_skins(document, glb, cancel)?; }
        Ok(plan)
    }
}

impl AnimationDocument {
    pub fn encode_selection(&self, selection: &[ContentItem]) -> Result<Vec<u8>, String> {
        self.encode_selection_in(selection, None)
    }

    pub fn encode_selection_in(&self, selection: &[ContentItem], root: Option<&Path>) -> Result<Vec<u8>, String> {
        self.encode_selection_in_cancellable(selection, root, &AtomicBool::new(false))
    }

    pub fn encode_selection_in_cancellable(&self, selection: &[ContentItem], root: Option<&Path>, cancel: &AtomicBool)
        -> Result<Vec<u8>, String> {
        active(cancel)?;
        if self.read_only || selection.is_empty() { return Err("请在独立 GLB 中选择要另存的内容".into()); }
        // 直接借用已合入草稿的版本。延迟几何通过 buffer_range 按所用视图读取，无需先整包编码再解析。
        let glb = self.structure_snapshot_checked(Some(cancel))?;
        glb.check_transfer_chunks()?;
        references::asset(&glb.json)?;
        let plan = Selection::collect(self, &glb, selection, Purpose::Export, cancel)?;
        let mut json = json!({ "asset": glb.json["asset"] });
        let mut binary = Vec::new();
        let root = root.or_else(|| self.source_path().parent());
        let mut copier = Copier::new(&glb, &mut json, &mut binary, root, cancel);
        self.write_selection(plan, &mut copier, None)?;
        copier.publish_extensions()?;
        if !binary.is_empty() { json["buffers"] = json!([{"byteLength": binary.len()}]); }
        let chunks = [Chunk { kind: JSON_CHUNK, bytes: Arc::default() }];
        active(cancel)?;
        // 另存的根和全部引用已按所选依赖重排，遗漏的目标不能再以原编号补挂。
        feathrise_scene_glb::references::validate_document(&json)?;
        crate::data::writer::encode_parts(&chunks, &json, std::iter::once(binary.as_slice()), Some(cancel))
    }

    /// 独立骨架加入与所选另存复用相同的节点、集合、动画和缓冲重排，追加时使用目标已有表长。
    fn write_selection(&self, plan: Selection, copier: &mut Copier<'_>, destination: Option<(GlbParent, &GlbStructure)>)
        -> Result<(), String> {
        let existing = destination.map(|(_, target)| crate::data::bone_collections::BoneCollections::read(&target.json)).transpose()?;
        for item in &plan.selected {
            if !matches!(item.kind, "nodes" | "skins" | "animations") { copier.copy(item.kind, item.index)?; }
        }
        let first_skin = list(copier.draft, "skins")?.len();
        let skins = plan.skins.iter().enumerate().map(|(to, &from)| (from, first_skin + to)).collect();
        let mapped = copier.copy_nodes(&plan.nodes, &plan.full_nodes, &skins, &HashMap::new())?;
        for index in plan.skins {
            active(copier.cancel)?;
            let mut skin = object_at(&copier.source.json, "skins", index)?.clone();
            references::plain_kind("skins", &skin).map_err(|e| format!("skins[{index}] {e}"))?;
            skin["joints"] = json!(indices(&skin, "joints")?.into_iter().map(|i| mapped[&i]).collect::<Vec<_>>());
            if let Some(root) = skin.get_mut("skeleton") { *root = json!(mapped[&index_value(root)?]); }
            copier.remap_field(&mut skin, "inverseBindMatrices", "accessors")
                .map_err(|e| format!("skins[{index}]/inverseBindMatrices {e}"))?;
            push(copier.draft, "skins", skin);
        }
        let roots: Vec<_> = plan.nodes.iter().filter(|&&id| self.nodes[id].parent.is_none()).map(|id| mapped[id]).collect();
        if let Some((parent, _)) = destination {
            for node in roots { attach(copier.draft, parent, node); }
        } else if !roots.is_empty() {
            copier.draft["scenes"] = json!([{"nodes": roots}]);
            copier.draft["scene"] = json!(0);
        }
        // 加入另一份文档只追加，使用与单独导入动作相同的名称分配规则，原片段不改名。
        let mut unique = if let Some((_, target)) = destination && !plan.animations.is_empty() {
            Some(Self::clip_name_allocator(list(&target.json, "animations")?.iter().enumerate()
                .map(|(i, clip)| Self::clip_display_name(clip, i).into_owned())))
        } else { None };
        for (pos, name) in plan.animations {
            let animation = object_at(&copier.source.json, "animations", pos)?;
            let next = list(copier.draft, "animations")?.len();
            copier.copy_animation(animation, &mapped, &HashMap::new(), true, destination.is_some())
                .map_err(|e| format!("animations[{pos}] {e}"))?;
            let copied = copier.draft["animations"].get_mut(next).ok_or_else(|| format!("animations[{pos}] 无可迁移的通道"))?;
            if let Some(unique) = &mut unique {
                copied["name"] = Value::String(unique(Self::checked_clip_name(&name)?));
            } else if Self::clip_display_name(copied, next) != name {
                copied["name"] = Value::String(name);
            }
        }
        self.source.bone_collections.project(&mapped, copier.draft, existing)?;
        Ok(())
    }
}

impl GlbStructure {
    /// 显式选择骨架后，可一笔加入同源网格、资源与完整动作。只重排新条目，禁止改绑目标角色。
    pub fn copy_selection_from(&mut self, source: &AnimationDocument, items: &[ContentItem], parent: GlbParent,
        asset_root: &Path, cancel: &AtomicBool) -> Result<(), String> {
        active(cancel)?;
        if !items.iter().any(|item| item.kind == ContentKind::Skin) {
            return Err("请明确选择要加入的独立骨架，可同时选取同源对象、动作和材质".into());
        }
        let glb = source.structure_snapshot_checked(Some(cancel))?;
        glb.check_transfer_chunks()?;
        let plan = Selection::collect(source, &glb, items, Purpose::Append, cancel)?;
        plan.check_independent(&glb, cancel)?;
        self.append_from(&glb, Some(asset_root), cancel, |copier, target| {
            if parent == GlbParent::Scene(0) && list(copier.draft, "scenes")?.is_empty() {
                ensure_scene_zero(copier.draft)?;
            }
            child_indices(copier.draft, parent)?;
            let ancestors = Hierarchy::read(copier.draft)?.lineage(parent)?;
            if let GlbParent::Node(id) = parent {
                target.ensure_bone_unlocked(id)?;
                check_static_ancestors(copier.draft, ancestors.iter().copied())?;
                if !accumulate(copier.draft, &ancestors)?.abs_diff_eq(Mat4::IDENTITY, 1e-6) {
                    return Err(format!("目标父级 nodes[{id}] 会改变关节静置空间，请选择场景根或等价空间"));
                }
            }
            source.write_selection(plan, copier, Some((parent, target)))?;
            // 只拦截落入本次新增区间的旧悬空引用，防止目标网格、动作或材质意外接管新资源。
            let mut additions = HashMap::new();
            for kind in references::TABLES {
                let first = list(&target.json, kind)?.len();
                let mut end = list(copier.draft, kind)?.len();
                // 无首缓冲或首缓冲为外链时，AppendBuffer::finish 才给新增视图分配独立缓冲编号。
                if kind == "buffers" && list(&target.json, kind)?.first().is_none_or(|b| b.get("uri").is_some())
                    && list(copier.draft, "bufferViews")?.len() > list(&target.json, "bufferViews")?.len() {
                    end += 1;
                }
                if first < end { additions.insert(kind, first..end); }
            }
            // 文件级约束、控制骨骼与身体碰撞体不在普通资源表中，同样不能认领追加的节点号。
            if let Some(nodes) = additions.get("nodes") {
                target.check_rig_detach(|id| nodes.contains(&id))
                    .map_err(|e| format!("目标 feathriseRig 的旧引用会影响新增骨架。{e}"))?;
            }
            for (kind, depends_on) in [
                ("nodes", &["skins", "meshes", "cameras"][..]),
                ("skins", &["nodes", "accessors"]),
                ("animations", &["nodes"]),
                ("meshes", &["accessors", "materials", "bufferViews"]),
                ("materials", &["textures"]),
                ("textures", &["images", "samplers"]),
                ("images", &["bufferViews"]),
                ("accessors", &["bufferViews"]),
                ("bufferViews", &["buffers"]),
            ] {
                if !depends_on.iter().any(|key| additions.contains_key(key)) { continue; }
                for (index, owner) in list(&target.json, kind)?.iter().enumerate() {
                    let refs = References::read(kind, owner, Some(&target.json), cancel)?;
                    for (field, id) in refs.fields {
                        if additions.get(id.kind).is_some_and(|range| range.contains(&id.index)) {
                            return Err(format!("目标 {kind}[{index}]{field} 越界，会误绑新增的 {}[{}]", id.kind, id.index));
                        }
                    }
                }
            }
            Ok(())
        })
    }
}

#[derive(Clone, Default)]
struct SkinNode {
    root: usize,
    subtree: std::ops::Range<usize>,
}

/// 读取器已验证节点形成森林。一次非递归遍历记录每棵子树的连续区间，避免多套骨架逐次沿深层关节追父。
fn skin_tree(doc: &AnimationDocument, json: &Value, cancel: &AtomicBool) -> Result<Vec<SkinNode>, String> {
    let mut tree = vec![SkinNode::default(); doc.nodes.len()];
    let mut stack = Vec::new();
    let mut order = 0;
    for (root, node) in doc.nodes.iter().enumerate() {
        if node.parent.is_some() { continue; }
        stack.push((root, false));
        while let Some((id, leaving)) = stack.pop() {
            active(cancel)?;
            let span = tree.get_mut(id).ok_or("骨架层级节点越界")?;
            if leaving {
                span.subtree.end = order;
                continue;
            }
            *span = SkinNode { root, subtree: order..order };
            order += 1;
            stack.push((id, true));
            for child in list(&json["nodes"][id], "children")? {
                stack.push((index_value(child)?, false));
            }
        }
    }
    Ok(tree)
}

/// 所选另存、独立骨架复制和后续动作导入共用关节、逆绑定和层级校验。
fn check_skin(json: &Value, tree: &[SkinNode], index: usize, cancel: &AtomicBool)
    -> Result<(HashSet<usize>, Option<usize>), String> {
    let skin = object_at(json, "skins", index)?;
    let root = skin.get("skeleton").map(index_value).transpose()?;
    let mut joints = HashSet::new();
    let mut first = None;
    for joint in list(skin, "joints")? {
        active(cancel)?;
        let joint = index_value(joint)?;
        let node = tree.get(joint).ok_or_else(|| format!("skins[{index}]/joints 的 nodes[{joint}] 不存在"))?;
        if !joints.insert(joint) { return Err(format!("skins[{index}]/joints 为空或含重复关节")); }
        if let Some(root) = root {
            if tree.get(root).is_none_or(|r| !r.subtree.contains(&node.subtree.start)) {
                return Err(format!("skins[{index}]/skeleton 骨架根不是关节 nodes[{joint}] 的祖先"));
            }
        } else if first.replace(node.root).is_some_and(|prior| prior != node.root) {
            return Err(format!("skins[{index}]/joints 中的 nodes[{joint}] 与前面的关节没有共同的骨架根"));
        }
    }
    if joints.is_empty() { return Err(format!("skins[{index}]/joints 为空或含重复关节")); }
    let bind = skin.get("inverseBindMatrices").map(index_value).transpose()
        .map_err(|e| format!("skins[{index}]/inverseBindMatrices {e}"))?;
    if let Some(id) = bind {
        let accessor = object_at(json, "accessors", id)
            .map_err(|e| format!("skins[{index}]/inverseBindMatrices {e}"))?;
        if accessor["type"] != "MAT4" || accessor["componentType"] != 5126
            || index_field(accessor, "count").ok().is_none_or(|count| count < joints.len()) {
            return Err(format!("skins[{index}]/inverseBindMatrices 的 accessors[{id}] 需要为每个关节提供 FLOAT MAT4"));
        }
    }
    Ok((joints, bind))
}

impl AnimationDocument {
    pub(in crate::data) fn independent_skins(&self, ids: impl Iterator<Item = usize>, visible: &HashSet<usize>,
        cancel: &AtomicBool) -> Result<Vec<usize>, String> {
        active(cancel)?;
        let mut ids = ids.peekable();
        if ids.peek().is_none() { return Ok(Vec::new()); }
        let glb = self.source_structure();
        let tree = skin_tree(self, &glb.json, cancel)?;
        let mut valid = Vec::new();
        let mut matrices = HashMap::new();
        for id in ids {
            active(cancel)?;
            let Ok((joints, bind)) = check_skin(&glb.json, &tree, id, cancel) else { continue; };
            let skin = &glb.json["skins"][id];
            if !joints.is_subset(visible) || skin.get("skeleton").is_some_and(|_| !index_field(skin, "skeleton")
                .is_ok_and(|root| visible.contains(&root))) { continue; }
            // 单个闲置坏视图不能妨碍其他候选。数量已逐套核对，共用的矩阵内容只读一次。
            if bind.is_some_and(|key| !*matrices.entry(key)
                .or_insert_with(|| glb.validate_selected_skins([id], [], cancel).is_ok())) { continue; }
            valid.push(id);
        }
        active(cancel)?;
        Ok(valid)
    }
}

impl Selection {
    fn check_skins(&self, source: &AnimationDocument, glb: &GlbStructure, cancel: &AtomicBool) -> Result<(), String> {
        if self.skins.is_empty() { return Ok(()); }
        let tree = skin_tree(source, &glb.json, cancel)?;
        for &index in &self.skins {
            active(cancel)?;
            check_skin(&glb.json, &tree, index, cancel)?;
        }
        // 读取器会对无效集合退回空集合，明确携带骨架时不能把这种回退写成有效的空集合。
        GlbStructure::check_bone_collection_indices(&glb.json)
    }

    fn check_independent(&self, glb: &GlbStructure, cancel: &AtomicBool) -> Result<(), String> {
        for &position in self.animations.keys() {
            let raw = object_at(&glb.json, "animations", position)?;
            let channels = list(raw, "channels")?;
            if channels.is_empty() { return Err(format!("animations[{position}] 缺少可独立迁移的通道")); }
            let carries_mesh = |id: usize| self.full_nodes.contains(&id) && glb.json["nodes"][id].get("mesh").is_some();
            for (i, channel) in channels.iter().enumerate() {
                active(cancel)?;
                let node = index_field(&channel["target"], "node")
                    .map_err(|e| format!("animations[{position}]/channels/{i}/target/node {e}"))?;
                let path = channel["target"]["path"].as_str().unwrap_or_default();
                let supported = match path {
                    "translation" | "rotation" | "scale" => self.nodes.contains(&node),
                    "weights" => carries_mesh(node),
                    _ => false,
                };
                if !supported {
                    return Err(format!("animations[{position}]/channels/{i} 的 nodes[{node}]/{path} 需要明确选择同源骨架或对象"));
                }
            }
            for (_, node) in references::material_targets(raw).map_err(|e| format!("animations[{position}] {e}"))? {
                if !carries_mesh(node) { return Err(format!("animations[{position}] 的材质轨道需要同时选择 nodes[{node}] 的网格")); }
            }
        }
        glb.validate_selected_skins(self.skins.iter().copied(), self.full_nodes.iter().copied(), cancel)
    }
}
