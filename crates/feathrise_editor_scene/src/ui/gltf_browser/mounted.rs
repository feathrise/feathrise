//! 将一份公共 GLB 内容目录挂入工程场景。摆放只增加实例身份和作者绑定，文件层级由 Index 决定。

use super::{CachedGltfMesh, EditorGltfMeshSelection, content::{self, Index, Kind}};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{Arc, atomic::AtomicBool}};
use feathrise_editor_ui::localization::EditorLocale;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BuiltinPart { Object, Mesh, Primitive }

impl BuiltinPart {
    pub(super) fn slot(self) -> usize { self as usize }
    fn from_kind(kind: Kind) -> Option<Self> {
        match kind {
            Kind::Node => Some(Self::Object),
            Kind::Mesh(1) => Some(Self::Mesh),
            Kind::Primitive { .. } => Some(Self::Primitive),
            _ => None,
        }
    }
}

/// 同一路径的多个摆放共享文件和源节点地址。后者用于旧水绑定、源节点变换和拖放事务。
pub(crate) struct MountedFile {
    pub(super) path: PathBuf,
    pub(super) index: Arc<Index>,
    pub(crate) meshes: Vec<CachedGltfMesh>,
    by_node: HashMap<usize, usize>,
    by_path: HashMap<Vec<String>, HashMap<String, usize>>,
}

impl CachedGltfMesh {
    pub(super) fn selection(&self, id: &str, duplicate: bool) -> EditorGltfMeshSelection {
        EditorGltfMeshSelection {
            placement_id: id.to_owned(), node_path: self.node_path.clone(), mesh_name: self.mesh_name.clone(),
            mesh_index: self.mesh_index, node_index: self.node_index, valid: self.valid && !duplicate,
            orphaned_water_binding: false, empty_source_folder: self.empty_source_folder,
        }
    }
}

impl MountedFile {
    /// 草稿目录已在后台索引全部源节点；保存交接只读取该节点的冻结网格编号。
    #[cfg(test)]
    pub(crate) fn source_node_mesh(&self, node: usize) -> Option<usize> {
        self.index.node_info(node)?.mesh
    }

    /// 已在后台的场景打开、源 GLB 草稿编辑直接使用同一份字节，不能再去磁盘取旧文件。
    pub(crate) fn from_bytes(path: &Path, bytes: &[u8]) -> Result<Arc<Self>, String> {
        let glb = bevy::gltf::gltf::binary::Glb::from_slice(bytes).map_err(|error| error.to_string())?;
        let index = Arc::new(content::decode(&glb.json, &AtomicBool::new(false))?);
        Ok(Self::new(path.to_owned(), index))
    }

    /// 直接读取当前网格结构，以便写时复制后立即暴露新的网格编号。
    pub(crate) fn from_structure(path: &Path, structure: &feathrise_editor_animation_model::data::GlbStructure, cancel: &AtomicBool)
        -> Result<Arc<Self>, String> {
        let index = content::from_json(structure.json(), None, cancel)?;
        Ok(Self::new(path.to_owned(), Arc::new(index)))
    }

    /// 主场景和 SDK 使用同一个默认场景，外部文件仍由 `from_bytes` 固定加载 Scene0。
    pub(crate) fn from_scene_bytes(path: &Path, bytes: &[u8]) -> Result<Arc<Self>, String> {
        let glb = bevy::gltf::gltf::binary::Glb::from_slice(bytes).map_err(|error| error.to_string())?;
        let mut index = content::decode(&glb.json, &AtomicBool::new(false))?;
        index.use_default_scene()?;
        Ok(Self::scene(path.to_owned(), Arc::new(index)))
    }

