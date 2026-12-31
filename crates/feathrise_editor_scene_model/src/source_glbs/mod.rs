//! 保存场景所引用 GLB 的源文件草稿；跨文件编辑沿用场景的单个写盘事务。

use crate::tree::{main_file::MainFile, mounted::MountedFile};
use bevy::prelude::{Mat4, Transform, Vec3};
use bevy::tasks::{AsyncComputeTaskPool, TaskPool};
use feathrise_editor_animation_model::data::{
    AnimationDocument, GlbExternalSnapshot, GlbParent, GlbStructure,
};
use feathrise_scene_content::ScenePlacementAssetTarget;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, atomic::{AtomicBool, AtomicU64, Ordering}},
};

mod geometry;
pub mod instance;
pub mod inspector;
pub mod deletion;
mod mesh_properties;
pub mod surface;
mod publication;
pub use publication::*;
pub use geometry::{SourcePrimitivePositionEdit, SourcePrimitiveTopologyEdit, apply_positions, apply_topology};
pub use mesh_properties::{SourceMeshHeight, SourceMeshProperties};

/// 来源版本相对磁盘基线的几何变化；非节点几何操作必须先重新加载完整根。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceGlbGeometryProjection {
    Geometry { changed_nodes: Arc<BTreeSet<usize>> },
    NeedsReload,
}

impl Default for SourceGlbGeometryProjection {
    fn default() -> Self { Self::Geometry { changed_nodes: Arc::default() } }
}

impl SourceGlbGeometryProjection {
    fn after_edit(&self, node: Option<usize>) -> Self {
        match (self, node) {
            (Self::Geometry { changed_nodes }, Some(node)) => {
                let mut changed_nodes = changed_nodes.clone();
                Arc::make_mut(&mut changed_nodes).insert(node);
                Self::Geometry { changed_nodes }
            }
            _ => Self::NeedsReload,
        }
    }
}

#[derive(Clone)]
pub struct OriginalGlb {
    // 每份来源只冻结一次磁盘原版，后续草稿及撤销历史共享，避免 I/O 池重复计算整文件摘要。
    pub bytes: Arc<Vec<u8>>,
    pub canonical: PathBuf,
}

pub struct MainFileCleanup {
    pub before: Arc<MainFile>,
    pub after: Arc<MainFile>,
    pub count: usize,
}

/// 【功能设计】每个草稿版本只持有一份不可变文档。几何、UV、材质和投影直接读取它；
/// 只有保存、完整表面装载和文件交接才按需取得同一份经过核验的 GLB 字节。
struct SourceData {
    document: Arc<AnimationDocument>,
    // 作者配方转换后以已核验的新结构为准；磁盘原件仅用于冲突和撤销保护。
    baseline: Option<Arc<GlbStructure>>,
    encoded: OnceLock<Result<Arc<Vec<u8>>, String>>,
}

impl SourceData {
    fn file(document: AnimationDocument, bytes: Arc<Vec<u8>>, baseline: Option<Arc<GlbStructure>>) -> Arc<Self> {
        Arc::new(Self { document: Arc::new(document), baseline, encoded: OnceLock::from(Ok(bytes)) })
    }

    /// 只能在后台请求。文档编码会复用已重建的文件，或对照上次通过 SDK 核验的基线检查延迟几何。
    fn encoded_bytes(&self, external: &GlbExternalSnapshot) -> Result<Arc<Vec<u8>>, String> {
        self.encoded.get_or_init(|| {
            let bytes = self.document.encode()?;
            external.open_document(bytes.clone())?;
            Ok(Arc::new(bytes))
        }).clone()
    }
}

