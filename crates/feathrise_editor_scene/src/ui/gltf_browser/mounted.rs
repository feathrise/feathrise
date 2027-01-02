//! 已采用文件行与当前场景的对应关系，换代后禁止旧行继续操作。
use super::{EditorGltfMeshSelection, content::{self, Kind}};
use std::{path::Path, sync::Arc};
use feathrise_editor_ui::localization::EditorLocale;
pub(crate) use feathrise_editor_scene_model::tree::mounted::{BuiltinPart, FileRow, MountedFile};
#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
use super::content::Index;

pub(crate) trait MountedRow: Sized {
    fn main_placement_id<'a>(&self, state: &'a super::EditorGltfBrowserState) -> Option<&'a str>;
    fn adopted<'a>(&self, state: &'a super::EditorGltfBrowserState) -> Option<&'a Arc<MountedFile>>;
    fn current(&self, state: &super::EditorGltfBrowserState) -> bool;
    fn reloaded(&self, state: &super::EditorGltfBrowserState, released_source_pick: bool) -> Option<Self>;
    fn at(file: &Arc<MountedFile>, instance: Option<String>, raw: usize, state: &super::EditorGltfBrowserState) -> Self;
    fn draft_builtin(file: &Arc<MountedFile>, id: &str, raw: usize, state: &super::EditorGltfBrowserState) -> Option<Self>;
    fn builtin(file: &Arc<MountedFile>, id: &str, part: BuiltinPart, raw: usize,
        draft_builtin: bool, state: &super::EditorGltfBrowserState) -> Self;
    fn owner<'a>(&'a self, state: &'a super::EditorGltfBrowserState) -> Option<&'a str>;
    fn main_builtin<'a>(file: &Arc<MountedFile>, raw: usize, state: &'a super::EditorGltfBrowserState) -> Option<(&'a str, BuiltinPart)>;
    fn builtin_branch<'a>(&'a self, raw: usize, state: &'a super::EditorGltfBrowserState) -> Option<(&'a str, BuiltinPart)>;
    fn properties(&self, state: &super::EditorGltfBrowserState) -> Option<feathrise_editor_animation_model::request::GlbTreeProperties>;
    fn label(&self, state: &super::EditorGltfBrowserState, locale: EditorLocale) -> (String, bevy::prelude::Color);
    fn material_path(&self, placement: Option<usize>, draft: &crate::authoring::EditorSceneDraft) -> Option<String>;
}