    pub(super) fn new(path: PathBuf, index: Arc<Index>) -> Arc<Self> {
        let mut file = Self { path, index, meshes: Vec::new(), by_node: HashMap::new(), by_path: HashMap::new() };
        // 摆放运行时只实例化 Scene0。其他场景和未挂接资源仍可浏览，不能冒充这个实例的水面或源网格。
        for raw in file.index.scene_zero() {
            let Some(row) = file.index.get(raw) else { continue };
            let (node, mesh, mesh_name) = match row.kind {
                Kind::Mesh(_) => {
                    let Some(node) = file.index.owner_node(raw) else { continue };
                    (node, u32::try_from(row.index).ok(), row.name.clone())
                }
                Kind::Node | Kind::Joint if file.index.is_source_folder(row.index) =>
                    (row.index, None, String::new()),
                _ => continue,
            };
            if file.by_node.contains_key(&node) { continue; }
            let mut node_path = Vec::new();
            let mut parent = Some(raw);
            while let Some(i) = parent {
                let Some(ancestor) = file.index.get(i) else { break };
                if matches!(ancestor.kind, Kind::Node | Kind::Joint) {
                    node_path.push(file.index.node_info(ancestor.index).and_then(|n| n.name.as_ref()).cloned().unwrap_or_default());
                }
                parent = file.index.parent(i);
            }
            node_path.reverse();
            let slot = file.meshes.len();
            let mut valid = !file.index.node_info(node).is_some_and(|n| n.folder)
                && super::stable_mesh_reference(&node_path, &mesh_name, mesh, true);
            let duplicate = file.by_path.entry(node_path.clone()).or_default().insert(mesh_name.clone(), slot);
            if let Some(previous) = duplicate {
                let prior: &mut CachedGltfMesh = &mut file.meshes[previous];
                prior.valid = false;
                valid = false;
            }
            file.by_node.insert(node, slot);
            file.meshes.push(CachedGltfMesh {
                node_index: Some(node), node_path, mesh_name, mesh_index: mesh, valid,
                empty_source_folder: mesh.is_none() && !file.index.has_children(raw),
            });
        }
        Arc::new(file)
    }

    /// 主场景按摆放 ID 和共享目录寻址；外部实例与水绑定才需要逐网格的名称路径缓存。
    pub(super) fn scene(path: PathBuf, index: Arc<Index>) -> Arc<Self> {
        Arc::new(Self { path, index, meshes: Vec::new(), by_node: HashMap::new(), by_path: HashMap::new() })
    }

    pub(super) fn binding(&self, raw: usize) -> Option<&CachedGltfMesh> {
        if !self.index.is_scene_zero_row(raw) { return None; }
        let row = self.index.get(raw)?;
        let node = match row.kind {
            Kind::Node | Kind::Joint => row.index,
            Kind::Mesh(_) | Kind::Primitive { .. } => self.index.owner_node(raw)?,
            _ => return None,
        };
        self.node_binding(node)
    }

    pub(super) fn node_binding(&self, index: usize) -> Option<&CachedGltfMesh> {
        self.meshes.get(*self.by_node.get(&index)?)
    }

    pub(super) fn find_mesh(&self, path: &[String], name: &str) -> Option<&CachedGltfMesh> {
        self.meshes.get(*self.by_path.get(path)?.get(name)?)
    }
}

#[derive(Clone)]
pub(crate) struct FileRow {
    pub(super) file: Arc<MountedFile>,
    /// None 是主 GLB，其余为本场景的具体摆放 ID；同源实例的选中、高亮、折叠互不串用。
    pub(super) instance: Option<String>,
    pub(super) raw: usize,
    pub(super) collapsed: Option<bool>,
    /// 内置节点各层和作者摆放一起换代，不以 GLB 的网格编号、节点号或行号作身份。
    pub(super) builtin: Option<(String, BuiltinPart)>,
    draft_builtin: bool,
}

impl PartialEq for FileRow {
    fn eq(&self, other: &Self) -> bool {
        self.same_row(other) && self.collapsed == other.collapsed
    }
}
impl Eq for FileRow {}
impl std::fmt::Debug for FileRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("FileRow").field(&self.file.path).field(&self.instance).field(&self.raw).finish()
    }
}

