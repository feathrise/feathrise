//! 将一份公共 GLB 内容目录挂入工程场景。摆放只增加实例身份和作者绑定，文件层级由 Index 决定。

use super::{CachedGltfMesh, EditorGltfMeshSelection, content::{self, Index, Kind}};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{Arc, atomic::AtomicBool}};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinPart { Object, Mesh, Primitive }

impl BuiltinPart {
    pub fn slot(self) -> usize { self as usize }
    pub fn from_kind(kind: Kind) -> Option<Self> {
        match kind {
            Kind::Node => Some(Self::Object),
            Kind::Mesh(1) => Some(Self::Mesh),
            Kind::Primitive { .. } => Some(Self::Primitive),
            _ => None,
        }
    }
}

/// 同一路径的多个摆放共享文件和源节点地址，用于节点变换和拖放事务。
pub struct MountedFile {
    pub path: PathBuf,
    pub index: Arc<Index>,
    pub meshes: Vec<CachedGltfMesh>,
    by_node: HashMap<usize, usize>,
    by_path: HashMap<Vec<String>, HashMap<String, usize>>,
}

impl CachedGltfMesh {
    pub fn selection(&self, id: &str, duplicate: bool) -> EditorGltfMeshSelection {
        EditorGltfMeshSelection {
            placement_id: id.to_owned(), node_path: self.node_path.clone(), mesh_name: self.mesh_name.clone(),
            mesh_index: self.mesh_index, node_index: self.node_index, valid: self.valid && !duplicate,
            empty_source_folder: self.empty_source_folder,
        }
    }
}

impl MountedFile {
    /// 复制与保存交接仅查后台目录中已核实的源节点，不在交互帧重读文件。
    pub fn source_node_mesh(&self, node: usize) -> Option<usize> {
        self.index.node_info(node)?.mesh
    }

    /// 已在后台的场景打开、源 GLB 草稿编辑直接使用同一份字节，不能再去磁盘取旧文件。
    pub fn from_bytes(path: &Path, bytes: &[u8]) -> Result<Arc<Self>, String> {
        let glb = bevy::gltf::gltf::binary::Glb::from_slice(bytes).map_err(|error| error.to_string())?;
        let index = Arc::new(content::decode(&glb.json, &AtomicBool::new(false))?);
        Ok(Self::new(path.to_owned(), index))
    }

    /// 直接读取当前网格结构，以便写时复制后立即暴露新的网格编号。
    pub fn from_structure(path: &Path, structure: &feathrise_editor_animation_model::data::GlbStructure, cancel: &AtomicBool)
        -> Result<Arc<Self>, String> {
        let index = content::from_json(structure.json(), None, cancel)?;
        Ok(Self::new(path.to_owned(), Arc::new(index)))
    }

    /// 主场景和 SDK 使用同一个默认场景，外部文件仍由 `from_bytes` 固定加载 Scene0。
    pub fn from_scene_bytes(path: &Path, bytes: &[u8]) -> Result<Arc<Self>, String> {
        let glb = bevy::gltf::gltf::binary::Glb::from_slice(bytes).map_err(|error| error.to_string())?;
        let mut index = content::decode(&glb.json, &AtomicBool::new(false))?;
        index.use_default_scene()?;
        Ok(Self::scene(path.to_owned(), Arc::new(index)))
    }