#[derive(Clone)]
pub struct SourceGlbVersion {
    cleanup: Option<Arc<MainFileCleanup>>,
    // 主场景按对象记录清理前后的材质引用，写时复制和后续编辑仍沿用同一份校验依据。
    pub material_changes: Arc<BTreeMap<String, (ScenePlacementAssetTarget, ScenePlacementAssetTarget)>>,
    pub surface: Option<Arc<surface::SurfaceState>>,
    /// 外链表面可能拆分材质图元。记录最近一次完整表面，后续纯几何仍在它之上增量显示。
    pub mounted_surface: Option<Arc<surface::MountedSurface>>,
    pub original_hash: String,
    // 文件版本使用内容摘要。内存中的几何和表面共用唯一票据，不以编码结果辨认手势。
    pub content_hash: String,
    data: Arc<SourceData>,
    original: OriginalGlb,
    pub file: Arc<crate::tree::mounted::MountedFile>,
    pub geometry_projection: SourceGlbGeometryProjection,
    // 外链与 GLB 字节构成同一作者版本，撤销与后续草稿共享冻结的数据和磁盘身份。
    external: GlbExternalSnapshot,
    // 随实际草稿缓存显示副本需求，普通内嵌 GLB 不因手势而重复解析。
    preview_requires_rewrite: bool,
    // None 表示几何或父级已烘焙，保存前沿用上一套一致的视口模型。
    original_node_poses: Arc<BTreeMap<usize, Option<Transform>>>,
    // 主场景和外链只记录写时复制前的 mesh，目标编号由同一版本的文件目录核实。
    original_scene_meshes: Arc<BTreeMap<usize, u32>>,
}

impl SourceGlbVersion {
    pub fn mesh_document(&self) -> Arc<AnimationDocument> {
        self.data.document.clone()
    }

    /// 后台读取最新作者几何，无须为下一次移动、画布核对或撤销生成文件。
    pub fn structure(&self) -> Result<Arc<GlbStructure>, String> {
        self.data.document.structure_snapshot()
    }

    pub fn encoded_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        self.data.encoded_bytes(&self.external)
    }

    pub fn same_revision(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }

    #[cfg(any(test, feature = "validation", feature = "test-support"))]
    pub fn has_deferred_geometry(&self) -> bool {
        self.data.encoded.get().is_none()
    }

    /// 只有实际改变了节点绑定的本地事务才能证明写时复制。同一文件的后续编辑保留首次编号。
    fn original_meshes_after(previous: Option<&Self>, node: Option<&SourceNodeAddress>, file: &MountedFile)
        -> Arc<BTreeMap<usize, u32>> {
        let mut originals = previous.map(|v| v.original_scene_meshes.clone()).unwrap_or_default();
        if let Some(node) = node && let Some(mesh) = node.mesh
            && file.source_node_mesh(node.index).is_some_and(|next| next != mesh as usize)
            && !originals.contains_key(&node.index) {
            Arc::make_mut(&mut originals).insert(node.index, mesh);
        }
        originals
    }

    /// 允许同一文件草稿内的复制和反向撤销。回到磁盘版本时也要核对原始 GLB 及外链摘要。
    pub fn copied_mesh_from(&self, previous: Option<&Self>, previous_hash: Option<&str>,
        node: usize, before: u32, after: u32) -> bool {
        self.original_scene_meshes.get(&node) == Some(&before)
            && self.file.source_node_mesh(node) == Some(after as usize)
            && match previous {
                Some(old) => Arc::ptr_eq(&old.original.bytes, &self.original.bytes)
                    && old.file.source_node_mesh(node) == Some(before as usize),
                None => previous_hash.is_none_or(|hash| hash == source_content_hash(&self.original_hash, &self.external)),
            }
    }

    /// 工程 3D 只读取本次已确认的文档和冻结外链，不能到磁盘取另一版缓冲或贴图。
    pub fn preview_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        self.preview_asset(self.encoded_bytes()?)
    }

    /// 工程内存快照必须从编辑开始时冻结的原件合并摆放，不能再读一次磁盘。
    pub fn original_bytes(&self) -> &[u8] { &self.original.bytes }

    /// 只借用当前版本的原件及外链，文件事务在提交前同时核验两者。
    pub fn originals(&self) -> (&OriginalGlb, &GlbExternalSnapshot) { (&self.original, &self.external) }
    pub fn baseline(&self) -> Option<Arc<GlbStructure>> { self.data.baseline.clone() }

    pub fn frozen(&self) -> FrozenSource {
        FrozenSource {
            data: Some(self.data.clone()), content_hash: self.content_hash.clone(),
            original_hash: self.original_hash.clone(), external: self.external.clone(), original: self.original.clone(),
        }
    }

    /// 直接网格构建器和投影证明必须以同一表面版本为起点，后续移动单独从内存几何投影。
    pub fn surface_preview_bytes(&self) -> Result<Vec<u8>, String> {
        let displayed = self.mounted_surface.as_deref()
            .or_else(|| self.surface.as_ref().map(|s| &s.displayed)).ok_or("场景表面草稿已变化")?;
        self.preview_asset(displayed.data.encoded_bytes(&self.external)?).map(Arc::unwrap_or_clone)
    }

    fn preview_asset(&self, bytes: Arc<Vec<u8>>) -> Result<Arc<Vec<u8>>, String> {
        if !self.preview_requires_rewrite { return Ok(bytes); }
        self.external.preview_bytes(&bytes).map(Arc::new)
    }

    /// 未保存的原生场景根从最近一次表面事务读取完整图元；几何手势仍在该实物基础上投影。
    pub fn displayed_surface(&self, node: usize) -> Option<(Arc<AnimationDocument>, String)> {
        let displayed = self.mounted_surface.as_deref().or_else(|| {
            let surface = self.surface.as_ref()?;
            surface.nodes.values().any(|&value| value == node).then_some(&surface.displayed)
        })?;
        Some((displayed.data.document.clone(), displayed.hash.clone()))
    }

    pub fn original_node_pose(&self, index: usize) -> Option<Transform> {
        self.original_node_poses.get(&index).copied().flatten()
    }

    pub fn geometry_waits_for_save(&self, index: usize) -> bool {
        self.original_node_poses.get(&index) == Some(&None)
    }
}

