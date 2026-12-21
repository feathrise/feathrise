//! 保存场景所引用 GLB 的源文件草稿；跨文件编辑沿用场景的单个写盘事务。

use crate::tree::{main_file::MainFile, mounted::MountedFile};
use bevy::prelude::{Mat4, Transform, Vec3};
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, TaskPool};
use feathrise_editor_animation_model::data::{
    AnimationDocument, GlbExternalSnapshot, GlbParent, GlbStructure, file_matches_bytes, verify_scene_mesh_edit,
};
use feathrise_scene_content::ScenePlacementAssetTarget;
use feathrise_scene_content::authoring_io::{bytes_hash, file_hash};
use feathrise_scene_content::authoring_transaction::PreparedWrite;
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
pub mod primitive;
pub mod surface;
pub mod scene_native_merge;
mod publication;
pub use publication::*;
pub use geometry::{SourcePrimitivePositionEdit, SourcePrimitiveTopologyEdit, apply_positions, apply_topology};
pub use mesh_properties::{SourceMeshHeight, SourceMeshProperties};
pub use primitive::add as append_primitive;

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
struct OriginalGlb {
    // 每份来源只冻结一次磁盘原版，后续草稿及撤销历史共享，避免 I/O 池重复计算整文件摘要。
    bytes: Arc<Vec<u8>>,
    canonical: PathBuf,
}

pub struct MainFileCleanup {
    pub before: Arc<MainFile>,
    pub after: Arc<MainFile>,
    pub count: usize,
}

/// 【功能设计】每个草稿版本只持有一份不可变文档。几何、UV、材质和投影直接读取它；
/// 只有保存、完整表面装载和文件交接才按需取得同一份经过核验的 GLB 字节。
pub(super) struct SourceData {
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
    pub(super) data: Arc<SourceData>,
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
    pub fn original_placements(&self, path: &str) -> Result<feathrise_scene_content::ScenePlacementsAsset, String> {
        feathrise_scene_content::read_scene_placements(&self.original.bytes, path)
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
}

impl MainPlacementBasis {
    pub fn capture(placements: &feathrise_scene_content::ScenePlacementsAsset,
        folders: &Arc<super::placement_folders::PlacementFolders>) -> Result<Self, String> {
        let records = feathrise_scene_content::authoring_io::content_hash(placements)?;
        Ok(Self { records, folders: folders.clone() })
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
    /// 只在后台复核候选冻结的原文件和外链，不重新编码。
    pub async fn verify_mesh_version(&self, root: &Path, path: &str) -> Result<(), String> {
        let expected = self.version(path).ok_or("场景网格候选缺少来源版本")?;
        let actual = freeze_source_with_original(root, self, path).await?;
        if actual.data.as_ref().is_none_or(|data| !Arc::ptr_eq(data, &expected.data)) {
            return Err("场景网格候选的来源版本已变化".into());
        }
        Ok(())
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

    /// 仅在主场景实际写入时核对外链，其他独立文档保存不受无关外链变化影响。
    pub fn check_scene_external(&self, path: &str) -> Result<(), String> {
        self.scene(path).map_or(Ok(()), |scene| scene.external.check_disk())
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
        if next.0.contains_key(path) { Arc::make_mut(&mut next.0).remove(path); }
        if let Some(baseline) = baseline { next.1.clone_from(&baseline.1); }
        next
    }

    pub fn same_staged_versions(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.len() == other.0.len()
            && self.0.iter().zip(other.0.iter()).all(|((a_path, a), (b_path, b))|
                a_path == b_path && a.same_revision(b))
    }
}

pub struct SourceGlbSave<'a> {
    pub paths: Vec<String>,
    pub writes: Vec<PreparedWrite<'a>>,
    originals: BTreeMap<PathBuf, (&'a OriginalGlb, &'a GlbExternalSnapshot)>,
}

impl<'a> SourceGlbSave<'a> {
    pub fn prepare(root: &Path, edits: &'a SourceGlbEdits) -> Result<Self, String> {
        let mut batch = Self {
            paths: Vec::new(),
            writes: Vec::new(),
            originals: BTreeMap::new(),
        };
        for (relative, version) in edits.0.iter() {
            let path = source_path_for_edits(root, relative, edits)?;
            verify_frozen_source(&path, &version.original)?;
            version.external.check_disk()?;
            batch
                .originals
                .insert(path.clone(), (&version.original, &version.external));
            batch.paths.push(relative.clone());
            // 主场景候选由摆放、动画和文件夹共同合并后只写入一次。
            if edits.scene(relative).is_none() {
                batch.writes.push(PreparedWrite::shared(path, version.encoded_bytes()?));
            }
        }
        Ok(batch)
    }

