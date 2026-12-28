//! 主动清理的只读预览和候选。按依赖方向压缩四张表，旧材质命令只压缩其中一张。
//! 图元、实例槽和动画指针共用依赖检查的引用位置。普通保存不调用本模块。

use super::*;
use crate::data::structure::extensions;

/// 以原表名和编号区分重名资源。未变化的项不占预览行。
#[derive(Debug, PartialEq, Eq)]
pub struct GlbCleanupItem {
    pub id: GlbResourceId,
    pub name: String,
    pub new_index: Option<usize>,
}

/// 预览与确认必须对应同一个候选。确认方核对任务和文档版本后才将它交给已有结构历史。
#[derive(Debug, Default)]
pub struct GlbCleanupPreview {
    pub removed: Vec<GlbCleanupItem>,
    pub renumbered: Vec<GlbCleanupItem>,
    pub candidate: Option<Arc<AnimationDocument>>,
}

impl AnimationDocument {
    pub fn preview_unused_resources(
        &self, root: Option<&Path>, cancel: &AtomicBool,
    ) -> Result<GlbCleanupPreview, String> {
        active(cancel)?;
        if !self.source.external_complete {
            return Err(self.warnings.first().cloned().unwrap_or_else(|| "外部资源未完整冻结，无法清理".into()));
        }
        let mut preview = GlbCleanupPreview::default();
        let candidate = self.edit_structure_checked(StructureEdit::Cleanup, |draft| {
            active(cancel)?;
            // 根场景、私有块、实际扩展和资源引用由整份体检一次核对，另查声明及私有根字段。
            draft.check_resource_root()?;
            let data = draft.resource_dependencies_in(root, cancel)?;
            if let Some(issue) = data.issues.first() {
                return Err(format!("资源依赖不完整，已取消清理。{}", issue.reason));
            }
            let marker = draft.scene_marker()?;
            if let Some(marker) = marker && !draft.trusted_geometry(marker)? {
                return Err(format!("nodes[{marker}] 场景作者几何摘要失效，无法确认清理后保留原配方"));
            }
            // 所有节点、动画都保留，包含非默认场景以及尚未挂接到场景的节点。
            // 上游表先处理，下游只认仍存在的使用者。不能把未用网格引用的孤立材质算成在用。
            let mut cleanup = Cleanup { preview: Some(&mut preview), ..Default::default() };
            for kind in ["meshes", "materials", "textures", "images"] {
                let start = data.resources.partition_point(|row| row.id.kind < kind);
                let end = data.resources.partition_point(|row| row.id.kind <= kind);
                let rows = data.resources[start..end].iter().map(|row| row.users.as_slice());
                cleanup.compact(&mut draft.json, kind, rows, cancel)?;
            }
            // 重编码前释放仅用于本次重排的索引。场景作者配方由原结构事务调用 SDK 再核对。
            drop(cleanup);
            drop(data);
            active(cancel)?;
            if preview.removed.is_empty() { return Ok(false); }
            if let Some(marker) = marker { draft.refresh_cleanup_hash(marker)?; }
            active(cancel)?;
            Ok(true)
        })?;
        active(cancel)?;
        preview.candidate = candidate.map(Arc::new);
        Ok(preview)
    }
}

#[derive(Default)]
struct Cleanup<'a> {
    preview: Option<&'a mut GlbCleanupPreview>,
    // 只有已压缩的上游表才需要查回原编号。None 表示该使用者已从候选移除。
    maps: HashMap<&'static str, Vec<Option<usize>>>,
}