/// 场景切换、撤销与保存只共享完整版本，编码和任何文件访问均在后台完成。
#[derive(Clone)]
struct SceneSource {
    path: String,
    hash: String,
    external: GlbExternalSnapshot,
    placements: Option<MainPlacementBasis>,
    // 保存可早于首笔模型加载完成。只留下这次确实落盘的表面身份，不保留历史和网格数据。
    saved_surface: Option<std::sync::Weak<surface::SurfaceState>>,
}

/// 模型标签独立保存后，仍须用场景上次采用的摆放和文件夹判断本地修改。只保留摘要及共享目录。
#[derive(Clone)]
pub struct MainPlacementBasis {
    records: String,
    folders: Arc<super::placement_folders::PlacementFolders>,
    /// 旧场景仍有动画目标不在任一场景内。只用于预告保存修复，不计入本地摆放修改。
    pub needs_binding_repair: bool,
}

impl MainPlacementBasis {
    pub fn capture(placements: &feathrise_scene_content::ScenePlacementsAsset,
        folders: &Arc<super::placement_folders::PlacementFolders>) -> Result<Self, String> {
        let records = feathrise_scene_content::authoring_io::content_hash(placements)?;
        Ok(Self { records, folders: folders.clone(), needs_binding_repair: false })
    }

    pub fn matches(&self, other: &Self) -> bool {
        self.records == other.records && (Arc::ptr_eq(&self.folders, &other.folders) || self.folders == other.folders)
    }
}

#[derive(Clone, Default)]
pub struct SourceGlbEdits(Arc<BTreeMap<String, SourceGlbVersion>>, Option<Arc<SceneSource>>);

/// 快照既要识别草稿替换也要识别保存后的基线换代，但不能为验身长期占用来源数据。
#[derive(Clone, Debug)]
pub struct SourceGlbIdentity {
    versions: std::sync::Weak<BTreeMap<String, SourceGlbVersion>>,
    baseline: Option<std::sync::Weak<SceneSource>>,
}