impl MountedRow for FileRow {
    /// 主文件的原生行只有在当前版本中直接代表摆放时，才能把操作交给整个实例。
    fn main_placement_id<'a>(&self, state: &'a super::EditorGltfBrowserState) -> Option<&'a str> {
        if self.draft_builtin {
            let (id, BuiltinPart::Object) = self.builtin.as_ref()? else { return None };
            return self.current(state).then(|| state.hierarchy().builtin_placement(id).unwrap().placement_id.as_str());
        }
        let main = state.main_file.as_ref()?;
        if self.instance.is_some() || !Arc::ptr_eq(&self.file, &main.file) { return None; }
        main.placement_at(self.raw)
    }

    fn adopted<'a>(&self, state: &'a super::EditorGltfBrowserState) -> Option<&'a Arc<MountedFile>> {
        match &self.instance {
            Some(id) => state.placement_asset_paths.get(id).and_then(|relative| state.mounted_file(relative)),
            None => state.main_file.as_ref().map(|main| &main.file),
        }
    }

    /// 热更、撤销或换场景后，行号只对建立它的那一份已采用文件有效。
    fn current(&self, state: &super::EditorGltfBrowserState) -> bool {
        if !self.file.index.scene_selection_valid(self.raw, state.compact_tree) { return false; }
        if let Some((id, _)) = &self.builtin {
            let Some(placement) = state.hierarchy().builtin_placement(id) else { return false; };
            if self.draft_builtin {
                return state.main_file.as_ref().is_some_and(|main|
                    Arc::ptr_eq(main.draft_builtin(&placement.asset_target), &self.file) && main.raw_for_placement(id).is_none());
            }
        }
        self.adopted(state).is_some_and(|file| Arc::ptr_eq(file, &self.file))
    }

    fn reloaded(&self, state: &super::EditorGltfBrowserState, released_source_pick: bool) -> Option<Self> {
        if let Some((id, part)) = &self.builtin {
            let placement = state.hierarchy().builtin_placement(id)?;
            let main = state.main_file.as_ref().filter(|main| main.file.path == self.file.path)?;
            return if main.raw_for_placement(id).is_some() {
                Some(Self::at(&main.file, None, main.builtin_raw(id, *part)?, state))
            } else { Self::draft_builtin(main.draft_builtin(&placement.asset_target), id, part.slot(), state) };
        }
        let file = self.adopted(state).filter(|file| file.path == self.file.path)?;
        let old = self.file.index.get(self.raw)?;
        let raw = file.index.reloaded_row(&self.file.index, Some(self.raw), old.content_item()).or_else(|| {
            // 本地源事务保留节点号，改名及其撤销可以续接原属 Scene0 的作者节点。磁盘热更仍须核对原名。
            let path = state.placement_asset_paths.get(self.instance.as_ref()?)?;
            if old.kind != Kind::Node || (!released_source_pick && state.source_glb_edits.version(path).is_none()) { return None; }
            self.file.binding(self.raw)?;
            let raw = file.index.node_row(old.index)?;
            (file.index.get(raw)?.kind == old.kind && file.binding(raw).is_some()).then_some(raw)
        })?;
        if !file.index.scene_selection_valid(raw, state.compact_tree) { return None; }
        Some(Self::at(file, self.instance.clone(), raw, state))
    }

    fn at(file: &Arc<MountedFile>, instance: Option<String>, raw: usize, state: &super::EditorGltfBrowserState) -> Self {
        if instance.is_none() && let Some((id, part)) = Self::main_builtin(file, raw, state) {
            return Self::builtin(file, id, part, raw, false, state);
        }
        let preference = state.file_folds.get(&instance);
        let collapsed = match preference {
            Some((version, folds)) if version.as_ptr() == Arc::as_ptr(file) => file.index.branch(raw, Some(folds)),
            Some((_, folds)) => file.index.branch_at_baseline(raw, folds.baseline),
            _ => file.index.branch(raw, None),
        }.filter(|_| file.index.view_has_children(raw, state.compact_tree));
        Self { file: file.clone(), instance, raw, collapsed, builtin: None, draft_builtin: false }
    }

    fn draft_builtin(file: &Arc<MountedFile>, id: &str, raw: usize, state: &super::EditorGltfBrowserState) -> Option<Self> {
        let part = BuiltinPart::from_kind(file.index.get(raw)?.kind)?;
        Some(Self::builtin(file, id, part, raw, true, state))
    }

    fn builtin(file: &Arc<MountedFile>, id: &str, part: BuiltinPart, raw: usize,
        draft_builtin: bool, state: &super::EditorGltfBrowserState) -> Self {
        let preference = state.builtin_folds.get(id);
        let collapsed = file.index.view_has_children(raw, state.compact_tree).then(|| preference.is_none_or(|folds|
            !folds[part.slot()]));
        Self { file: file.clone(), instance: None, raw, collapsed, builtin: Some((id.to_owned(), part)), draft_builtin }
    }

    fn owner<'a>(&'a self, state: &'a super::EditorGltfBrowserState) -> Option<&'a str> {
        self.builtin.as_ref().map(|(id, _)| id.as_str()).or(self.instance.as_deref())
            .or_else(|| state.main_file.as_ref()?.owner(self.raw))
    }

    fn main_builtin<'a>(file: &Arc<MountedFile>, raw: usize, state: &'a super::EditorGltfBrowserState) -> Option<(&'a str, BuiltinPart)> {
        let main = state.main_file.as_ref().filter(|main| Arc::ptr_eq(file, &main.file))?;
        let id = main.owner(raw).filter(|id| state.hierarchy().builtin_placement(id).is_some())?;
        let part = BuiltinPart::from_kind(file.index.get(raw)?.kind)?;
        (main.builtin_raw(id, part) == Some(raw)).then_some((id, part))
    }

    fn builtin_branch<'a>(&'a self, raw: usize, state: &'a super::EditorGltfBrowserState) -> Option<(&'a str, BuiltinPart)> {
        // 收起其他分支会访问同一主文件的其他摆放，必须按当前处理行找归属。
        if self.instance.is_some() { return None; }
        if !self.draft_builtin { return Self::main_builtin(&self.file, raw, state); }
        Some((&self.builtin.as_ref()?.0, BuiltinPart::from_kind(self.file.index.get(raw)?.kind)?))
    }

    fn properties(&self, state: &super::EditorGltfBrowserState) -> Option<feathrise_editor_animation_model::request::GlbTreeProperties> {
        let mut properties = self.file.index.properties_for(self.raw, !self.draft_builtin)?;
        if self.builtin.is_some() { properties.name = self.label(state, EditorLocale::Chinese).0; }
        Some(properties)
    }

    fn label(&self, state: &super::EditorGltfBrowserState, locale: EditorLocale) -> (String, bevy::prelude::Color) {
        use content::presentation::{caption, localized};
        let row = self.file.index.get(self.raw).unwrap();
        let Some((id, part)) = &self.builtin else { return row.label(locale); };
        let title = match part {
            BuiltinPart::Object => {
                let name = state.hierarchy().builtin_placement(id).map(|placement| placement.editor.name.as_str()).filter(|name| !name.is_empty());
                caption(name.unwrap_or(id)).collect()
            }
            BuiltinPart::Mesh => localized(locale, "网格 (1 图元)", "Mesh (1 primitive)").into(),
            BuiltinPart::Primitive => localized(locale, "图元 0", "Primitive 0").into(),
        };
        (title, row.kind.color())
    }

    /// 放在主文件和引用实例下的同名材质不能互相借用路径，重绑后的旧行也不能继续写。
    fn material_path(&self, placement: Option<usize>, draft: &crate::authoring::EditorSceneDraft) -> Option<String> {
        let path = match (&self.instance, placement) {
            (Some(id), Some(slot)) => {
                let record = draft.placements.placements.get(slot)?;
                if record.id != *id || record.asset_target.is_builtin() { return None; }
                record.asset_path.clone()
            }
            (None, None) if draft.placement_glb_hash.is_some() => draft.placements_path(),
            _ => return None,
        };
        (self.file.path == crate::authoring::workspace_asset_root().join(&path)).then_some(path)
    }
}

