//! 所选另存和依赖检查共享选择范围。祖先与普通动作目标只保留变换，形态键和材质轨道需要完整网格。

use super::*;

#[derive(Default)]
pub(super) struct Selection {
    pub selected: BTreeSet<GlbResourceId>,
    pub full_nodes: HashSet<usize>,
    pub nodes: BTreeSet<usize>,
    pub skins: BTreeSet<usize>,
    pub animations: BTreeSet<usize>,
}

impl Selection {
    pub fn read(document: &AnimationDocument, glb: &GlbStructure, items: &[ContentItem], cancel: &AtomicBool)
        -> Result<Self, String> {
        active(cancel)?;
        if items.is_empty() { return Err("请在独立 GLB 中选择要检查的内容".into()); }
        let mut plan = Self::default();
        let mut roots = Vec::new();
        let json = &glb.json;
        // 草稿可能重排过展示行或删除过片段，稳定编号只能在编码采用的文件顺序里解析。
        let mut ordered = None;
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
                    plan.animations.insert(index);
                    let clip = ordered.as_ref().and_then(|clips| clips.get(index)).ok_or("所选动画已改变")?;
                    plan.full_nodes.extend(clip.channels.iter().filter(|c| c.is_material() && !c.keys.is_empty()).map(|c| c.node));
                    for (i, channel) in list(value, "channels")?.iter().enumerate() {
                        active(cancel)?;
                        if let Some(id) = animation_pointer(channel).map_err(|e| format!("animations[{index}]/channels/{i} {e}"))? {
                            return Err(format!("animations[{index}]/channels/{i} 无法安全重映射指向 {}[{}] 的 KHR_animation_pointer", id.kind, id.index));
                        }
                        let target = index_field(&channel["target"], "node")
                            .map_err(|e| format!("animations[{index}]/channels/{i}/target/node {e}"))?;
                        plan.nodes.insert(target);
                        if channel["target"]["path"] == "weights" { plan.full_nodes.insert(target); }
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
                plan.skins.insert(index_value(skin).map_err(|e| format!("nodes[{node}]/skin {e}"))?);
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
            let mut parent = document.nodes.get(node).ok_or_else(|| format!("所选内容引用了不存在的 nodes[{node}]"))?.parent;
            while let Some(id) = parent {
                active(cancel)?;
                if !plan.nodes.insert(id) { break; }
                parent = document.nodes.get(id).ok_or_else(|| format!("父节点 nodes[{id}] 不存在"))?.parent;
            }
        }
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
        let glb = self.structure_snapshot()?;
        glb.check_transfer_chunks()?;
        references::asset(&glb.json)?;
        let plan = Selection::read(self, &glb, selection, cancel)?;
        let mut json = json!({ "asset": glb.json["asset"] });
        let mut binary = Vec::new();
        let root = root.or_else(|| self.source_path().parent());
        let mut copier = Copier::new(&glb, &mut json, &mut binary, root, cancel);
        for item in &plan.selected {
            if !matches!(item.kind, "nodes" | "skins" | "animations") { copier.copy(item.kind, item.index)?; }
        }
        let skins = plan.skins.iter().enumerate().map(|(to, &from)| (from, to)).collect();
        let mapped = copier.copy_nodes(&plan.nodes, &plan.full_nodes, &skins, &HashMap::new())?;
        for index in plan.skins {
            active(cancel)?;
            let mut skin = object_at(&glb.json, "skins", index)?.clone();
            references::plain(&skin).map_err(|e| format!("skins[{index}] {e}"))?;
            skin["joints"] = json!(indices(&skin, "joints")?.into_iter().map(|i| mapped[&i]).collect::<Vec<_>>());
            if let Some(root) = skin.get_mut("skeleton") { *root = json!(mapped[&index_value(root)?]); }
            copier.remap_field(&mut skin, "inverseBindMatrices", "accessors")
                .map_err(|e| format!("skins[{index}]/inverseBindMatrices {e}"))?;
            push(copier.draft, "skins", skin);
        }
        let roots: Vec<_> = plan.nodes.iter().filter(|&&id| self.nodes[id].parent.is_none()).map(|id| mapped[id]).collect();
        if !roots.is_empty() {
            copier.draft["scenes"] = json!([{"nodes": roots}]);
            copier.draft["scene"] = json!(0);
        }
        for pos in plan.animations {
            let animation = object_at(&glb.json, "animations", pos)?;
            copier.copy_animation(animation, &mapped, &HashMap::new(), true, false)
                .map_err(|e| format!("animations[{pos}] {e}"))?;
        }
        copier.publish_extensions()?;
        self.source.bone_collections.project(&mapped, &mut json, None)?;
        if !binary.is_empty() { json["buffers"] = json!([{"byteLength": binary.len()}]); }
        let chunks = [Chunk { kind: JSON_CHUNK, bytes: Arc::default() }];
        active(cancel)?;
        let bytes = encode_chunks(&chunks, &json, &binary)?;
        active(cancel)?;
        Ok(bytes)
    }
}