    pub fn check_source(&self, path: &Path) -> Result<(), String> {
        self.originals
            .get(path)
            .map_or(Ok(()), |(original, external)| {
                verify_frozen_source(path, original)?;
                external.check_disk()
            })
    }
}

pub fn source_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    source_path_impl(root, relative, false)
}

fn source_path_for_edits(root: &Path, relative: &str, edits: &SourceGlbEdits) -> Result<PathBuf, String> {
    source_path_impl(root, relative, edits.scene(relative).is_some())
}

fn source_path_impl(root: &Path, relative: &str, allow_scene: bool) -> Result<PathBuf, String> {
    let path = feathrise_editor_assets::files::safe_asset_path(root, relative)?;
    if !feathrise_editor_animation_model::media::is_glb(relative) {
        return Err("场景树源编辑需要项目内的 GLB 文件".into());
    }
    // 受摆放协议管理的主场景 GLB 由场景保存器生成，直接写文件会丢失摆放身份。
    if !allow_scene && path.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case(feathrise_scene_content::SCENE_PLACEMENTS_GLB_FILE_NAME)
    }) && path.parent().is_some_and(|parent| {
        parent
            .join(feathrise_scene_content::SCENE_MANIFEST_FILE_NAME)
            .is_file()
    }) {
        return Err("主场景 GLB 由场景草稿保存，请使用主场景节点的编辑入口".into());
    }
    let canonical_root = root
        .canonicalize()
        .map_err(|error| format!("无法解析资产目录：{error}"))?;
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("无法打开源 GLB {relative}：{error}"))?;
    let actual = canonical
        .strip_prefix(&canonical_root)
        .ok()
        .map(|part| part.to_string_lossy().replace('\\', "/"));
    if actual.as_deref() != Some(relative) {
        return Err(format!("源 GLB 路径必须直达工程资产：{relative}"));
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

pub async fn read_node_async(
    root: &Path,
    target: &SourceGlbTarget,
    draft: &SourceGlbEdits,
) -> Result<(Transform, Mat4, SourceMeshProperties, Option<feathrise_editor_animation_model::data::MeshGeometry>, String), String> {
    let source = freeze_source_with_original(root, draft, &target.path).await?;
    let target = target.clone();
    let draft = draft.clone();
    AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
        let document = source.structure()?;
        let target = target.for_version(&document, &draft)?;
        let node = target.node(&document)?;
        let scene = target.node.as_ref().expect("已核对节点地址").scene;
        Ok((document.node_transform(node)?, document.node_parent_matrix(scene, node)?,
            SourceMeshProperties::read(&document, node)?, document.mesh_geometry(node), source.content_hash))
    }).await
}

/// 仅供必须使用完整 GLB 的文件消费者。网格与节点读取直接借用结构快照。
pub async fn freeze_source_async(
    root: &Path,
    draft: &SourceGlbEdits,
    relative: &str,
) -> Result<(Arc<Vec<u8>>, String, GlbExternalSnapshot), String> {
    let source = freeze_source_with_original(root, draft, relative).await?;
    let bytes = source.encoded_bytes().await?;
    Ok((bytes, source.content_hash, source.external))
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
    fn document(&self) -> Result<Arc<AnimationDocument>, String> {
        match &self.data {
            Some(data) => Ok(data.document.clone()),
            None => self.external.open_document(self.original.bytes.as_ref().clone()).map(Arc::new),
        }
    }

    pub fn structure(&self) -> Result<Arc<GlbStructure>, String> {
        self.document()?.structure_snapshot()
    }

    fn file_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        match &self.data {
            Some(data) => data.encoded_bytes(&self.external),
            None => Ok(self.original.bytes.clone()),
        }
    }

    async fn encoded_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        let Some(data) = self.data.clone() else { return Ok(self.original.bytes.clone()); };
        if let Some(bytes) = data.encoded.get() { return bytes.clone(); }
        let external = self.external.clone();
        AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move { data.encoded_bytes(&external) }).await
    }
}