impl super::EditorGltfBrowserState {
    /// 手柄和时间轴选骨后，按该实例已挂载的文件行回显，不按名称查找同源节点。
    pub(in crate::ui) fn inspect_animated_node(&mut self, instance: &str, path: &str, node: usize)
        -> Option<feathrise_editor_animation_model::request::GlbTreeProperties> {
        if self.placement_asset_paths.get(instance)?.as_str() != path { return None; }
        let file = self.mounted_file(path)?;
        let row = FileRow::at(file, Some(instance.to_owned()), file.index.node_row(node)?, self);
        let properties = row.properties(self)?;
        self.select_file_row(&row, row.mesh_selection(false));
        Some(properties)
    }

    /// 草稿换上无标签的显示网格后，只能从同一文件的完整 Scene0 节点绑定恢复编号。
    pub(crate) fn mounted_mesh_index(&self, edits: &crate::authoring::source_glbs::SourceGlbEdits,
        source: &str, node: usize, path: &[String], name: &str) -> Option<u32> {
        // 场景事务已冻结实际文件目录。没有场景草稿才允许读磁盘目录，独立标签的同路径草稿不能授予编号。
        let file = if let Some(version) = edits.version(source) {
            &version.file
        } else {
            self.ready_index(source, None)?;
            self.assets.get(source)?.file.as_ref()?
        };
        let current = file.node_binding(node)?;
        (current.node_path == path && current.mesh_name == name && (current.valid || name.trim().is_empty()))
            .then_some(current.mesh_index?)
    }

    /// 无名网格只在当前实例和目录内有效。高亮、取景和编辑都核对同一对编号，不授权持久名称绑定。
    pub(crate) fn unnamed_mesh(&self, mesh: &EditorGltfMeshSelection) -> Option<(usize, u32)> {
        let address = (mesh.node_index?, mesh.mesh_index?);
        if mesh.valid
            || !mesh.mesh_name.trim().is_empty() || self.duplicate_placement_ids.contains(&mesh.placement_id)
            || self.picked_file.as_ref().is_some_and(|row| row.instance.as_ref() != Some(&mesh.placement_id) || !row.current(self))
        { return None; }
        let path = self.placement_asset_paths.get(&mesh.placement_id)?;
        (self.mounted_mesh_index(&self.source_glb_edits, path, address.0, &mesh.node_path, &mesh.mesh_name)? == address.1).then_some(address)
    }