impl PartialEq for SourceGlbIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.versions.ptr_eq(&other.versions) && match (&self.baseline, &other.baseline) {
            (Some(a), Some(b)) => a.ptr_eq(b),
            (None, None) => true,
            _ => false,
        }
    }
}

/// 【功能设计】手势显示和作者历史共用同一份不可变结果；确认前仍须重新核对磁盘及外链。
#[derive(Clone)]
pub struct PreparedSceneMeshEdit {
    pub revision: u64,
    pub before: SourceGlbEdits,
    pub after: SourceGlbEdits,
    pub source: SourceGlbTarget,
    pub bytes: usize,
}

impl SourceGlbEdits {
    /// 名称事务不提交任何网格草稿，保留外链、摆放基线和其他来源的未保存修改。
    pub fn accept_scene_rename(&mut self, path: &str, previous: &str, next: &str) {
        if let Some(scene) = self.1.as_mut().filter(|s| s.path == path && s.hash == previous) {
            Arc::make_mut(scene).hash = next.to_owned();
        }
    }

    /// 主场景沿用打开时冻结的摘要和外链，普通引用由来源文件事务独立捕获。
    pub fn scene_baseline(&self, path: &str) -> Option<(&str, &GlbExternalSnapshot)> {
        self.scene(path).map(|scene| (scene.hash.as_str(), &scene.external))
    }

    pub fn cleanup_since(&self, previous: &Self) -> Option<&MainFileCleanup> {
        let path = &self.1.as_ref()?.path;
        self.differs_at(previous, path).then_some(())?;
        self.version(path)?.cleanup.as_deref()
    }

    /// 主场景只认领打开时冻结的文件版本，其他场景的受管 GLB 仍不能作为普通来源写入。
    pub fn for_scene(path: String, hash: String, external: GlbExternalSnapshot) -> Self {
        Self(Arc::default(), Some(Arc::new(SceneSource { path, hash, external, placements: None, saved_surface: None })))
    }

    pub fn with_placement_basis(mut self, placements: MainPlacementBasis) -> Self {
        Arc::make_mut(self.1.as_mut().expect("主场景来源")).placements = Some(placements);
        self
    }

    pub fn placement_basis(&self, path: &str) -> Option<&MainPlacementBasis> {
        self.scene(path)?.placements.as_ref()
    }

    fn scene(&self, path: &str) -> Option<&SceneSource> {
        self.1.as_deref().filter(|scene| scene.path == path)
    }

    /// 保存成功只替换主文件版本，外链仍沿用打开时和保存事务核对过的同一快照。
    pub fn rebase_scene(&self, path: &str, hash: &str, placements: Option<MainPlacementBasis>) -> Self {
        self.scene(path).map_or_else(Self::default, |scene| Self(Arc::default(), Some(Arc::new(SceneSource {
            path: scene.path.clone(), hash: hash.to_owned(), external: scene.external.clone(),
            placements: placements.or_else(|| scene.placements.clone()),
            saved_surface: self.version(path).and_then(|version| version.surface.as_ref()
                .filter(|s| Arc::ptr_eq(&s.displayed.data, &version.data)).map(Arc::downgrade)),
        }))))
    }

    /// 当前草稿优先。只有保存清空本次草稿后，正在构建的同一表面才能接续到新基线。
    pub fn matches_preview_surface(&self, path: &str, expected: &std::sync::Weak<surface::SurfaceState>) -> bool {
        let Some(scene) = self.scene(path) else { return false; };
        match self.version(path) {
            Some(version) => version.surface.as_ref().is_some_and(|s| expected.ptr_eq(&Arc::downgrade(s))),
            None => scene.saved_surface.as_ref().is_some_and(|saved| expected.ptr_eq(saved)),
        }
    }

    pub fn scene_version(&self, path: &str) -> Option<&SourceGlbVersion> {
        self.scene(path).and_then(|_| self.version(path))
    }