pub async fn freeze_source_with_original(
    root: &Path, draft: &SourceGlbEdits, relative: &str,
) -> Result<FrozenSource, String> {
    enum Source {
        Staged(FrozenSource),
        Disk(PathBuf, OriginalGlb, Option<(String, GlbExternalSnapshot)>),
    }
    let root = root.to_owned();
    let draft = draft.clone();
    let relative = relative.to_owned();
    let source = IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
        let path = source_path_for_edits(&root, &relative, &draft)?;
        if let Some(staged) = draft.version(&relative) {
            verify_frozen_source(&path, &staged.original)?;
            staged.external.check_disk()?;
            return Ok::<_, String>(Source::Staged(FrozenSource {
                data: Some(staged.data.clone()), content_hash: staged.content_hash.clone(),
                original_hash: staged.original_hash.clone(), external: staged.external.clone(),
                original: staged.original.clone(),
            }));
        }
        let canonical = path.canonicalize().map_err(|error| format!("无法打开源 GLB {relative}：{error}"))?;
        let bytes = std::fs::read(&path).map_err(|error| format!("读取源 GLB {relative} 失败：{error}"))?;
        let scene = draft.scene(&relative).map(|scene| (scene.hash.clone(), scene.external.clone()));
        Ok(Source::Disk(path, OriginalGlb { bytes: Arc::new(bytes), canonical }, scene))
    }).await?;
    let (path, original, scene) = match source {
        Source::Staged(source) => return Ok(source),
        Source::Disk(path, original, scene) => (path, original, scene),
    };
    let hash_bytes = original.bytes.clone();
    let file_hash = AsyncComputeTaskPool::get_or_init(TaskPool::new)
        .spawn(async move { bytes_hash(&hash_bytes) }).await;
    // 主场景打开时已冻结外链；后续编辑不能把外部更新静默当成原草稿的一部分。
    let external = match scene {
        Some((scene_hash, external)) => {
            if scene_hash != file_hash { return Err("主场景 GLB 已在外部修改，请重新打开".into()); }
            external
        }
        None => GlbExternalSnapshot::capture_async(&path, original.bytes.clone()).await?,
    };
    // 捕获外链期间 GLB 也可能被替换；两者都核对后才形成一张票据。
    let verify_original = original.clone();
    let verify_external = external.clone();
    IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
        verify_frozen_source(&path, &verify_original)?;
        verify_external.check_disk()
    }).await?;
    let content_hash = source_content_hash(&file_hash, &external);
    Ok(FrozenSource { data: None, content_hash,
        original_hash: file_hash, external, original })
}

/// 冻结草稿对应的磁盘原版；无草稿时与普通来源使用同一条冻结流程。
pub async fn freeze_baseline_async(
    root: &Path, draft: &SourceGlbEdits, relative: &str,
) -> Result<(Arc<Vec<u8>>, String, GlbExternalSnapshot), String> {
    let Some(version) = draft.version(relative).cloned() else {
        return freeze_source_async(root, draft, relative).await;
    };
    let root = root.to_owned();
    let relative = relative.to_owned();
    let draft = draft.clone();
    let external = version.external;
    let hash = version.original_hash;
    let original = version.original;
    let io_original = original.clone();
    let io_external = external.clone();
    IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
        let path = source_path_for_edits(&root, &relative, &draft)?;
        verify_frozen_source(&path, &io_original)?;
        io_external.check_disk()
    }).await?;
    Ok((original.bytes, source_content_hash(&hash, &external), external))
}

fn source_content_hash(file_hash: &str, external: &GlbExternalSnapshot) -> String {
    if external.is_empty() { file_hash.to_owned() }
    else { format!("{file_hash}:{}", external.version_digest()) }
}

/// 草稿可能先改过动画或材质；先冻结磁盘基线，再用同一校验保护原作者配方。
pub async fn load_mesh_baseline(root: &Path, relative: &str, draft: &SourceGlbEdits)
    -> Result<Option<Arc<GlbStructure>>, String>
{
    let Some(version) = draft.version(relative) else { return Ok(None); };
    // 文件和外链已经冻结。首次转换后不得再拿带创建参数的磁盘原件约束已授权的网格。
    if let Some(baseline) = &version.data.baseline { return Ok(Some(baseline.clone())); }
    let (bytes, _, external) = freeze_baseline_async(root, draft, relative).await?;
    let baseline = AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
        external.open_structure(&bytes)
    }).await?;
    Ok(Some(Arc::new(baseline)))
}

/// 新增、迁移等整文件操作没有单一目标，不能借用网格转换的授权。
pub fn verify_whole_mesh_source(document: &GlbStructure, baseline: Option<&GlbStructure>) -> Result<(), String> {
    verify_scene_mesh_edit(document)?;
    if let Some(baseline) = baseline { verify_scene_mesh_edit(baseline)?; }
    Ok(())
}

/// 文件和场景来源共用同一套冻结几何，静置形态逐目标合并，避免完整保留全部形态副本。
pub use feathrise_editor_mesh_model::source::{read_native_mesh_geometry, verify_native_mesh_partition};

