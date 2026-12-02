//! 将一份公共 GLB 内容目录挂入工程场景。摆放只增加实例身份和作者绑定，文件层级由 Index 决定。

use super::{CachedGltfMesh, EditorGltfMeshSelection, content::{self, Index, Kind}};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{Arc, atomic::AtomicBool}};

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
    /// 已在后台的场景打开、源 GLB 草稿编辑直接使用同一份字节，不能再去磁盘取旧文件。
    pub(crate) fn from_bytes(path: &Path, bytes: &[u8]) -> Result<Arc<Self>, String> {
        let glb = bevy::gltf::gltf::binary::Glb::from_slice(bytes).map_err(|error| error.to_string())?;
        let index = Arc::new(content::decode(&glb.json, &AtomicBool::new(false))?);
        Ok(Self::new(path.to_owned(), index))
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
                Kind::Node | Kind::Joint if file.index.node_info(row.index).is_some_and(|n| n.folder && n.mesh.is_none()) =>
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

    /// 场景视口跟随与行池高亮共用同一落点。普通源对象可编辑，骨骼上的网格只检查数据。
    pub(super) fn viewport_node_row(&self, node: usize) -> Option<usize> {
        let owner = self.index.node_row(node).filter(|&raw| self.index.is_scene_zero_row(raw))?;
        if self.index.get(owner)?.kind == Kind::Node { Some(owner) } else { self.index.scene_mesh_row(node) }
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
}

impl PartialEq for FileRow {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.file, &other.file) && self.instance == other.instance && self.raw == other.raw && self.collapsed == other.collapsed
    }
}
impl Eq for FileRow {}
impl std::fmt::Debug for FileRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("FileRow").field(&self.file.path).field(&self.instance).field(&self.raw).finish()
    }
}

impl FileRow {
    /// 主文件的原生行只有在当前版本中直接代表摆放时，才能把操作交给整个实例。
    pub(super) fn main_placement_id<'a>(&self, state: &'a super::EditorGltfBrowserState) -> Option<&'a str> {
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
        self.adopted(state).is_some_and(|file| Arc::ptr_eq(file, &self.file))
    }

    pub(super) fn reloaded(&self, state: &super::EditorGltfBrowserState, released_source_pick: bool) -> Option<Self> {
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
        Some(Self::at(file, self.instance.clone(), raw, state))
    }

    pub(super) fn at(file: &Arc<MountedFile>, instance: Option<String>, raw: usize, state: &super::EditorGltfBrowserState) -> Self {
        let preference = state.file_folds.get(&instance);
        let collapsed = match preference {
            Some((version, folds)) if version.as_ptr() == Arc::as_ptr(file) => file.index.branch(raw, Some(folds)),
            Some((_, folds)) if folds.expanded => file.index.has_children(raw).then_some(false),
            _ => file.index.branch(raw, None),
        };
        Self { file: file.clone(), instance, raw, collapsed }
    }

    pub(super) fn next(&self) -> usize {
        if self.collapsed == Some(true) { self.file.index.subtree_end(self.raw).unwrap_or(self.raw + 1) } else { self.raw + 1 }
    }
    pub(crate) fn source_mesh(&self) -> Option<&CachedGltfMesh> { self.file.binding(self.raw) }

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
    /// 单击或显式聚焦同一文件行时，保留所属实例和精确资源身份。
    pub(crate) fn select_file_row(&mut self, row: &FileRow, mesh: Option<EditorGltfMeshSelection>) {
        self.selected_placement_id = row.instance.as_deref().or_else(|| self.main_file.as_ref()?.owner(row.raw)).map(str::to_owned);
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