    /// 读取打开时已计算的固定摘要，交互帧不访问磁盘或扫描外链。
    pub fn scene_content_hash(&self, path: &str) -> Option<String> {
        self.scene(path).map(|scene| source_content_hash(&scene.hash, &scene.external))
    }

    pub fn verify_scene(&self, path: &str, hash: Option<&str>) -> Result<(), String> {
        if let Some(scene) = &self.1 && (scene.path != path || Some(scene.hash.as_str()) != hash) {
            return Err("主场景 GLB 草稿的文件身份或基线已变化".into());
        }
        Ok(())
    }

    pub fn identity(&self) -> SourceGlbIdentity {
        SourceGlbIdentity { versions: Arc::downgrade(&self.0), baseline: self.1.as_ref().map(Arc::downgrade) }
    }

    pub fn is_empty(&self) -> bool { self.0.is_empty() }

    pub fn paths(&self) -> impl Iterator<Item = &String> { self.0.keys() }

    pub fn versions(&self) -> impl Iterator<Item = (&String, &SourceGlbVersion)> { self.0.iter() }

    #[cfg(any(test, feature = "test-support"))]
    pub fn stage_for_test(&mut self, path: String, version: SourceGlbVersion) {
        Arc::make_mut(&mut self.0).insert(path, version);
    }

    /// 场景预览分帧同步时按路径续查，不能每帧从第一项重新遍历。
    pub fn next_path(&self, after: Option<&String>) -> Option<&String> {
        use std::ops::Bound::{Excluded, Unbounded};
        self.0.range::<String, _>((after.map_or(Unbounded, Excluded), Unbounded)).next().map(|(path, _)| path)
    }

    pub fn verify_current(&self, other: &Self) -> Result<(), String> {
        if Arc::ptr_eq(&self.0, &other.0) {
            return Ok(());
        }
        Err("源 GLB 草稿已变化".into())
    }

    pub fn version(&self, path: &str) -> Option<&SourceGlbVersion> {
        self.0.get(path)
    }

    pub fn differs_at(&self, other: &Self, path: &str) -> bool {
        match (self.version(path), other.version(path)) {
            (Some(a), Some(b)) => !a.same_revision(b),
            (None, None) => false,
            _ => true,
        }
    }

    pub fn same_working_copy(&self, other: &Self) -> bool {
        self.identity() == other.identity()
    }

    /// 外部编辑交接只处理目标；其他来源继续共享原作者版本及历史。
    pub fn only_path(&self, path: &str) -> Option<Self> {
        let version = self.version(path)?.clone();
        Some(Self(Arc::new(BTreeMap::from([(path.to_owned(), version)])), self.1.clone()))
    }

    pub fn resolve_path(&self, path: &str, baseline: Option<&Self>) -> Self {
        let mut next = self.clone();
        if next.0.contains_key(path) {
            Arc::make_mut(&mut next.0).remove(path);
        } else if cfg!(windows) {
            // 从文件窗口返回时大小写、分隔符可与旧历史不同。重建历史在后台执行。
            use feathrise_editor_project_browser_model::file_operations::path_key;
            let wanted = path_key(Path::new(path));
            if let Some(alias) = self.paths().find(|p| path_key(Path::new(p)) == wanted) {
                Arc::make_mut(&mut next.0).remove(alias);
            }
        }
        if let Some(baseline) = baseline { next.1.clone_from(&baseline.1); }
        next
    }

    pub fn same_staged_versions(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.len() == other.0.len()
            && self.0.iter().zip(other.0.iter()).all(|((a_path, a), (b_path, b))|
                a_path == b_path && a.same_revision(b))
    }
}

/// 只验证相对路径与资源类型。是否属于主场景、是否经链接跳转由文件任务核对。
pub fn source_asset_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let path = feathrise_editor_assets::files::safe_asset_path(root, relative)?;
    if !feathrise_editor_animation_model::media::is_glb(relative) {
        return Err("场景树源编辑需要项目内的 GLB 文件".into());
    }
    Ok(path)
}