/// 读取与写入核对相同的节点。创建参数由文档负责展开，只有经过校验的转换才能更新基线。
/// 不能把旧草稿中失效的参数当作已经完成转换，绕过仍有效的原配方。
fn checked_mesh_node(document: &GlbStructure, baseline: Option<&GlbStructure>, source: &SourceGlbTarget,
    cancel: &AtomicBool) -> Result<usize, String> {
    let node = source.node(document)?;
    if let Some(baseline) = baseline {
        verify_native_mesh_partition(baseline, node, cancel)?;
        if baseline.node_extra(node, "feathrise_builtin")?.is_some()
            && let Some(before) = feathrise_scene_content::read_scene_author_mesh_node(&baseline.encode()?, node)?
            && feathrise_scene_content::read_scene_author_mesh_node(&document.encode()?, node)?
                .is_none_or(|current| current.id != before.id)
        {
            return Err("场景作者网格的创建参数已失效，请重新加载来源".into());
        }
    }
    Ok(node)
}

pub use feathrise_editor_mesh_model::check_cancel as check_edit_cancel;

/// 在后台冻结源节点的全部图元；优先读取场景草稿，并核对源文件和节点身份。
/// 选区、手势、UV 和修改器必须读同一份完整文档；磁盘仅用于核对基线与外链。
async fn open_mesh_document(root: &Path, target: &SourceGlbTarget, draft: &SourceGlbEdits, cancel: &AtomicBool)
    -> Result<(FrozenSource, Arc<AnimationDocument>, usize), String> {
    let frozen = freeze_source_with_original(root, draft, &target.path).await?;
    let baseline = load_mesh_baseline(root, &target.path, draft).await?;
    check_edit_cancel(cancel)?;
    let document = frozen.document()?;
    let node = document.inspect_structure(|structure| {
        checked_mesh_node(structure, baseline.as_deref(), &target.for_version(structure, draft)?, cancel)
    })?;
    Ok((frozen, document, node))
}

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

fn verify_frozen_source(path: &Path, original: &OriginalGlb) -> Result<(), String> {
    let same_path = || path.canonicalize().ok().as_ref() == Some(&original.canonical);
    let unchanged = same_path() && file_matches_bytes(path, &original.bytes)
        .map_err(|error| format!("校验源 GLB {} 失败：{error}", path.display()))?;
    if !unchanged || !same_path() {
        return Err(format!("源 GLB 已在外部修改，请重开后再编辑：{}", path.display()));
    }
    Ok(())
}

pub fn verify_source_hash(path: &Path, expected: &str) -> Result<(), String> {
    if file_hash(path)? != expected {
        return Err(format!(
            "源 GLB 已在外部修改，请重开后再编辑：{}",
            path.display()
        ));
    }
    Ok(())
}

// 测试直接等待同一后台流程，生产帧和任务不会同步阻塞线程。
#[cfg(any(test, feature = "test-support"))]
pub fn freeze_source(root: &Path, draft: &SourceGlbEdits, relative: &str)
    -> Result<(Arc<Vec<u8>>, String, GlbExternalSnapshot), String>
{
    bevy::tasks::block_on(freeze_source_async(root, draft, relative))
}

#[cfg(any(test, feature = "test-support"))]
pub fn freeze_bytes(root: &Path, draft: &SourceGlbEdits, relative: &str)
    -> Result<(Arc<Vec<u8>>, String), String>
{
    let (bytes, hash, _) = bevy::tasks::block_on(freeze_source_async(root, draft, relative))?;
    Ok((bytes, hash))
}