impl Cleanup<'_> {
    fn compact<'a>(
        &mut self, json: &mut Value, kind: &'static str,
        rows: impl ExactSizeIterator<Item = &'a [GlbResourceUse]>, cancel: &AtomicBool,
    ) -> Result<usize, String> {
        active(cancel)?;
        if rows.len() != list(json, kind)?.len() { return Err(format!("{kind} 引用表已变化")); }
        if rows.len() == 0 { return Ok(0); }

        // 仅取出当前表。使用者总在此前处理过的表或保留表里，原地移动条目不复制纹理或几何数据。
        let Value::Array(mut entries) = json[kind].take() else { return Err(format!("{kind} 不是数组")); };
        // 旧材质菜单只取数量，图像也是最后一张表。两者都没有下游需要回查的新编号。
        let mut map = (self.preview.is_some() && kind != "images").then(|| Vec::with_capacity(entries.len()));
        let mut kept = 0;
        for (index, users) in rows.enumerate() {
            active(cancel)?;
            let id = GlbResourceId { kind, index };
            let mut used = false;
            for usage in users {
                active(cancel)?;
                let owner = usage.owner;
                let position = match self.maps.get(owner.kind) {
                    Some(remap) => match remap.get(owner.index).ok_or("清理时使用者编号无效")? {
                        Some(mapped) => *mapped,
                        None => continue,
                    },
                    None => owner.index,
                };
                used = true;
                if index == kept { break; }
                // SDK 对已存在的内置网格同时核对配方、节点号和网格号，改两个字段也不能更换身份。
                if usage.field == "/extras/feathrise_builtin_mesh" {
                    return Err(format!("nodes[{}] 的场景作者网格 meshes[{index}] 不能改号，已取消清理", owner.index));
                }
                let slot = json.get_mut(owner.kind).and_then(|table| table.get_mut(position))
                    .and_then(|value| value.pointer_mut(&usage.field))
                    .ok_or_else(|| format!("{}[{}]{} 引用位置已变化", owner.kind, owner.index, usage.field))?;
                remap_slot(slot, id, kept)?;
            }
            let new_index = used.then_some(kept);
            if let Some(map) = &mut map { map.push(new_index); }
            if new_index != Some(index) && let Some(preview) = &mut self.preview {
                let name = entries[index]["name"].as_str().unwrap_or_default().to_owned();
                let item = GlbCleanupItem { id, name, new_index };
                if used { preview.renumbered.push(item); }
                else { preview.removed.push(item); }
            }
            if used {
                entries.swap(kept, index);
                kept += 1;
            }
        }
        let removed = entries.len() - kept;
        if removed != 0 && let Some(map) = map { self.maps.insert(kind, map); }
        entries.truncate(kept);
        if kept == 0 {
            json.as_object_mut().ok_or("GLB 根不是对象")?.remove(kind);
        } else {
            json[kind] = Value::Array(entries);
        }
        Ok(removed)
    }
}

/// 数值槽只换编号。动画指针还要逐字保留材质属性、扩展和数组分量的后缀。
fn remap_slot(slot: &mut Value, old: GlbResourceId, new: usize) -> Result<(), String> {
    if let Some(pointer) = slot.as_str() {
        let prefix = format!("/{}/{}", old.kind, old.index);
        let suffix = pointer.strip_prefix(&prefix).filter(|s| s.is_empty() || s.starts_with('/'))
            .ok_or("清理时动画指针位置已变化")?;
        *slot = Value::String(format!("/{}/{new}{suffix}", old.kind));
    } else {
        if index_value(slot)? != old.index { return Err("清理时资源引用已变化".into()); }
        *slot = Value::from(new);
    }
    Ok(())
}

impl GlbStructure {
    /// 资源清理与材质原位编辑共用根声明检查，具体扩展的引用由依赖表核对。
    pub(in crate::data::structure) fn check_resource_root(&self) -> Result<(), String> {
        extensions::check_cleanup_declarations(&self.json)?;
        check_root_fields(&self.json)
    }