impl FileRow {
    pub(super) fn same_row(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.file, &other.file) && self.instance == other.instance && self.raw == other.raw
            && self.builtin == other.builtin
    }

    /// 隐藏的网格/图元保留属性选择，精简树只把高亮移到同一实例的所属节点。
    pub(super) fn compact_selects_owner(&self, other: &Self) -> bool {
        self.raw != other.raw && self.instance == other.instance && Arc::ptr_eq(&self.file, &other.file)
            && self.builtin.as_ref().map(|(id, _)| id) == other.builtin.as_ref().map(|(id, _)| id)
            && self.file.index.view_target(self.raw, true) == Some(other.raw)
    }

    /// 主文件的原生行只有在当前版本中直接代表摆放时，才能把操作交给整个实例。
    pub(super) fn main_placement_id<'a>(&self, state: &'a super::EditorGltfBrowserState) -> Option<&'a str> {
        if self.draft_builtin {
            let (id, BuiltinPart::Object) = self.builtin.as_ref()? else { return None };
            return self.current(state).then(|| state.builtin_placement(id).unwrap().placement_id.as_str());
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
    pub(crate) fn current(&self, state: &super::EditorGltfBrowserState) -> bool {
        if !self.file.index.scene_selection_valid(self.raw, state.compact_tree) { return false; }
        if let Some((id, _)) = &self.builtin {
            let Some(placement) = state.builtin_placement(id) else { return false; };
            if self.draft_builtin {
                return state.main_file.as_ref().is_some_and(|main|
                    Arc::ptr_eq(main.draft_builtin(&placement.asset_target), &self.file) && main.raw_for_placement(id).is_none());
            }
        }
        self.adopted(state).is_some_and(|file| Arc::ptr_eq(file, &self.file))
    }

    pub(super) fn reloaded(&self, state: &super::EditorGltfBrowserState, released_source_pick: bool) -> Option<Self> {
        if let Some((id, part)) = &self.builtin {
            let placement = state.builtin_placement(id)?;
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

    pub(super) fn at(file: &Arc<MountedFile>, instance: Option<String>, raw: usize, state: &super::EditorGltfBrowserState) -> Self {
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

    pub(super) fn draft_builtin(file: &Arc<MountedFile>, id: &str, raw: usize, state: &super::EditorGltfBrowserState) -> Option<Self> {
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

    pub(super) fn owner<'a>(&'a self, state: &'a super::EditorGltfBrowserState) -> Option<&'a str> {
        self.builtin.as_ref().map(|(id, _)| id.as_str()).or(self.instance.as_deref())
            .or_else(|| state.main_file.as_ref()?.owner(self.raw))
    }

    fn main_builtin<'a>(file: &Arc<MountedFile>, raw: usize, state: &'a super::EditorGltfBrowserState) -> Option<(&'a str, BuiltinPart)> {
        let main = state.main_file.as_ref().filter(|main| Arc::ptr_eq(file, &main.file))?;
        let id = main.owner(raw).filter(|id| state.builtin_placement(id).is_some())?;
        let part = BuiltinPart::from_kind(file.index.get(raw)?.kind)?;
        (main.builtin_raw(id, part) == Some(raw)).then_some((id, part))
    }

    pub(super) fn builtin_branch<'a>(&'a self, raw: usize, state: &'a super::EditorGltfBrowserState) -> Option<(&'a str, BuiltinPart)> {
        // 收起其他分支会访问同一主文件的其他摆放，必须按当前处理行找归属。
        if self.instance.is_some() { return None; }
        if !self.draft_builtin { return Self::main_builtin(&self.file, raw, state); }
        Some((&self.builtin.as_ref()?.0, BuiltinPart::from_kind(self.file.index.get(raw)?.kind)?))
    }

    #[cfg(feature = "validation")]
    pub(super) fn builtin_part(&self, id: &str) -> Option<&'static str> {
        let (owner, part) = self.builtin.as_ref()?;
        (owner == id).then_some(match part {
            BuiltinPart::Object => "object",
            BuiltinPart::Mesh => "mesh",
            BuiltinPart::Primitive => "primitive",
        })
    }

    pub(super) fn content_item(&self) -> Option<feathrise_editor_animation_model::data::ContentItem> {
        (!self.draft_builtin).then(|| self.file.index.get(self.raw)?.content_item()).flatten()
    }

    pub(super) fn properties(&self, state: &super::EditorGltfBrowserState) -> Option<feathrise_editor_animation_model::request::GlbTreeProperties> {
        let mut properties = self.file.index.properties_for(self.raw, !self.draft_builtin)?;
        if self.builtin.is_some() { properties.name = self.label(state, EditorLocale::Chinese).0; }
        Some(properties)
    }

    pub(super) fn label(&self, state: &super::EditorGltfBrowserState, locale: EditorLocale) -> (String, bevy::prelude::Color) {
        use content::presentation::{caption, localized};
        let row = self.file.index.get(self.raw).unwrap();
        let Some((id, part)) = &self.builtin else { return row.label(locale); };
        let title = match part {
            BuiltinPart::Object => {
                let name = state.builtin_placement(id).map(|placement| placement.editor.name.as_str()).filter(|name| !name.is_empty());
                caption(name.unwrap_or(id)).collect()
            }
            BuiltinPart::Mesh => localized(locale, "网格 (1 图元)", "Mesh (1 primitive)").into(),
            BuiltinPart::Primitive => localized(locale, "图元 0", "Primitive 0").into(),
        };
        (title, row.kind.color())
    }

    pub(super) fn next(&self) -> usize {
        if self.collapsed == Some(true) { self.file.index.subtree_end(self.raw).unwrap_or(self.raw + 1) } else { self.raw + 1 }
    }
    #[cfg(feature = "validation")]
    pub(crate) fn validation_row(&self, instance: Option<&str>) -> Option<(&content::Row, Option<bool>)> {
        if self.instance.as_deref() != instance { return None; }
        Some((self.file.index.get(self.raw)?, self.collapsed))
    }

    /// 放在主文件和引用实例下的同名材质不能互相借用路径，重绑后的旧行也不能继续写。
    pub(crate) fn material_path(&self, placement: Option<usize>, draft: &crate::authoring::EditorSceneDraft) -> Option<String> {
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

    pub(crate) fn source_mesh(&self) -> Option<&CachedGltfMesh> { self.file.binding(self.raw) }

    pub(in crate::ui) fn source_primitive(&self) -> Option<usize> {
        let row = self.file.index.get(self.raw)?;
        matches!(row.kind, Kind::Primitive { .. }).then_some(row.index)
    }

    /// 骨骼可能根本没有网格。保留文件行身份，不能把它注册为可改写的场景摆放或水面。
    pub(in crate::ui) fn source_joint(&self) -> Option<usize> {
        let row = self.file.index.get(self.raw)?;
        (self.instance.is_some() && row.kind == Kind::Joint && self.file.index.is_scene_zero_row(self.raw))
            .then_some(row.index)
    }

    /// 点击编辑动画时才沿现成父索引冻结这一条路径，提交前由动画文档复核。
    pub(in crate::ui) fn joint_animation_target(&self) -> Option<feathrise_editor_animation_model::request::SourceAnimationNode> {
        let index = self.source_joint()?;
        let tree = &self.file.index;
        let mut path = Vec::new();
        let mut cursor = Some(self.raw);
        while let Some(raw) = cursor {
            let row = tree.get(raw)?;
            if matches!(row.kind, Kind::Node | Kind::Joint) {
                path.push(tree.node_info(row.index)?.name.clone().unwrap_or_else(|| format!("节点 {}", row.index)));
            }
            cursor = tree.parent(raw);
        }
        path.reverse();
        let mesh_index = tree.node_info(index)?.mesh.and_then(|mesh| u32::try_from(mesh).ok());
        Some(feathrise_editor_animation_model::request::SourceAnimationNode { index, path, mesh_index })
    }

    pub(super) fn author_node(&self) -> Option<usize> {
        let row = self.file.index.get(self.raw)?;
        (self.instance.is_some() && row.kind == Kind::Node && self.source_mesh()?.node_index == Some(row.index)).then_some(row.index)
    }
    pub(crate) fn mesh_selection(&self, duplicate: bool) -> Option<EditorGltfMeshSelection> {
        let id = self.instance.as_ref()?;
        Some(self.file.binding(self.raw)?.selection(id, duplicate))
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

    /// 未命名网格仍可在当前实例中高亮。只认已采用目录的节点和网格，不授权持久引用或写回。
    pub(crate) fn visual_node(&self, mesh: &EditorGltfMeshSelection) -> Option<usize> {
        if mesh.valid || mesh.orphaned_water_binding || mesh.mesh_index.is_none()
            || !mesh.mesh_name.trim().is_empty() || self.duplicate_placement_ids.contains(&mesh.placement_id)
            || self.picked_file.as_ref().is_some_and(|row| row.instance.as_ref() != Some(&mesh.placement_id) || !row.current(self))
        { return None; }
        let node = mesh.node_index?;
        let current = self.mounted_file(self.placement_asset_paths.get(&mesh.placement_id)?)?.node_binding(node)?;
        (current.mesh_index == mesh.mesh_index && current.mesh_name == mesh.mesh_name
            && current.node_path == mesh.node_path).then_some(node)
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

    /// 文件后代保留所属摆放和网格供水绑定、属性及高亮使用。只有选中摆放本身才能改变其坐标。
    pub(crate) fn transform_placement_id(&self) -> Option<&str> {
        let id = self.selected_placement_id.as_deref()?;
        if let Some(row) = &self.picked_file {
            return (row.main_placement_id(self) == Some(id)).then_some(id);
        }
        (self.transform_source_node().is_none() && !self.selection.as_ref().is_some_and(|mesh| mesh.orphaned_water_binding))
            .then_some(id)
    }

    /// 视口直接命中沿用精确源节点。显式文件行还须是当前实例的 Node，网格、图元、骨骼仅共享绑定。
    pub(crate) fn transform_source_node(&self) -> Option<&EditorGltfMeshSelection> {
        let mesh = self.selection.as_ref()?;
        let node = mesh.node_index?;
        if mesh.orphaned_water_binding || self.selected_placement_id.as_ref() != Some(&mesh.placement_id) { return None; }
        if let Some(file) = &self.picked_file {
            if file.instance.as_ref() != Some(&mesh.placement_id) || !file.current(self)
                || file.author_node() != Some(node) { return None; }
        }
        Some(mesh)
    }
}