    /// 只供当前场景动画描边。动画会话接管文件目录后，无名网格仍不能借该目录取得场景编辑权。
    pub(crate) fn animated_node_outline(
        &self, target: &feathrise_editor_animation_model::media::SceneAnimationTarget,
        animation: &feathrise_editor_animation_model::resources::AnimationEditorState,
    ) -> Option<(usize, usize)> {
        let mesh = self.transform_source_node()?;
        let node = mesh.node_index?;
        let row = self.picked_file.as_ref()?;
        let session = animation.current()?;
        if target.model_tool || target.instance != mesh.placement_id || mesh.valid || !mesh.mesh_name.trim().is_empty()
            || self.duplicate_placement_ids.contains(&target.instance) || self.source_glb_edits.version(&target.path).is_some()
            || self.placement_asset_paths.get(&target.instance)? != &target.path
            || animation.active.as_ref()? != &row.file.path
            || row.file.path.strip_prefix(&target.asset_root).ok()? != Path::new(&target.path)
            || !animation.timeline_shown() || animation.rig_preview.is_some() || session.selected_node != Some(node)
            || session.source_changed || session.mesh_visual_conflict || session.mesh_visual_revalidation.is_some()
        { return None; }
        let index = self.ready_index(&target.path, Some(&session.document))?;
        let binding = row.source_mesh()?;
        let entry = index.get(index.scene_mesh_row(node)?)?;
        let Kind::Mesh(count) = entry.kind else { return None; };
        (Arc::ptr_eq(index, &row.file.index) && binding.node_path == mesh.node_path
            && binding.mesh_name == mesh.mesh_name && mesh.mesh_index? as usize == entry.index).then_some((node, count))
    }

    pub(in crate::ui) fn is_current_file_item(&self, path: &Path, item: Option<feathrise_editor_animation_model::data::ContentItem>) -> bool {
        self.picked_file.as_ref().is_some_and(|row|
            row.file.path.as_path() == path && row.content_item() == item && row.current(self))
    }

    #[cfg(test)]
    pub(crate) fn select_test_main_node(&mut self, path: PathBuf, index: Arc<Index>, tree: &mut feathrise_editor_animation_model::request::GlbTreeSelection) {
        let file = MountedFile::new(path.clone(), index);
        self.main_file = Some(super::main_file::MainFile::new(file.clone(), &[(0, "placement".into())].into()));
        let row = FileRow::at(&file, None, file.index.node_row(0).unwrap(), self);
        self.select_file_row(&row, None);
        tree.select(path, row.content_item(), false, false, false);
        tree.properties = row.properties(self);
    }

    /// 单击或显式聚焦同一文件行时，保留所属实例和精确资源身份。
    pub(crate) fn select_file_row(&mut self, row: &FileRow, mesh: Option<EditorGltfMeshSelection>) {
        self.selected_placement_id = row.owner(self).map(str::to_owned);
        self.selection = mesh;
        self.picked_file = Some(row.clone());
    }

    /// 文件后代保留所属摆放和网格供属性及高亮使用。只有选中摆放本身才能改变其坐标。
    pub(crate) fn transform_placement_id(&self) -> Option<&str> {
        let id = self.selected_placement_id.as_deref()?;
        if let Some(row) = &self.picked_file {
            return (row.main_placement_id(self) == Some(id)).then_some(id);
        }
        self.transform_source_node().is_none().then_some(id)
    }

    /// 视口直接命中沿用精确源节点。显式文件行还须是当前实例的 Node，网格、图元、骨骼仅共享绑定。
    pub(crate) fn transform_source_node(&self) -> Option<&EditorGltfMeshSelection> {
        let mesh = self.selection.as_ref()?;
        let node = mesh.node_index?;
        if self.selected_placement_id.as_ref() != Some(&mesh.placement_id) { return None; }
        if let Some(file) = &self.picked_file {
            if file.instance.as_ref() != Some(&mesh.placement_id) || !file.current(self)
                || file.author_node() != Some(node) { return None; }
        }
        Some(mesh)
    }
}