/// 外部节点沿用已有路径；主场景复用文件目录的父索引，避免深层节点重复保存整条路径。
#[derive(Clone)]
pub enum SourceNodePath {
    Segments(Arc<[String]>),
    Indexed { index: Arc<crate::tree::content::Index>, raw: usize, identity: Arc<()> },
}

impl From<Vec<String>> for SourceNodePath {
    fn from(path: Vec<String>) -> Self { Self::Segments(path.into()) }
}

impl PartialEq for SourceNodePath {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Segments(a), Self::Segments(b)) => a == b,
            (Self::Indexed { identity: a, .. }, Self::Indexed { identity: b, .. }) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}
impl Eq for SourceNodePath {}

impl std::fmt::Debug for SourceNodePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Segments(path) => f.debug_tuple("Segments").field(path).finish(),
            Self::Indexed { raw, .. } => f.debug_struct("Indexed").field("raw", raw).finish_non_exhaustive(),
        }
    }
}

impl SourceNodePath {
    /// 只在后台来源读取/事务中比较原始路径；不会在交互帧遍历深层父链。
    pub fn matches_path(&self, path: &[String]) -> bool {
        match self {
            Self::Segments(source) => source.as_ref() == path,
            Self::Indexed { index, raw, .. } => index.node_path_matches(*raw, path),
        }
    }
}

#[derive(Clone)]
pub struct SourceNodeAddress {
    pub scene: usize,
    pub index: usize,
    pub path: SourceNodePath,
    pub mesh: Option<u32>,
}

impl SourceNodeAddress {
    fn resolve(&self, document: &GlbStructure) -> Result<usize, String> {
        let node = document.node(self.index)?;
        if !self.path.matches_path(&document.node_path_in_scene(self.scene, self.index)?)
            || self
                .mesh
                .is_some_and(|mesh| node.mesh != Some(mesh as usize))
        {
            return Err("源 GLB 节点已变化，请重新选择".into());
        }
        Ok(self.index)
    }
}

#[derive(Clone)]
pub struct SourceGlbTarget {
    pub path: String,
    pub node: Option<SourceNodeAddress>,
    pub world: Mat4,
}

impl SourceGlbTarget {
    /// 来源票据既包含文件，也包含节点地址和所属实例坐标，不能只按同名文件匹配。
    pub fn same_address(&self, other: &Self) -> bool {
        self.path == other.path && self.world == other.world && match (&self.node, &other.node) {
            (Some(a), Some(b)) => a.scene == b.scene && a.index == b.index && a.path == b.path && a.mesh == b.mesh,
            (None, None) => true,
            _ => false,
        }
    }

    /// 已确认候选冻结了完整源文件并会再次核对磁盘；主场景目录单独重建不应丢失草稿。
    /// 仅目录令牌可换代，源文件、场景、节点、网格和实例姿态仍必须保持一致。
    pub fn same_confirmed_address(&self, other: &Self) -> bool {
        self.same_confirmed_location(other) && match (&self.node, &other.node) {
            (Some(a), Some(b)) => a.mesh == b.mesh,
            (None, None) => true,
            _ => false,
        }
    }

    /// 节点身份与网格编号分开核验，供主场景保存回执认领已证明的写时复制。
    pub fn same_confirmed_location(&self, other: &Self) -> bool {
        self.path == other.path && self.world == other.world && match (&self.node, &other.node) {
            (Some(a), Some(b)) => a.scene == b.scene && a.index == b.index
                && (a.path == b.path || matches!((&a.path, &b.path),
                    (SourceNodePath::Indexed { .. }, SourceNodePath::Indexed { .. }))),
            (None, None) => true,
            _ => false,
        }
    }