    pub fn new(path: PathBuf, index: Arc<Index>) -> Arc<Self> {
        let mut file = Self { path, index, meshes: Vec::new(), by_node: HashMap::new(), by_path: HashMap::new() };
        // 摆放运行时只实例化 Scene0。其他场景和未挂接资源仍可浏览，不能冒充这个实例的源网格。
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

/// 主场景按摆放 ID 和共享目录寻址。外部实例使用名称路径缓存。
    pub fn scene(path: PathBuf, index: Arc<Index>) -> Arc<Self> {
        Arc::new(Self { path, index, meshes: Vec::new(), by_node: HashMap::new(), by_path: HashMap::new() })
    }

    pub fn binding(&self, raw: usize) -> Option<&CachedGltfMesh> {
        if !self.index.is_scene_zero_row(raw) { return None; }
        let row = self.index.get(raw)?;
        let node = match row.kind {
            Kind::Node | Kind::Joint => row.index,
            Kind::Mesh(_) | Kind::Primitive { .. } => self.index.owner_node(raw)?,
            _ => return None,
        };
        self.node_binding(node)
    }

    pub fn node_binding(&self, index: usize) -> Option<&CachedGltfMesh> {
        self.meshes.get(*self.by_node.get(&index)?)
    }

    pub fn find_mesh(&self, path: &[String], name: &str) -> Option<&CachedGltfMesh> {
        self.meshes.get(*self.by_path.get(path)?.get(name)?)
    }
}

#[derive(Clone)]
pub struct FileRow {
    pub file: Arc<MountedFile>,
    /// None 是主 GLB，其余为本场景的具体摆放 ID；同源实例的选中、高亮、折叠互不串用。
    pub instance: Option<String>,
    pub raw: usize,
    pub collapsed: Option<bool>,
    /// 内置节点各层和作者摆放一起换代，不以 GLB 的网格编号、节点号或行号作身份。
    pub builtin: Option<(String, BuiltinPart)>,
    pub draft_builtin: bool,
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
    pub fn same_row(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.file, &other.file) && self.instance == other.instance && self.raw == other.raw
            && self.builtin == other.builtin
    }

    /// 隐藏的网格/图元保留属性选择，精简树只把高亮移到同一实例的所属节点。
    pub fn compact_selects_owner(&self, other: &Self) -> bool {
        self.raw != other.raw && self.instance == other.instance && Arc::ptr_eq(&self.file, &other.file)
            && self.builtin.as_ref().map(|(id, _)| id) == other.builtin.as_ref().map(|(id, _)| id)
            && self.file.index.view_target(self.raw, true) == Some(other.raw)
    }

    #[cfg(feature = "validation")]
    pub fn builtin_part(&self, id: &str) -> Option<&'static str> {
        let (owner, part) = self.builtin.as_ref()?;
        (owner == id).then_some(match part {
            BuiltinPart::Object => "object",
            BuiltinPart::Mesh => "mesh",
            BuiltinPart::Primitive => "primitive",
        })
    }

    pub fn content_item(&self) -> Option<feathrise_editor_animation_model::data::ContentItem> {
        (!self.draft_builtin).then(|| self.file.index.get(self.raw)?.content_item()).flatten()
    }

    pub fn next(&self) -> usize {
        if self.collapsed == Some(true) { self.file.index.subtree_end(self.raw).unwrap_or(self.raw + 1) } else { self.raw + 1 }
    }
    #[cfg(feature = "validation")]
    pub fn validation_row(&self, instance: Option<&str>) -> Option<(&content::Row, Option<bool>)> {
        if self.instance.as_deref() != instance { return None; }
        Some((self.file.index.get(self.raw)?, self.collapsed))
    }

    pub fn source_mesh(&self) -> Option<&CachedGltfMesh> { self.file.binding(self.raw) }

    pub fn source_primitive(&self) -> Option<usize> {
        let row = self.file.index.get(self.raw)?;
        matches!(row.kind, Kind::Primitive { .. }).then_some(row.index)
    }

    /// 骨骼可能根本没有网格。保留文件行身份，不能把它注册为可改写的场景摆放。
    pub fn source_joint(&self) -> Option<usize> {
        let row = self.file.index.get(self.raw)?;
        (self.instance.is_some() && row.kind == Kind::Joint && self.file.index.is_scene_zero_row(self.raw))
            .then_some(row.index)
    }

    /// 点击编辑动画时才沿现成父索引冻结这一条路径，提交前由动画文档复核。
    pub fn joint_animation_target(&self) -> Option<feathrise_editor_animation_model::request::SourceAnimationNode> {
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

    pub fn author_node(&self) -> Option<usize> {
        let row = self.file.index.get(self.raw)?;
        (self.instance.is_some() && row.kind == Kind::Node && self.source_mesh()?.node_index == Some(row.index)).then_some(row.index)
    }
    pub fn mesh_selection(&self, duplicate: bool) -> Option<EditorGltfMeshSelection> {
        let id = self.instance.as_ref()?;
        Some(self.file.binding(self.raw)?.selection(id, duplicate))
    }
}