    /// 材质右键菜单仍只清理材质。未挂接的网格也持有材质，其他表的完整性与此命令无关。
    pub fn clean_unused_materials(&mut self) -> Result<usize, String> {
        let count = list(&self.json, "materials")?.len();
        if count == 0 { return Ok(0); }
        check_root_fields(&self.json)?;
        references::asset(&self.json)?;
        extensions::check_cleanup_fields(&self.json, |kind, value| match kind {
            None | Some("asset") => Ok(()),
            Some(kind) => references::private_fields(kind, value).map_err(|e| format!("{kind} {e}")),
        })?;
        let users = material_users(&self.json, count)?;
        if users.iter().all(|row| !row.is_empty()) { return Ok(0); }
        let mut next = self.clone();
        let removed = Cleanup::default().compact(
            &mut next.json, "materials", users.iter().map(Vec::as_slice), &AtomicBool::new(false),
        )?;
        if let Some(marker) = self.scene_marker()? {
            // 材质专用命令沿用旧行为。原本已失效的场景摘要保持原值，不能借清理认领外部更改。
            if self.trusted_geometry(marker)? { next.refresh_cleanup_hash(marker)?; }
            feathrise_scene_content::verify_scene_author_geometry_preserved(&self.encode()?, &next.encode()?)?;
        }
        *self = next;
        Ok(removed)
    }

    fn refresh_cleanup_hash(&mut self, marker: usize) -> Result<(), String> {
        let hash = self.geometry_hash();
        self.set_node_extra(marker, "feathrise_geometry_hash", Some(Value::String(hash)))
    }
}

/// 只检查材质的入口仍允许只读保留未知块及未参与重排的缺失图像、动画采样器等内容。
fn material_users(json: &Value, count: usize) -> Result<Vec<Vec<GlbResourceUse>>, String> {
    let mut users: Vec<Vec<_>> = (0..count).map(|_| Vec::new()).collect();
    let mut add = |owner: GlbResourceId, field: String, index: usize| -> Result<(), String> {
        users.get_mut(index).ok_or_else(|| format!(
            "{}[{}]{field} 引用了不存在的 materials[{index}]", owner.kind, owner.index
        ))?.push(GlbResourceUse { owner, field });
        Ok(())
    };
    for (index, mesh) in list(json, "meshes")?.iter().enumerate() {
        let owner = GlbResourceId { kind: "meshes", index };
        for (i, primitive) in list(mesh, "primitives")?.iter().enumerate() {
            references::primitive_materials(primitive, &format!("/primitives/{i}"), |field, id| add(owner, field, id))?;
        }
    }
    for (index, clip) in list(json, "animations")?.iter().enumerate() {
        let owner = GlbResourceId { kind: "animations", index };
        for (i, channel) in list(clip, "channels")?.iter().enumerate() {
            if let Some(id) = references::animation_pointer(channel)? && id.kind == "materials" {
                add(owner, format!("/channels/{i}/target/extensions/KHR_animation_pointer/pointer"), id.index)?;
            }
        }
    }
    Ok(users)
}

/// 条目内部由共享引用收集器核对。根属性不属于任何资源行，须单独排除未登记的私有引用。
fn check_root_fields(json: &Value) -> Result<(), String> {
    for key in json.as_object().ok_or("GLB 根不是对象")?.keys() {
        if !references::TABLES.contains(&key.as_str()) && !matches!(key.as_str(),
            "asset" | "scene" | "extras" | "extensions" | "extensionsUsed" | "extensionsRequired") {
            return Err(format!("无法核对 GLB 根字段 /{key} 的资源引用"));
        }
    }
    if let Some(extras) = json.get("extras") {
        for key in extras.as_object().ok_or("无法核对 GLB 根 /extras 的资源引用")?.keys() {
            match key.as_str() {
                crate::data::bone_collections::KEY => GlbStructure::check_bone_collection_indices(json)?,
                "feathriseRig" => { crate::data::RigDefinition::decode(json)?; }
                _ => return Err(format!("无法核对 GLB 根 /extras/{key} 的资源引用")),
            }
        }
    }
    Ok(())
}