    pub fn for_version(&self, document: &GlbStructure, edits: &SourceGlbEdits) -> Result<Self, String> {
        let mut target = self.clone();
        if let (Some(address), Some(version)) = (target.node.as_mut(), edits.version(&self.path))
            && let Some(mesh) = address.mesh
            && version.original_scene_meshes.get(&address.index) == Some(&mesh)
        {
            address.mesh = document.node(address.index)?.mesh
                .map(|mesh| u32::try_from(mesh).map_err(|_| "源 GLB 网格索引过大"))
                .transpose()?;
        }
        Ok(target)
    }

    pub fn parent(&self, document: &GlbStructure) -> Result<GlbParent, String> {
        if let Some(node) = &self.node {
            return Ok(GlbParent::Node(node.resolve(document)?));
        }
        // 场景中的完整 GLB 摆放使用 Scene0，和文件预览的默认选择分别处理。
        document.children(GlbParent::Scene(0))?;
        Ok(GlbParent::Scene(0))
    }

    pub fn node(&self, document: &GlbStructure) -> Result<usize, String> {
        self.node
            .as_ref()
            .ok_or("请选中 GLB 内的节点")?
            .resolve(document)
    }
}

/// 手势票据同时覆盖来源版本、主文件与相对外链，不以编码结果作为版本号。
pub struct FrozenSource {
    // 原件只冻结字节，读取文件接口不为此解析一份编辑文档。
    data: Option<Arc<SourceData>>,
    content_hash: String,
    original_hash: String,
    external: GlbExternalSnapshot,
    original: OriginalGlb,
}

impl FrozenSource {
    /// 该字节对只用于构建候选，正式采用前仍要核对原路径、正文和外链。
    pub fn from_file(original: OriginalGlb, file_hash: String, external: GlbExternalSnapshot) -> Self {
        let content_hash = source_content_hash(&file_hash, &external);
        Self { data: None, content_hash, original_hash: file_hash, external, original }
    }

    pub fn original(&self) -> &OriginalGlb { &self.original }
    pub fn has_deferred_geometry(&self) -> bool {
        self.data.as_ref().is_some_and(|v| v.document.has_deferred_geometry())
    }
    pub fn external(&self) -> &GlbExternalSnapshot { &self.external }
    pub fn hash(&self) -> &str { &self.content_hash }
    pub fn same_version(&self, expected: &SourceGlbVersion) -> bool {
        self.data.as_ref().is_some_and(|data| Arc::ptr_eq(data, &expected.data))
    }

    pub fn document(&self) -> Result<Arc<AnimationDocument>, String> {
        match &self.data {
            Some(data) => Ok(data.document.clone()),
            None => self.external.open_document(self.original.bytes.as_ref().clone()).map(Arc::new),
        }
    }

    pub fn structure(&self) -> Result<Arc<GlbStructure>, String> {
        self.document()?.structure_snapshot()
    }

    pub fn file_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        match &self.data {
            Some(data) => data.encoded_bytes(&self.external),
            None => Ok(self.original.bytes.clone()),
        }
    }

    pub async fn encoded_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        let Some(data) = self.data.clone() else { return Ok(self.original.bytes.clone()); };
        if let Some(bytes) = data.encoded.get() { return bytes.clone(); }
        let external = self.external.clone();
        AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move { data.encoded_bytes(&external) }).await
    }
}

pub fn source_content_hash(file_hash: &str, external: &GlbExternalSnapshot) -> String {
    if external.is_empty() { file_hash.to_owned() }
    else { format!("{file_hash}:{}", external.version_digest()) }
}

/// 文件和场景来源共用同一套冻结几何，静置形态逐目标合并，避免完整保留全部形态副本。
pub use feathrise_editor_mesh_model::source::{read_native_mesh_geometry, verify_native_mesh_partition};

pub use feathrise_editor_mesh_model::check_cancel as check_edit_cancel;