#[cfg(any(test, feature = "test-support"))]
pub fn read_node(root: &Path, target: &SourceGlbTarget, draft: &SourceGlbEdits)
    -> Result<(Transform, Mat4, SourceMeshProperties, Option<feathrise_editor_animation_model::data::MeshGeometry>, String), String>
{
    bevy::tasks::block_on(read_node_async(root, target, draft))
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

#[cfg(any(test, feature = "test-support"))]
pub fn read_mesh(root: &Path, target: &SourceGlbTarget, draft: &SourceGlbEdits)
    -> Result<(usize, Vec<(Vec<Vec3>, Vec<u32>)>, String), String>
{
    let cancel = AtomicBool::new(false);
    let (source, document, node) = bevy::tasks::block_on(open_mesh_document(root, target, draft, &cancel))?;
    let (mesh, primitives, _, _) = document.inspect_editable_mesh(node, |s| read_editable_geometry(s, node, &cancel))?;
    Ok((mesh, primitives, source.content_hash))
}

#[cfg(test)]
mod mesh_source_tests {
    use super::*;
    use feathrise_scene_content::{ScenePlacementsAsset, SCENE_SCHEMA_VERSION, write_scene_placements_glb};
    use serde_json::json;

    #[test]
    fn frozen_source_rejects_path_and_streamed_content_changes() {
        let root = std::env::temp_dir().canonicalize().unwrap();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = root.join(format!("feathrise-source-{}-{nonce}.glb", std::process::id()));
        let other = root.join(format!("feathrise-other-{}-{nonce}.glb", std::process::id()));
        struct TempFiles(PathBuf, PathBuf);
        impl Drop for TempFiles {
            fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); let _ = std::fs::remove_file(&self.1); }
        }
        let _files = TempFiles(path.clone(), other.clone());
        let bytes = vec![7_u8; 100_000];
        std::fs::write(&path, &bytes).unwrap();
        std::fs::write(&other, &bytes).unwrap();
        let original = OriginalGlb { bytes: Arc::new(bytes.clone()), canonical: path.canonicalize().unwrap() };
        assert!(verify_frozen_source(&path, &original).is_ok());
        assert!(verify_frozen_source(&other, &original).is_err());
        let mut changed = bytes.clone();
        *changed.last_mut().unwrap() = 8;
        std::fs::write(&path, &changed).unwrap();
        assert!(verify_frozen_source(&path, &original).is_err());
        std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        assert!(verify_frozen_source(&path, &original).is_err());
        let mut changed = bytes.clone();
        changed.push(7);
        std::fs::write(&path, &changed).unwrap();
        assert!(verify_frozen_source(&path, &original).is_err());
        std::fs::write(&path, &bytes).unwrap();
        assert!(verify_frozen_source(&path, &original).is_ok());
    }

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

    #[test]
    fn stale_draft_hash_does_not_hide_valid_recipes_in_the_disk_baseline() {
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version": SCENE_SCHEMA_VERSION, "scene_id": "SCENE-guard",
            "placements": [{"id":"box", "asset_target":{"kind":"cuboid", "size_mm":[1000,1000,1000],
                "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
                "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]}]
        })).unwrap();
        let original = write_scene_placements_glb(&scene, "model.glb", None).unwrap();
        let root = std::env::temp_dir().canonicalize().unwrap();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let relative = format!("feathrise-recipe-{}-{nonce}.glb", std::process::id());
        let path = root.join(&relative);
        struct TempFile(PathBuf);
        impl Drop for TempFile { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
        let _temp = TempFile(path.clone());
        std::fs::write(&path, &original).unwrap();

        // 模拟另一项草稿修改了文件级几何哈希；正式基线仍有可恢复的作者配方。
        let mut document = GlbStructure::from_bytes(&original).unwrap();
        document.set_node_extra(0, "feathrise_geometry_hash", Some(json!("stale"))).unwrap();
        assert!(verify_scene_mesh_edit(&document).is_ok());
        let bytes = document.encode().unwrap();
        let external = bevy::tasks::block_on(GlbExternalSnapshot::capture_async(&path, Arc::new(original.clone()))).unwrap();
        let version = SourceGlbVersion {
            mounted_surface: None,
            surface: None, cleanup: None, material_changes: Arc::default(),
            original_hash: bytes_hash(&original), content_hash: bytes_hash(&bytes),
            original: OriginalGlb { bytes: Arc::new(original.clone()), canonical: path.canonicalize().unwrap() },
            preview_requires_rewrite: false,
            file: crate::tree::mounted::MountedFile::from_bytes(&path, &bytes).unwrap(),
            data: SourceData::file(external.open_document(bytes.clone()).unwrap(), Arc::new(bytes), None),
            external, original_node_poses: Arc::default(), original_scene_meshes: Arc::default(),
            geometry_projection: SourceGlbGeometryProjection::NeedsReload,
        };
        let draft = SourceGlbEdits(Arc::new(BTreeMap::from([(relative.clone(), version)])), None);
        let baseline = bevy::tasks::block_on(load_mesh_baseline(&root, &relative, &draft)).unwrap();
        assert!(verify_whole_mesh_source(&document, baseline.as_deref()).unwrap_err().contains("作者网格"));
        let target = SourceGlbTarget { path: relative.clone(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 1, path: document.node_path_in_scene(0, 1).unwrap().into(),
                mesh: Some(document.node(1).unwrap().mesh.unwrap() as u32) }) };
        assert!(read_mesh(&root, &target, &draft).unwrap_err().contains("创建参数已失效"));
        std::fs::write(&path, b"external change").unwrap();
        assert!(bevy::tasks::block_on(load_mesh_baseline(&root, &relative, &draft)).err().unwrap().contains("外部修改"));
    }
}