pub fn read_editable_geometry(document: &GlbStructure, node: usize, cancel: &AtomicBool)
    -> Result<(usize, Vec<(Vec<Vec3>, Vec<u32>)>, Vec<Option<Vec<Vec3>>>, Arc<feathrise_editor_animation_model::data::MeshEditingData>), String> {
    let (mesh, primitives, offsets) = read_native_mesh_geometry(document, node, cancel)?;
    let editing = document.mesh_editing_data(mesh, &primitives, cancel)?;
    Ok((mesh, primitives, offsets, Arc::new(editing)))
}

/// 点边面、预览和历史持有相同的变更。场景与独立文件都在当前完整文档上应用一次。
#[derive(Clone)]
pub enum NativeChange {
    Positions(Arc<[SourcePrimitivePositionEdit]>),
    Topology(Arc<[SourcePrimitiveTopologyEdit]>),
}

impl NativeChange {
    pub fn edit_document(&self, document: &AnimationDocument, node: usize, mesh: usize,
        cancel: &AtomicBool) -> Result<Option<Arc<AnimationDocument>>, String> {
        check_edit_cancel(cancel)?;
        let next = document.edit_mesh_structure_if_changed(node, |structure| {
            verify_native_mesh_partition(structure, node, cancel)?;
            match self {
                Self::Positions(edits) => apply_positions(structure, node, mesh, edits, cancel),
                Self::Topology(edits) => apply_topology(structure, node, mesh, edits, cancel),
            }
        })?;
        check_edit_cancel(cancel)?;
        Ok(next.map(Arc::new))
    }
}

pub enum SourceGlbOperation {
    CleanLoosePlacements(Arc<MainFile>),
    CleanUnusedMaterials(Option<Arc<MainFile>>),
    Rename { name: String, expected_hash: Option<String> },
    Folder(String),
    DeleteFolder,
    Move(SourceGlbTarget),
    AddPrimitive { shape: ScenePlacementAssetTarget, world_center: Option<Vec3> },
    ApplyTransform { expected_hash: String, remaining: Transform },
    /// 确认只采用已显示的不可变文档，重新核对基线，不再执行几何操作。
    PreparedMesh(PreparedSceneMeshEdit),
    NodeEdit {
        expected_hash: String,
        pose: Option<Transform>,
        properties: Option<SourceMeshProperties>,
    },
}

/// GLB 会为硬边或相邻三角重复存储同一顶点。回归走与编辑器相同的几何点语义，不能只挪一个面角。
#[cfg(any(test, feature = "test-support"))]
pub fn move_test_corner(positions: &[Vec3], indices: &[u32], delta: Vec3) -> SourcePrimitivePositionEdit {
    let mut moved = positions.to_vec();
    let mut affected = Vec::new();
    for (index, point) in moved.iter_mut().enumerate() {
        if *point == positions[0] {
            *point += delta;
            affected.push(index as u32);
        }
    }
    SourcePrimitivePositionEdit {
        primitive: 0, expected_positions: positions.into(), expected_indices: indices.into(), positions: moved.into(),
        local_linear: bevy::prelude::Mat3::IDENTITY, affected: affected.into(), mirrored: Default::default(), weighted: Default::default(),
    }
}

#[cfg(test)]
mod mesh_source_tests {
    use super::*;
    #[test]
    fn geometry_projection_tracks_versioned_nodes_and_requires_reload_for_other_changes() {
        let baseline = SourceGlbGeometryProjection::default();
        let first = baseline.after_edit(Some(2));
        let second = first.after_edit(Some(5));
        assert_eq!(baseline, SourceGlbGeometryProjection::Geometry { changed_nodes: Arc::default() });
        assert_eq!(first, SourceGlbGeometryProjection::Geometry { changed_nodes: Arc::new(BTreeSet::from([2])) });
        assert_eq!(second, SourceGlbGeometryProjection::Geometry { changed_nodes: Arc::new(BTreeSet::from([2, 5])) });
        assert_eq!(second.after_edit(None).after_edit(Some(7)), SourceGlbGeometryProjection::NeedsReload);
    }
}
