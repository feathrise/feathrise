//! 保存场景所引用 GLB 的源文件草稿；跨文件编辑沿用场景的单个写盘事务。

use crate::ui::gltf_browser::{main_file::MainFile, mounted::MountedFile};
use bevy::prelude::{Mat4, Transform, Vec3};
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, TaskPool};
use feathrise_editor_animation_model::data::{
    AnimationDocument, GlbExternalSnapshot, GlbParent, GlbStructure, file_matches_bytes, verify_scene_mesh_edit, verify_scene_mesh_node_edit,
};
use feathrise_scene_content::ScenePlacementAssetTarget;
use feathrise_scene_content::authoring_io::{bytes_hash, file_hash};
use feathrise_scene_content::authoring_transaction::PreparedWrite;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, atomic::{AtomicBool, AtomicU64, Ordering}},
};

pub(crate) mod deletion;
mod geometry;
mod mesh_properties;
mod primitive;
pub(crate) mod surface;
pub(crate) use geometry::{SourcePrimitivePositionEdit, SourcePrimitiveTopologyEdit, apply_positions, apply_topology};
pub(crate) use mesh_properties::{SourceMeshHeight, SourceMeshProperties};
pub(crate) use primitive::add as append_primitive;

/// 来源版本相对磁盘基线的几何变化；非节点几何操作必须先重新加载完整根。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SourceGlbGeometryProjection {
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

pub(crate) struct MainFileCleanup {
    pub(crate) before: Arc<MainFile>,
    pub(crate) after: Arc<MainFile>,
    pub(crate) count: usize,
}

/// 来源版本只持有一份权威数据。原生网格保留已验证的结构，保存或确实需要 GLB
/// 字节的消费者才编码。历史、连续编辑和同源实例共享同一版本，不通过序列化识别换代。
pub(super) enum SourceData {
    File(Arc<Vec<u8>>),
    Geometry {
        document: Arc<AnimationDocument>,
        baseline: Arc<GlbStructure>,
        // 几何之前最后一次经过 SDK 核验的文件可能包含表面转换、重命名等尚未落盘的修改。
        base_bytes: Arc<Vec<u8>>,
        encoded: OnceLock<Result<Arc<Vec<u8>>, String>>,
    },
}

impl SourceData {
    fn file(bytes: Arc<Vec<u8>>) -> Arc<Self> { Arc::new(Self::File(bytes)) }

    fn base_bytes(&self) -> &Arc<Vec<u8>> {
        match self {
            Self::File(bytes) | Self::Geometry { base_bytes: bytes, .. } => bytes,
        }
    }

    fn structure(&self, external: &GlbExternalSnapshot) -> Result<Arc<GlbStructure>, String> {
        match self {
            Self::File(bytes) => external.open_structure(bytes).map(Arc::new),
            Self::Geometry { document, .. } => document.structure_snapshot(),
        }
    }

    /// 只能在后台请求。按版本复用完整文件，Blender 交接和联合保存都以这份字节为准。
    fn encoded_bytes(&self, external: &GlbExternalSnapshot) -> Result<Arc<Vec<u8>>, String> {
        match self {
            Self::File(bytes) => Ok(bytes.clone()),
            Self::Geometry { document, base_bytes, encoded, .. } => encoded.get_or_init(|| {
                let bytes = document.structure_snapshot()?.encode()?;
                // 文件交接前仍由 SDK 逐个复核保留的场景配方，再用冻结的外链重读最终文件。
                feathrise_scene_content::verify_scene_author_geometry_preserved(base_bytes, &bytes)?;
                external.open_document(bytes.clone())?;
                Ok(Arc::new(bytes))
            }).clone(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct SourceGlbVersion {
    cleanup: Option<Arc<MainFileCleanup>>,
    // 主场景按对象记录清理前后的材质引用，写时复制和后续编辑仍沿用同一份校验依据。
    pub(super) material_changes: Arc<BTreeMap<String, (ScenePlacementAssetTarget, ScenePlacementAssetTarget)>>,
    pub(crate) surface: Option<Arc<surface::SurfaceState>>,
    /// 外链表面可能拆分材质图元。记录最近一次完整表面，后续纯几何仍在它之上增量显示。
    pub(crate) mounted_surface: Option<Arc<surface::MountedSurface>>,
    pub(crate) original_hash: String,
    // 文件版本使用内容摘要；内存几何版本使用唯一票据，不以编码或磁盘摘要辨认手势。
    pub(crate) content_hash: String,
    pub(super) data: Arc<SourceData>,
    original: OriginalGlb,
    pub(crate) file: Arc<crate::ui::gltf_browser::mounted::MountedFile>,
    pub(crate) geometry_projection: SourceGlbGeometryProjection,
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
    pub(crate) fn mesh_document(&self) -> Result<Arc<AnimationDocument>, String> {
        match self.data.as_ref() {
            SourceData::Geometry { document, .. } => Ok(document.clone()),
            _ => Err("候选缺少当前网格文档".into()),
        }
    }

    /// 后台读取最新作者几何，无须为下一次移动、画布核对或撤销生成文件。
    pub(crate) fn structure(&self) -> Result<Arc<GlbStructure>, String> {
        self.data.structure(&self.external)
    }

    pub(crate) fn encoded_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        self.data.encoded_bytes(&self.external)
    }

    pub(crate) fn same_revision(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }

    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn has_deferred_geometry(&self) -> bool {
        matches!(self.data.as_ref(), SourceData::Geometry { encoded, .. } if encoded.get().is_none())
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
    pub(crate) fn copied_mesh_from(&self, previous: Option<&Self>, previous_hash: Option<&str>,
        node: usize, before: u32, after: u32) -> bool {
        self.original_scene_meshes.get(&node) == Some(&before)
            && self.file.source_node_mesh(node) == Some(after as usize)
            && match previous {
                Some(old) => Arc::ptr_eq(&old.original.bytes, &self.original.bytes)
                    && old.file.source_node_mesh(node) == Some(before as usize),
                None => previous_hash.is_none_or(|hash| hash == source_content_hash(&self.original_hash, &self.external)),
            }
    }

    #[cfg(test)]
    pub(crate) fn confirms_saved_mesh(&self, before: &SourceGlbTarget, after: &SourceGlbTarget) -> bool {
        let (Some(old), Some(new)) = (&before.node, &after.node) else { return false };
        let (Some(old_mesh), Some(new_mesh)) = (old.mesh, new.mesh) else { return false };
        before.same_confirmed_location(after) && self.copied_mesh_from(None, None, old.index, old_mesh, new_mesh)
    }

    #[cfg(test)]
    pub(crate) fn preview_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        self.preview_asset(self.encoded_bytes()?)
    }

    /// 直接网格构建器和投影证明必须以同一表面版本为起点，后续移动单独从内存几何投影。
    pub(crate) fn surface_preview_bytes(&self) -> Result<Vec<u8>, String> {
        let bytes = self.surface.as_ref().map(|s| &s.bytes)
            .or_else(|| self.mounted_surface.as_ref().map(|s| &s.bytes)).ok_or("场景表面草稿已变化")?;
        self.preview_asset(bytes.clone()).map(Arc::unwrap_or_clone)
    }

    fn preview_asset(&self, bytes: Arc<Vec<u8>>) -> Result<Arc<Vec<u8>>, String> {
        if !self.preview_requires_rewrite { return Ok(bytes); }
        self.external.preview_bytes(&bytes).map(Arc::new)
    }

    /// 未保存的原生场景根从最近一次表面事务读取完整图元；几何手势仍在该实物基础上投影。
    pub(crate) fn displayed_surface(&self, node: usize) -> Option<(Arc<Vec<u8>>, GlbExternalSnapshot, String)> {
        if let Some(surface) = &self.mounted_surface {
            return Some((surface.bytes.clone(), self.external.clone(), surface.hash.clone()));
        }
        let surface = self.surface.as_ref()?;
        surface.nodes.values().any(|&value| value == node)
            .then(|| (surface.bytes.clone(), self.external.clone(), surface.content_hash.clone()))
    }

    pub(crate) fn original_node_pose(&self, index: usize) -> Option<Transform> {
        self.original_node_poses.get(&index).copied().flatten()
    }

    pub(crate) fn geometry_waits_for_save(&self, index: usize) -> bool {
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
}

/// 模型标签独立保存后，仍须用场景上次采用的摆放和文件夹判断本地修改。只保留摘要及共享目录。
#[derive(Clone)]
pub(crate) struct MainPlacementBasis {
    records: String,
    folders: Arc<super::placement_folders::PlacementFolders>,
}

impl MainPlacementBasis {
    pub(super) fn capture(placements: &feathrise_scene_content::ScenePlacementsAsset,
        folders: &Arc<super::placement_folders::PlacementFolders>) -> Result<Self, String> {
        let records = feathrise_scene_content::authoring_io::content_hash(placements)?;
        Ok(Self { records, folders: folders.clone() })
    }

    pub(super) fn matches(&self, other: &Self) -> bool {
        self.records == other.records && (Arc::ptr_eq(&self.folders, &other.folders) || self.folders == other.folders)
    }
}

#[derive(Clone, Default)]
pub struct SourceGlbEdits(pub(crate) Arc<BTreeMap<String, SourceGlbVersion>>, Option<Arc<SceneSource>>);

/// 【功能设计】手势显示和作者历史共用同一份不可变结果；确认前仍须重新核对磁盘及外链。
#[derive(Clone)]
pub(crate) struct PreparedSceneMeshEdit {
    pub before: SourceGlbEdits,
    pub after: SourceGlbEdits,
    pub source: SourceGlbTarget,
    pub bytes: usize,
}

impl PreparedSceneMeshEdit {
    /// 只在后台复核候选冻结的原文件和外链；不重新编码，也不以摘要冒充版本身份。
    pub(crate) async fn revalidate(self, root: &Path) -> Result<Option<(SourceGlbEdits, usize)>, String> {
        let expected = self.after.version(&self.source.path).ok_or("场景网格候选缺少来源版本")?;
        let actual = freeze_source_with_original(root, &self.after, &self.source.path).await?;
        if !Arc::ptr_eq(&actual.data, &expected.data) { return Err("场景网格候选的来源版本已变化".into()); }
        Ok(Some((self.after, self.bytes)))
    }
}

impl SourceGlbEdits {
    pub(crate) fn cleanup_since(&self, previous: &Self) -> Option<&MainFileCleanup> {
        let path = &self.1.as_ref()?.path;
        self.differs_at(previous, path).then_some(())?;
        self.version(path)?.cleanup.as_deref()
    }

    /// 主场景只认领打开时冻结的文件版本，其他场景的受管 GLB 仍不能作为普通来源写入。
    pub(crate) fn for_scene(path: String, hash: String, external: GlbExternalSnapshot) -> Self {
        Self(Arc::default(), Some(Arc::new(SceneSource { path, hash, external, placements: None })))
    }

    pub(super) fn with_placement_basis(mut self, placements: MainPlacementBasis) -> Self {
        Arc::make_mut(self.1.as_mut().expect("主场景来源")).placements = Some(placements);
        self
    }

    pub(super) fn placement_basis(&self, path: &str) -> Option<&MainPlacementBasis> {
        self.scene(path)?.placements.as_ref()
    }

    fn scene(&self, path: &str) -> Option<&SceneSource> {
        self.1.as_deref().filter(|scene| scene.path == path)
    }

    /// 保存成功只替换主文件版本，外链仍沿用打开时和保存事务核对过的同一快照。
    pub(super) fn rebase_scene(&self, path: &str, hash: &str, placements: Option<MainPlacementBasis>) -> Self {
        self.scene(path).map_or_else(Self::default, |scene| Self(Arc::default(), Some(Arc::new(SceneSource {
            path: scene.path.clone(), hash: hash.to_owned(), external: scene.external.clone(),
            placements: placements.or_else(|| scene.placements.clone()),
        }))))
    }

    /// 仅在主场景实际写入时核对外链，其他独立文档保存不受无关外链变化影响。
    pub(crate) fn check_scene_external(&self, path: &str) -> Result<(), String> {
        self.scene(path).map_or(Ok(()), |scene| scene.external.check_disk())
    }

    pub(crate) fn scene_version(&self, path: &str) -> Option<&SourceGlbVersion> {
        self.scene(path).and_then(|_| self.version(path))
    }

    /// 读取打开时已计算的固定摘要，交互帧不访问磁盘或扫描外链。
    pub(crate) fn scene_content_hash(&self, path: &str) -> Option<String> {
        self.scene(path).map(|scene| source_content_hash(&scene.hash, &scene.external))
    }

    pub(crate) fn verify_scene(&self, path: &str, hash: Option<&str>) -> Result<(), String> {
        if let Some(scene) = &self.1 && (scene.path != path || Some(scene.hash.as_str()) != hash) {
            return Err("主场景 GLB 草稿的文件身份或基线已变化".into());
        }
        Ok(())
    }

    pub(crate) fn verify_current(&self, other: &Self) -> Result<(), String> {
        if Arc::ptr_eq(&self.0, &other.0) {
            return Ok(());
        }
        Err("源 GLB 草稿已变化".into())
    }

    pub(crate) fn version(&self, path: &str) -> Option<&SourceGlbVersion> {
        self.0.get(path)
    }

    pub(crate) fn differs_at(&self, other: &Self, path: &str) -> bool {
        match (self.version(path), other.version(path)) {
            (Some(a), Some(b)) => !a.same_revision(b),
            (None, None) => false,
            _ => true,
        }
    }

    pub(super) fn same_working_copy(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) && match (&self.1, &other.1) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    /// 外部编辑交接只处理目标；其他来源继续共享原作者版本及历史。
    pub(super) fn only_path(&self, path: &str) -> Option<Self> {
        let version = self.version(path)?.clone();
        Some(Self(Arc::new(BTreeMap::from([(path.to_owned(), version)])), self.1.clone()))
    }

    pub(super) fn resolve_path(&self, path: &str, baseline: Option<&Self>) -> Self {
        let mut next = self.clone();
        if next.0.contains_key(path) { Arc::make_mut(&mut next.0).remove(path); }
        if let Some(baseline) = baseline { next.1.clone_from(&baseline.1); }
        next
    }

    pub(super) fn same_staged_versions(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.len() == other.0.len()
            && self.0.iter().zip(other.0.iter()).all(|((a_path, a), (b_path, b))|
                a_path == b_path && a.same_revision(b))
    }
}

pub(crate) struct SourceGlbSave<'a> {
    pub(crate) paths: Vec<String>,
    pub(crate) writes: Vec<PreparedWrite<'a>>,
    originals: BTreeMap<PathBuf, (&'a OriginalGlb, &'a GlbExternalSnapshot)>,
}

impl<'a> SourceGlbSave<'a> {
    pub(crate) fn prepare(root: &Path, edits: &'a SourceGlbEdits) -> Result<Self, String> {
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

    pub(crate) fn check_source(&self, path: &Path) -> Result<(), String> {
        self.originals
            .get(path)
            .map_or(Ok(()), |(original, external)| {
                verify_frozen_source(path, original)?;
                external.check_disk()
            })
    }
}

pub(crate) fn source_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    source_path_impl(root, relative, false)
}

fn source_path_for_edits(root: &Path, relative: &str, edits: &SourceGlbEdits) -> Result<PathBuf, String> {
    source_path_impl(root, relative, edits.scene(relative).is_some())
}

fn source_path_impl(root: &Path, relative: &str, allow_scene: bool) -> Result<PathBuf, String> {
    let path = super::files::safe_asset_path(root, relative)?;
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
pub(crate) enum SourceNodePath {
    Segments(Arc<[String]>),
    Indexed { index: Arc<crate::ui::gltf_browser::content::Index>, raw: usize, identity: Arc<()> },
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
    pub(crate) fn matches_path(&self, path: &[String]) -> bool {
        match self {
            Self::Segments(source) => source.as_ref() == path,
            Self::Indexed { index, raw, .. } => index.node_path_matches(*raw, path),
        }
    }
}

#[derive(Clone)]
pub(crate) struct SourceNodeAddress {
    pub(crate) scene: usize,
    pub(crate) index: usize,
    pub(crate) path: SourceNodePath,
    pub(crate) mesh: Option<u32>,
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
pub(crate) struct SourceGlbTarget {
    pub(crate) path: String,
    pub(crate) node: Option<SourceNodeAddress>,
    pub(crate) world: Mat4,
}

impl SourceGlbTarget {
    /// 来源票据既包含文件，也包含节点地址和所属实例坐标，不能只按同名文件匹配。
    pub(crate) fn same_address(&self, other: &Self) -> bool {
        self.path == other.path && self.world == other.world && match (&self.node, &other.node) {
            (Some(a), Some(b)) => a.scene == b.scene && a.index == b.index && a.path == b.path && a.mesh == b.mesh,
            (None, None) => true,
            _ => false,
        }
    }

    /// 已确认候选冻结了完整源文件并会再次核对磁盘；主场景目录单独重建不应丢失草稿。
    /// 仅目录令牌可换代，源文件、场景、节点、网格和实例姿态仍必须保持一致。
    pub(crate) fn same_confirmed_address(&self, other: &Self) -> bool {
        self.same_confirmed_location(other) && match (&self.node, &other.node) {
            (Some(a), Some(b)) => a.mesh == b.mesh,
            (None, None) => true,
            _ => false,
        }
    }

    /// 节点身份与网格编号分开核验，供主场景保存回执认领已证明的写时复制。
    pub(crate) fn same_confirmed_location(&self, other: &Self) -> bool {
        self.path == other.path && self.world == other.world && match (&self.node, &other.node) {
            (Some(a), Some(b)) => a.scene == b.scene && a.index == b.index
                && (a.path == b.path || matches!((&a.path, &b.path),
                    (SourceNodePath::Indexed { .. }, SourceNodePath::Indexed { .. }))),
            (None, None) => true,
            _ => false,
        }
    }

    fn for_version(&self, document: &GlbStructure, edits: &SourceGlbEdits) -> Result<Self, String> {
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

    fn parent(&self, document: &GlbStructure) -> Result<GlbParent, String> {
        if let Some(node) = &self.node {
            return Ok(GlbParent::Node(node.resolve(document)?));
        }
        // 场景中的完整 GLB 摆放使用 Scene0，和文件预览的默认选择分别处理。
        document.children(GlbParent::Scene(0))?;
        Ok(GlbParent::Scene(0))
    }

    fn node(&self, document: &GlbStructure) -> Result<usize, String> {
        self.node
            .as_ref()
            .ok_or("请选中 GLB 内的节点")?
            .resolve(document)
    }

    /// 统一来源路径、场景节点和写时复制后的网格身份；调用方仍须验证实际显示实例。
    #[cfg(test)]
    pub(crate) fn resolved_mesh(&self, document: &GlbStructure, edits: &SourceGlbEdits) -> Result<(usize, usize), String> {
        let target = self.for_version(document, edits)?;
        let node = target.node(document)?;
        let mesh = document.node(node)?.mesh.ok_or("源节点没有网格")?;
        Ok((node, mesh))
    }
}

pub(crate) async fn read_node_async(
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
pub(crate) async fn freeze_source_async(
    root: &Path,
    draft: &SourceGlbEdits,
    relative: &str,
) -> Result<(Arc<Vec<u8>>, String, GlbExternalSnapshot), String> {
    let source = freeze_source_with_original(root, draft, relative).await?;
    let bytes = source.encoded_bytes().await?;
    Ok((bytes, source.content_hash, source.external))
}

/// 手势票据同时覆盖来源版本、主文件与相对外链，不以编码结果作为版本号。
struct FrozenSource {
    data: Arc<SourceData>,
    content_hash: String,
    original_hash: String,
    external: GlbExternalSnapshot,
    original: OriginalGlb,
}

impl FrozenSource {
    fn document(&self) -> Result<Arc<AnimationDocument>, String> {
        match self.data.as_ref() {
            SourceData::File(bytes) => self.external.open_document(bytes.as_ref().clone()).map(Arc::new),
            SourceData::Geometry { document, .. } => Ok(document.clone()),
        }
    }

    fn structure(&self) -> Result<Arc<GlbStructure>, String> {
        self.data.structure(&self.external)
    }

    async fn encoded_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        if let SourceData::File(bytes) = self.data.as_ref() { return Ok(bytes.clone()); }
        let data = self.data.clone();
        let external = self.external.clone();
        AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move { data.encoded_bytes(&external) }).await
    }
}

async fn freeze_source_with_original(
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
                data: staged.data.clone(), content_hash: staged.content_hash.clone(),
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
    Ok(FrozenSource { data: SourceData::file(original.bytes.clone()), content_hash,
        original_hash: file_hash, external, original })
}

/// 冻结草稿对应的磁盘原版；无草稿时与普通来源使用同一条冻结流程。
pub(crate) async fn freeze_baseline_async(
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
async fn load_mesh_baseline(root: &Path, relative: &str, draft: &SourceGlbEdits)
    -> Result<Option<Arc<GlbStructure>>, String>
{
    let Some(version) = draft.version(relative) else { return Ok(None); };
    // 后续手势沿用首次编辑核实过的磁盘结构，原文件和外链已在冻结当前来源时复核。
    if let SourceData::Geometry { baseline, .. } = version.data.as_ref() {
        return Ok(Some(baseline.clone()));
    }
    // 场景内联表面事务已核验原作者配方，后续几何只允许在该受信快照上继续。
    if let Some(surface) = &version.surface {
        return version.external.open_structure(&surface.bytes).map(Arc::new).map(Some);
    }
    let (bytes, _, external) = freeze_baseline_async(root, draft, relative).await?;
    let baseline = AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
        external.open_structure(&bytes)
    }).await?;
    Ok(Some(Arc::new(baseline)))
}

/// 网格编辑按目标节点校验；新增、迁移等整文件操作仍使用完整配方保护。
fn verify_mesh_source_for_node(
    document: &GlbStructure, baseline: Option<&GlbStructure>, node: Option<usize>,
) -> Result<(), String> {
    let verify = |structure: &GlbStructure| match node {
        Some(node) => verify_scene_mesh_node_edit(structure, node),
        None => verify_scene_mesh_edit(structure),
    };
    verify(document)?;
    if let Some(baseline) = baseline { verify(baseline)?; }
    Ok(())
}

/// 文件和场景来源共用同一套冻结几何，静置形态逐目标合并，避免完整保留全部形态副本。
pub(crate) fn read_native_mesh_geometry(document: &GlbStructure, node: usize, cancel: &AtomicBool)
    -> Result<(usize, Vec<(Vec<Vec3>, Vec<u32>)>, Vec<Option<Vec<Vec3>>>), String>
{
    verify_native_mesh_partition(document, node, cancel)?;
    let mesh = document.node(node)?.mesh.ok_or("所选节点没有网格")?;
    let weights = document.default_morph_weights(node, mesh)?;
    let mut primitives = Vec::new();
    let mut offsets = Vec::new();
    for primitive in 0..document.primitive_count(node)? {
        if cancel.load(Ordering::Acquire) { return Err("网格读取已取消".into()); }
        primitives.push(document.primitive_geometry(node, primitive)?);
        offsets.push(document.primitive_morph_offsets(mesh, primitive, &weights, cancel)?);
    }
    Ok((mesh, primitives, offsets))
}

/// 【需求设计】完整作者网格重投影接入前，不能把已验证分片中的任一绘制节点当成独立网格改写。
/// 过期关联继续按标准 GLB 读取；不限制关节总数，也不阻止同文件的无关节点。
pub(crate) fn verify_native_mesh_partition(document: &GlbStructure, node: usize, cancel: &AtomicBool)
    -> Result<(), String> {
    let view = document.authoring_view(cancel)?;
    if view.drawing(node).is_some() {
        return Err("此节点属于蒙皮作者分片，完整网格编辑尚未就绪；原草稿已保留".into());
    }
    Ok(())
}

/// 位置和拓扑共用版本、节点、作者配方和分片校验，不能用旧画面覆盖其他操作。
fn checked_mesh_node(document: &GlbStructure, baseline: Option<&GlbStructure>, source: &SourceGlbTarget,
    expected_hash: &str, content_hash: &str, cancel: Option<&AtomicBool>) -> Result<usize, String> {
    if expected_hash != content_hash {
        return Err("源 GLB 草稿已改变，请重新开始网格编辑".into());
    }
    let node = source.node(document)?;
    verify_mesh_source_for_node(document, baseline, Some(node))?;
    let uncancelled = AtomicBool::new(false);
    let cancel = cancel.unwrap_or(&uncancelled);
    verify_native_mesh_partition(document, node, cancel)?;
    if let Some(baseline) = baseline { verify_native_mesh_partition(baseline, node, cancel)?; }
    Ok(node)
}

fn check_edit_cancel(cancel: Option<&AtomicBool>) -> Result<(), String> {
    if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) { Err("场景网格候选已取消".into()) }
    else { Ok(()) }
}

/// 在后台冻结源节点的全部图元；优先读取场景草稿，并核对源文件和节点身份。
/// 选区、手势、UV 和修改器必须读同一份完整文档；磁盘仅用于核对基线与外链。
async fn open_mesh_document(root: &Path, target: &SourceGlbTarget, draft: &SourceGlbEdits, cancel: &AtomicBool)
    -> Result<(FrozenSource, Arc<AnimationDocument>, usize), String> {
    let frozen = freeze_source_with_original(root, draft, &target.path).await?;
    let baseline = load_mesh_baseline(root, &target.path, draft).await?;
    check_edit_cancel(Some(cancel))?;
    let document = frozen.document()?;
    let node = document.inspect_structure(|structure| {
        let node = target.for_version(structure, draft)?.node(structure)?;
        verify_mesh_source_for_node(structure, baseline.as_deref(), Some(node))?;
        Ok(node)
    })?;
    Ok((frozen, document, node))
}

pub(crate) fn read_editable_geometry(document: &GlbStructure, node: usize, cancel: &AtomicBool)
    -> Result<(usize, Vec<(Vec<Vec3>, Vec<u32>)>, Vec<Option<Vec<Vec3>>>, Arc<feathrise_editor_animation_model::data::MeshEditingData>), String> {
    let (mesh, primitives, offsets) = read_native_mesh_geometry(document, node, cancel)?;
    let editing = document.mesh_editing_data(mesh, &primitives, cancel)?;
    Ok((mesh, primitives, offsets, Arc::new(editing)))
}

/// 点边面、预览和历史持有相同的变更。场景与独立文件都在当前完整文档上应用一次。
#[derive(Clone)]
pub(crate) enum NativeChange {
    Positions(Arc<[SourcePrimitivePositionEdit]>),
    Topology(Arc<[SourcePrimitiveTopologyEdit]>),
}

impl NativeChange {
    pub(crate) fn edit_document(&self, document: &AnimationDocument, node: usize, mesh: usize,
        convert_recipe: bool, cancel: &AtomicBool) -> Result<Option<Arc<AnimationDocument>>, String> {
        check_edit_cancel(Some(cancel))?;
        let apply = |structure: &mut GlbStructure| {
            verify_scene_mesh_node_edit(structure, node)?;
            verify_native_mesh_partition(structure, node, cancel)?;
            match self {
                Self::Positions(edits) => apply_positions(structure, node, mesh, edits, cancel),
                Self::Topology(edits) => apply_topology(structure, node, mesh, edits),
            }
        };
        let next = if convert_recipe { document.edit_surface_if_changed(node, apply)? }
            else { document.edit_mesh_structure_if_changed(node, apply)? };
        check_edit_cancel(Some(cancel))?;
        Ok(next.map(Arc::new))
    }
}

pub(crate) enum SourceGlbOperation {
    CleanLoosePlacements(Arc<MainFile>),
    CleanUnusedMaterials(Option<Arc<MainFile>>),
    Rename { name: String, expected_hash: Option<String> },
    Folder(String),
    DeleteFolder,
    Move(SourceGlbTarget),
    AddPrimitive { shape: ScenePlacementAssetTarget, world_center: Option<Vec3> },
    ApplyTransform { expected_hash: String, remaining: Transform },
    MeshPositions {
        expected_hash: String,
        expected_mesh: usize,
        edits: Arc<[SourcePrimitivePositionEdit]>,
    },
    MeshTopology {
        expected_hash: String,
        expected_mesh: usize,
        edits: Arc<[SourcePrimitiveTopologyEdit]>,
    },
    /// 已显示的同一几何候选只重新核对基线，不重复编码另一份作者版本。
    PreparedMesh(PreparedSceneMeshEdit),
    // 整体替换仅供源 GLB 保存与回滚回归，调权通过模型文档历史提交。
    #[cfg(test)]
    ReplaceBytes { expected_hash: String, bytes: Arc<Vec<u8>> },
    NodeEdit {
        expected_hash: String,
        pose: Option<Transform>,
        properties: Option<SourceMeshProperties>,
    },
}

pub(crate) async fn edit_async(
    root: &Path,
    before: &SourceGlbEdits,
    source: SourceGlbTarget,
    operation: SourceGlbOperation,
) -> Result<Option<(SourceGlbEdits, usize)>, String> {
    edit_async_inner(root, before, source, operation, None).await
}

/// 手势候选在过期或退休时取消后台工作；确认后的普通场景事务仍沿用原持久语义。
pub(crate) async fn edit_async_cancellable(
    root: &Path, before: &SourceGlbEdits, source: SourceGlbTarget,
    operation: SourceGlbOperation, cancel: Arc<AtomicBool>,
) -> Result<Option<(SourceGlbEdits, usize)>, String> {
    edit_async_inner(root, before, source, operation, Some(cancel)).await
}

async fn edit_async_inner(
    root: &Path, before: &SourceGlbEdits, source: SourceGlbTarget,
    operation: SourceGlbOperation, cancel: Option<Arc<AtomicBool>>,
) -> Result<Option<(SourceGlbEdits, usize)>, String> {
    check_edit_cancel(cancel.as_deref())?;
    if let SourceGlbOperation::PreparedMesh(prepared) = &operation {
        before.verify_current(&prepared.before)?;
        if !source.same_confirmed_address(&prepared.source) { return Err("场景网格候选的来源节点已变化".into()); }
        let result = prepared.clone().revalidate(root).await?;
        check_edit_cancel(cancel.as_deref())?;
        return Ok(result);
    }
    let loaded = freeze_source_with_original(root, before, &source.path).await?;
    check_edit_cancel(cancel.as_deref())?;
    let destination = match &operation {
        SourceGlbOperation::Move(target) if target.path != source.path => Some(target.path.clone()),
        _ => None,
    };
    let needs_baseline = destination.is_some() || match &operation {
        SourceGlbOperation::AddPrimitive { .. } | SourceGlbOperation::ApplyTransform { .. }
        | SourceGlbOperation::MeshPositions { .. } | SourceGlbOperation::MeshTopology { .. } => true,
        #[cfg(test)]
        SourceGlbOperation::ReplaceBytes { .. } => true,
        _ => false,
    };
    let baseline = if needs_baseline { load_mesh_baseline(root, &source.path, before).await? } else { None };
    let (target, target_baseline) = if let Some(path) = &destination {
        (Some(freeze_source_with_original(root, before, path).await?), load_mesh_baseline(root, path, before).await?)
    } else { (None, None) };
    check_edit_cancel(cancel.as_deref())?;
    let mut checks = vec![(source.path.clone(), loaded.original.clone(), loaded.external.clone())];
    if let (Some(path), Some(target)) = (destination, &target) {
        checks.push((path, target.original.clone(), target.external.clone()));
    }
    let compute_root = root.to_owned();
    let compute_before = before.clone();
    let compute_cancel = cancel.clone();
    // 已冻结全部来源后，文档编辑、候选核对和目录解析都只在计算池执行。
    let result = AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
        edit_frozen(&compute_root, &compute_before, source, operation, loaded, target, baseline, target_baseline,
            compute_cancel.as_deref())
    }).await?;
    check_edit_cancel(cancel.as_deref())?;
    if result.is_some() {
        let root = root.to_owned();
        let before = before.clone();
        let check_cancel = cancel.clone();
        // 计算期间磁盘可能换代；发布草稿前再次核对主文件和全部外链。
        IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
            for (relative, original, external) in checks {
                check_edit_cancel(check_cancel.as_deref())?;
                let path = source_path_for_edits(&root, &relative, &before)?;
                verify_frozen_source(&path, &original)?;
                external.check_disk()?;
            }
            Ok::<_, String>(())
        }).await?;
    }
    check_edit_cancel(cancel.as_deref())?;
    Ok(result)
}

fn edit_frozen(
    root: &Path, before: &SourceGlbEdits, source: SourceGlbTarget, operation: SourceGlbOperation,
    loaded: FrozenSource, target: Option<FrozenSource>,
    baseline: Option<Arc<GlbStructure>>, target_baseline: Option<Arc<GlbStructure>>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<(SourceGlbEdits, usize)>, String> {
    check_edit_cancel(cancel)?;
    let input = loaded.document()?;
    let previous = input.structure_snapshot()?;
    let mut document = previous.as_ref().clone();
    let content_hash = loaded.content_hash.as_str();
    let original_address = source.node.clone();
    let source = source.for_version(&document, before)?;
    let source_path = source.path.clone();
    let original_poses = |path: &str| before.version(path)
        .map_or_else(Arc::default, |version| version.original_node_poses.clone());
    let mut source_poses = original_poses(&source.path);
    let mut next = before.0.as_ref().clone();
    let mut changed_bytes = 0usize;
    let mut geometry = None;
    let materials = matches!(operation, SourceGlbOperation::CleanUnusedMaterials(_));
    let cleanup = if let SourceGlbOperation::CleanUnusedMaterials(main) = &operation {
        // 只整理已冻结的文件。压缩材质表不改变几何，保留当前网格预览和其他摆放的编辑。
        if source.node.is_some() || before.scene(&source.path).is_some() != main.is_some()
            || main.as_ref().is_some_and(|file| file.path() != root.join(&source.path))
        {
            return Err("材质所属的 GLB 已变化".into());
        }
        let count = document.clean_unused_materials()?;
        if count == 0 { return Ok(None); }
        main.as_ref().map(|file| (file.clone(), count))
    } else if let SourceGlbOperation::CleanLoosePlacements(main) = &operation {
        if before.scene(&source.path).is_none() || source.node.is_some() || main.path() != root.join(&source.path) {
            return Err("只能清理当前主场景的未挂接摆放".into());
        }
        let count = document.clean_loose_placements()?;
        if count == 0 {
            return Err("没有可清理的摆放节点。动画、骨架引用和其他作者数据均已保留".into());
        }
        Some((main.clone(), count))
    } else { None };
    let mut store = |path: String,
                     document: GlbStructure,
                     loaded: FrozenSource,
                     original_node_poses: Arc<BTreeMap<usize, Option<Transform>>>,
                     geometry: Option<(usize, Arc<AnimationDocument>)>|
     -> Result<(), String> {
        check_edit_cancel(cancel)?;
        let FrozenSource { data: input, original_hash, original, external, .. } = loaded;
        let old_version = before.version(&path);
        let mut material_changes = old_version.map(|v| v.material_changes.clone()).unwrap_or_default();
        let mesh_node = geometry.as_ref().map(|(node, _)| *node);
        let (data, content_hash, file, preview_requires_rewrite) = if let Some((_, candidate)) = geometry {
            // 文档事务已校验节点与原配方，目录、预览和后续编辑直接复用这份候选。
            let structure = candidate.structure_snapshot()?;
            let file = MountedFile::from_structure(&root.join(&path), &structure, cancel.unwrap_or(&AtomicBool::new(false)))?;
            let rewrite = structure.requires_self_contained_preview();
            changed_bytes = changed_bytes.saturating_add(structure.draft_heap_bytes());
            let data = Arc::new(SourceData::Geometry {
                document: candidate,
                baseline: baseline.as_ref().unwrap_or(&previous).clone(),
                base_bytes: input.base_bytes().clone(),
                encoded: OnceLock::new(),
            });
            // 内存版本仅在本进程内比较。磁盘和外链仍由冻结快照核实，保存时才计算文件摘要。
            static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);
            let revision = NEXT_VERSION.fetch_add(1, Ordering::Relaxed);
            (data, format!("geometry:{revision}"), file, rewrite)
        } else {
            // 跨文件迁移和目录操作需要完整字节。
            let base = input.encoded_bytes(&external)?;
            let bytes = document.encode()?;
            check_edit_cancel(cancel)?;
            if bytes == *base { return Ok(()); }
            // 替换文件不能悄悄引入尚未冻结的 URI，也不能在编辑时重读另一代资源。
            let rewrite = external.open_document(bytes.clone())?.requires_self_contained_preview();
            // 非几何结构事务同样不能悄悄破坏同文件的作者配方或未知数据块。
            feathrise_scene_content::verify_scene_author_geometry_preserved(&base, &bytes)?;
            changed_bytes = changed_bytes.saturating_add(bytes.capacity());
            let file = if cleanup.is_some() { MountedFile::from_scene_bytes(&root.join(&path), &bytes)? }
                else { MountedFile::from_bytes(&root.join(&path), &bytes)? };
            if materials && cleanup.is_some() {
                // 只在后台比较这次清理实际改变的原生绑定。场景历史仍持有保存前的网格号和材质号。
                let old = feathrise_scene_content::read_scene_placements(&base, &path)?;
                let new = feathrise_scene_content::read_scene_placements(&bytes, &path)?;
                if old.placements.len() != new.placements.len() { return Err("清理材质改变了场景摆放数量".into()); }
                for (old, new) in old.placements.into_iter().zip(new.placements) {
                    if old.id != new.id { return Err("清理材质改变了场景对象身份".into()); }
                    if old.asset_target != new.asset_target {
                        Arc::make_mut(&mut material_changes).entry(old.id)
                            .and_modify(|pair| pair.1 = new.asset_target.clone())
                            .or_insert((old.asset_target, new.asset_target));
                    }
                }
            }
            let hash = source_content_hash(&bytes_hash(&bytes), &external);
            (SourceData::file(Arc::new(bytes)), hash, file, rewrite)
        };
        check_edit_cancel(cancel)?;
        let cleanup = cleanup.as_ref().map(|(main, count)| Arc::new(MainFileCleanup {
            before: main.clone(), after: main.after_cleanup(file.clone()), count: *count,
        }));
        // 清单与草稿共用历史，切换选择、撤销或新增同源实例都能重放。
        let projection = old_version.map(|v| v.geometry_projection.clone()).unwrap_or_default();
        let projection = if cleanup.is_some() || materials { projection } else { projection.after_edit(mesh_node) };
        let edited = (path == source_path && (mesh_node.is_some() || before.scene(&path).is_some()))
            .then_some(original_address.as_ref()).flatten();
        let original_scene_meshes = SourceGlbVersion::original_meshes_after(old_version, edited, &file);
        let surface = old_version.and_then(|v| v.surface.clone());
        next.insert(path, SourceGlbVersion {
            surface, mounted_surface: old_version.and_then(|v| v.mounted_surface.clone()),
            cleanup, material_changes, file, original_hash, content_hash, data,
            original, external, preview_requires_rewrite, original_node_poses,
            original_scene_meshes, geometry_projection: projection,
        });
        Ok(())
    };
    match operation {
        SourceGlbOperation::CleanLoosePlacements(_) | SourceGlbOperation::CleanUnusedMaterials(_) => {} // 目录与几何投影在发布时一起采用。
        SourceGlbOperation::PreparedMesh(_) => return Err("场景网格候选必须异步复核后提交".into()),
        SourceGlbOperation::Rename { name, expected_hash } => {
            if expected_hash.is_some_and(|hash| hash != content_hash) {
                return Err("源 GLB 已改变，请使用更新后的属性修改名称".into());
            }
            let node = source.node(&document)?;
            if document.node(node)?.name == name {
                return Ok(None);
            }
            document.rename_node(node, &name)?;
        }
        SourceGlbOperation::Folder(name) => {
            document.create_folder(source.parent(&document)?, &name)?;
        }
        SourceGlbOperation::DeleteFolder => {
            document.remove_empty_folder(source.node(&document)?)?;
        }
        SourceGlbOperation::AddPrimitive { shape, world_center } => {
            verify_mesh_source_for_node(&document, baseline.as_deref(), None)?;
            // 有世界坐标的平面按本次引用换算，立方体直接以所有引用共享的本地原点创建。
            let local = world_center.map_or(Vec3::ZERO, |center| source.world.inverse().transform_point3(center));
            if !local.is_finite() || source.node.is_some() {
                return Err("请在有有效场景变换的完整 GLB 行新建网格".into());
            }
            let parent = source.parent(&document)?;
            append_primitive(&mut document, parent, shape, local)?;
        }
        SourceGlbOperation::ApplyTransform { expected_hash, remaining } => {
            if expected_hash != content_hash { return Err("源 GLB 已改变，请重新选择要应用的变换".into()); }
            verify_mesh_source_for_node(&document, baseline.as_deref(), None)?;
            let node = source.node(&document)?;
            if document.node_transform(node)?.translation != remaining.translation
                && matches!(SourceMeshProperties::read(&document, node)?.height,
                    Some(SourceMeshHeight::FollowTerrain { .. } | SourceMeshHeight::SnapToGround))
            {
                return Err("请先将此网格设为固定高度，再应用位置".into());
            }
            let children = document.node(node)?.children;
            if !document.bake_mesh_transform(node, remaining)? { return Ok(None); }
            // 变换归零后的数据必须与新几何一并采用，不能用旧顶点预览归零后的姿态。
            let poses = Arc::make_mut(&mut source_poses);
            for index in std::iter::once(node).chain(children) { poses.insert(index, None); }
        }
        operation @ (SourceGlbOperation::MeshPositions { .. } | SourceGlbOperation::MeshTopology { .. }) => {
            let (hash, mesh, change) = match operation {
                SourceGlbOperation::MeshPositions { expected_hash, expected_mesh, edits } =>
                    (expected_hash, expected_mesh, NativeChange::Positions(edits)),
                SourceGlbOperation::MeshTopology { expected_hash, expected_mesh, edits } =>
                    (expected_hash, expected_mesh, NativeChange::Topology(edits)),
                _ => unreachable!(),
            };
            let node = checked_mesh_node(&document, baseline.as_deref(), &source, &hash, content_hash, cancel)?;
            let Some(candidate) = change.edit_document(&input, node, mesh, false, cancel.unwrap_or(&AtomicBool::new(false)))?
                else { return Ok(None); };
            geometry = Some((node, candidate));
        }
        #[cfg(test)]
        SourceGlbOperation::ReplaceBytes { expected_hash, bytes } => {
            // 修权等来源先从同一完整草稿编码，再以原节点及内容版本确认，不能覆盖其他编辑。
            if expected_hash != content_hash {
                return Err("源 GLB 草稿已改变，请重新开始编辑".into());
            }
            source.node(&document)?;
            if *bytes == *loaded.data.encoded_bytes(&loaded.external)? { return Ok(None); }
            verify_mesh_source_for_node(&document, baseline.as_deref(), None)?;
            let replacement = loaded.external.open_structure(&bytes)?;
            let mut replacement_target = source.clone();
            if before.scene(&source.path).is_some() && let Some(node) = &mut replacement_target.node {
                node.mesh = None; // 权重写时复制可换 mesh，但节点路径和索引仍须相同。
            }
            replacement_target.node(&replacement)?;
            document = replacement;
        }
        SourceGlbOperation::NodeEdit { expected_hash, pose, properties } => {
            // 数值与模式来自完整节点快照。版本冲突时保留外部或较新的草稿，等面板重读后重试。
            if expected_hash != content_hash {
                return Err("源 GLB 在读取属性后已变化，请使用更新后的属性重新编辑".into());
            }
            let node = source.node(&document)?;
            let mut changed = false;
            if let Some(pose) = pose && let previous = document.node_transform(node)? && previous != pose {
                document.set_node_transform(node, pose)?;
                // 只为真正写过 TRS 的节点保留源姿势，视口用这个差量叠加已经算出的贴地姿态。
                let poses = Arc::make_mut(&mut source_poses);
                if *poses.entry(node).or_insert(Some(previous)) == Some(pose) {
                    poses.remove(&node);
                }
                changed = true;
            }
            if let Some(properties) = properties {
                if document.node(node)?.mesh.is_none() {
                    return Err("请选择源 GLB 内的网格".into());
                }
                if SourceMeshProperties::read(&document, node)? != properties {
                    properties.write(&mut document, node)?;
                    changed = true;
                }
            }
            if !changed {
                return Ok(None);
            }
        }
        SourceGlbOperation::Move(destination) => {
            let node = source.node(&document)?;
            if source.path == destination.path {
                let parent = destination.for_version(&document, before)?.parent(&document)?;
                if document
                    .children(parent)?
                    .iter()
                    .any(|child| child.index == node)
                {
                    return Ok(None);
                }
                document.move_node(node, parent)?;
            } else {
                let target_source = target.ok_or("目标 GLB 的冻结快照缺失")?;
                let mut target = Arc::unwrap_or_clone(target_source.structure()?);
                // 跨文件迁移会重建两边的网格和二进制，须同时保护两份场景作者配方。
                verify_mesh_source_for_node(&document, baseline.as_deref(), None)?;
                verify_mesh_source_for_node(&target, target_baseline.as_deref(), None)?;
                let parent = destination.for_version(&target, before)?.parent(&target)?;
                let basis = destination.world.inverse() * source.world;
                if !basis.is_finite() {
                    return Err("目标 GLB 的场景变换不可逆".into());
                }
                document.transfer_node_to_in_space(node, &mut target, parent, basis)?;
                let target_poses = original_poses(&destination.path);
                store(destination.path, target, target_source, target_poses, None)?;
            }
        }
    }
    store(source.path, document, loaded, source_poses, geometry)?;
    Ok((changed_bytes > 0).then(|| (SourceGlbEdits(Arc::new(next), before.1.clone()), changed_bytes)))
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

pub(crate) fn verify_source_hash(path: &Path, expected: &str) -> Result<(), String> {
    if file_hash(path)? != expected {
        return Err(format!(
            "源 GLB 已在外部修改，请重开后再编辑：{}",
            path.display()
        ));
    }
    Ok(())
}

// 测试直接等待同一后台流程，生产帧和任务不会同步阻塞线程。
#[cfg(test)]
pub(crate) fn freeze_source(root: &Path, draft: &SourceGlbEdits, relative: &str)
    -> Result<(Arc<Vec<u8>>, String, GlbExternalSnapshot), String>
{
    bevy::tasks::block_on(freeze_source_async(root, draft, relative))
}

#[cfg(test)]
pub(crate) fn freeze_bytes(root: &Path, draft: &SourceGlbEdits, relative: &str)
    -> Result<(Arc<Vec<u8>>, String), String>
{
    let (bytes, hash, _) = bevy::tasks::block_on(freeze_source_async(root, draft, relative))?;
    Ok((bytes, hash))
}

#[cfg(test)]
pub(crate) fn read_node(root: &Path, target: &SourceGlbTarget, draft: &SourceGlbEdits)
    -> Result<(Transform, Mat4, SourceMeshProperties, Option<feathrise_editor_animation_model::data::MeshGeometry>, String), String>
{
    bevy::tasks::block_on(read_node_async(root, target, draft))
}

#[cfg(test)]
pub(crate) fn read_mesh(root: &Path, target: &SourceGlbTarget, draft: &SourceGlbEdits)
    -> Result<(usize, Vec<(Vec<Vec3>, Vec<u32>)>, String), String>
{
    let cancel = AtomicBool::new(false);
    let (source, document, node) = bevy::tasks::block_on(open_mesh_document(root, target, draft, &cancel))?;
    let (mesh, primitives, _, _) = document.inspect_structure(|s| read_editable_geometry(s, node, &cancel))?;
    Ok((mesh, primitives, source.content_hash))
}

#[cfg(test)]
pub(crate) fn edit(root: &Path, before: &SourceGlbEdits, source: SourceGlbTarget, operation: SourceGlbOperation)
    -> Result<Option<(SourceGlbEdits, usize)>, String>
{
    bevy::tasks::block_on(edit_async(root, before, source, operation))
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
    fn scene_draft_preview_normalizes_binary_data_uri_without_changing_source() {
        let root = std::env::temp_dir().canonicalize().unwrap();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let relative = format!("feathrise-percent-{}-{nonce}.glb", std::process::id());
        let path = root.join(&relative);
        struct TempFile(PathBuf);
        impl Drop for TempFile { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
        let _temp = TempFile(path.clone());
        let mut json = serde_json::to_vec(&json!({
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "Mesh"}],
            "buffers": [{"byteLength": 2, "uri": "data:application/octet-stream,%FF%00"}],
            "images": [{"uri": "data:image/png,%89PNG%0D%0A%1A%0A%FF"}]
        })).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut original = b"glTF".to_vec();
        original.extend(2_u32.to_le_bytes());
        original.extend((20 + json.len() as u32).to_le_bytes());
        original.extend((json.len() as u32).to_le_bytes());
        original.extend(b"JSON");
        original.extend(json);
        std::fs::write(&path, &original).unwrap();
        let target = SourceGlbTarget { path: relative.clone(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 0, path: vec!["Mesh".into()].into(), mesh: None }) };
        let (draft, _) = edit(&root, &SourceGlbEdits::default(), target,
            SourceGlbOperation::Rename { name: "Changed".into(), expected_hash: None }).unwrap().unwrap();
        let version = draft.version(&relative).unwrap();
        let preview = version.preview_bytes().unwrap();
        let gltf = bevy::gltf::gltf::Gltf::from_slice(&preview).unwrap();
        assert!(matches!(gltf.buffers().next().unwrap().source(),
            bevy::gltf::gltf::buffer::Source::Uri("data:application/octet-stream;base64,/wA=")));
        assert!(matches!(gltf.images().next().unwrap().source(),
            bevy::gltf::gltf::image::Source::Uri { uri: "data:image/png;base64,iVBORw0KGgr/", .. }));
        let bytes = version.encoded_bytes().unwrap();
        let raw = bevy::gltf::gltf::binary::Glb::from_slice(&bytes).unwrap();
        let raw: serde_json::Value = serde_json::from_slice(&raw.json).unwrap();
        assert_eq!(raw["buffers"][0]["uri"], "data:application/octet-stream,%FF%00");
        assert_eq!(raw["images"][0]["uri"], "data:image/png,%89PNG%0D%0A%1A%0A%FF");
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn mixed_scene_native_node_edit_keeps_author_recipe_and_disk_baseline() {
        let placements = ["author", "native"].into_iter().map(|id| json!({
            "id":id, "asset_target":{"kind":"cuboid", "size_mm":[1000,1000,1000],
                "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
            "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
        })).collect::<Vec<_>>();
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version":SCENE_SCHEMA_VERSION, "scene_id":"SCENE-mixed", "placements":placements
        })).unwrap();
        let bytes = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
        let mut document = GlbStructure::from_bytes(&bytes).unwrap();
        document.set_node_extra(2, "feathrise_builtin", None).unwrap();
        document.set_node_extra(2, "feathrise_builtin_mesh", None).unwrap();
        let original = document.encode().unwrap();
        let root = std::env::temp_dir().canonicalize().unwrap();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let relative = format!("feathrise-mixed-{}-{nonce}.glb", std::process::id());
        let path = root.join(&relative);
        struct TempFile(PathBuf);
        impl Drop for TempFile { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
        let _temp = TempFile(path.clone());
        std::fs::write(&path, &original).unwrap();

        let mesh = document.node(2).unwrap().mesh.unwrap();
        let target = SourceGlbTarget { path: relative.clone(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 2, path: document.node_path_in_scene(0, 2).unwrap().into(),
                mesh: Some(mesh as u32) }) };
        let draft = SourceGlbEdits::default();
        let (loaded_mesh, primitives, hash) = read_mesh(&root, &target, &draft).unwrap();
        assert_eq!(loaded_mesh, mesh);
        let (positions, indices) = &primitives[0];
        let mut moved = positions.clone();
        moved[0] += Vec3::Z;
        let edits = vec![SourcePrimitivePositionEdit { primitive: 0, expected_positions: positions.clone().into(),
            expected_indices: indices.clone().into(), positions: moved.clone().into(), local_linear: bevy::prelude::Mat3::IDENTITY,
            affected: vec![0].into(), mirrored: Default::default(), weighted: Default::default() }].into();
        let (next, changed_bytes) = edit(&root, &draft, target.clone(), SourceGlbOperation::MeshPositions {
            expected_hash: hash, expected_mesh: mesh, edits,
        }).unwrap().unwrap();
        assert_eq!(next.version(&relative).unwrap().geometry_projection,
            SourceGlbGeometryProjection::Geometry { changed_nodes: Arc::new(BTreeSet::from([2])) });
        assert!(draft.version(&relative).is_none(), "旧版本必须继续表示磁盘基线");
        assert!(next.version(&relative).unwrap().has_deferred_geometry(), "混合场景的原生几何也应留在内存中");
        let updated = &next.version(&relative).unwrap().encoded_bytes().unwrap();
        assert!(Arc::ptr_eq(updated, &next.version(&relative).unwrap().preview_bytes().unwrap()));
        let before = feathrise_scene_content::read_scene_placements(&original, "scene.glb").unwrap();
        let after = feathrise_scene_content::read_scene_placements(updated, "scene.glb").unwrap();
        assert_eq!(before.placements[0], after.placements[0]);
        assert!(after.placements[0].asset_target.is_builtin_mesh());
        assert_eq!(GlbStructure::from_bytes(updated).unwrap().primitive_geometry(2, 0).unwrap().0, moved);
        assert_eq!(std::fs::read(&path).unwrap(), original, "确认草稿不能提前写盘");

        // 确认采用显示候选的同一 Arc；旧草稿、节点或外部文件发生变化时必须拒绝。
        let prepared = PreparedSceneMeshEdit { before: draft.clone(), after: next.clone(),
            source: target.clone(), bytes: changed_bytes };
        let (adopted, adopted_bytes) = edit(&root, &draft, target.clone(),
            SourceGlbOperation::PreparedMesh(prepared.clone())).unwrap().unwrap();
        assert!(adopted.verify_current(&next).is_ok());
        assert_eq!(adopted_bytes, changed_bytes);

        // 真实目录重建会生成不同令牌；磁盘与节点仍相同时，已确认结果必须进入原草稿。
        let glb = bevy::gltf::gltf::binary::Glb::from_slice(&original).unwrap();
        let index = || Arc::new(crate::ui::gltf_browser::content::decode(
            &glb.json, &std::sync::atomic::AtomicBool::new(false)).unwrap());
        let indexed_path = |index: Arc<crate::ui::gltf_browser::content::Index>| {
            let raw = index.node_row(2).unwrap();
            SourceNodePath::Indexed { index, raw, identity: Arc::new(()) }
        };
        let mut old_directory = target.clone();
        let mut new_directory = target.clone();
        old_directory.node.as_mut().unwrap().path = indexed_path(index());
        new_directory.node.as_mut().unwrap().path = indexed_path(index());
        let original_path = document.node_path_in_scene(0, 2).unwrap();
        assert!(old_directory.node.as_ref().unwrap().path.matches_path(&original_path));
        assert!(new_directory.node.as_ref().unwrap().path.matches_path(&original_path));
        assert!(!old_directory.same_address(&new_directory));
        let mut confirmed = prepared.clone();
        confirmed.source = old_directory;
        let (rebound, _) = edit(&root, &draft, new_directory.clone(),
            SourceGlbOperation::PreparedMesh(confirmed.clone())).unwrap().unwrap();
        assert!(rebound.verify_current(&next).is_ok(), "必须沿用用户已经看到的同一未保存作者版本");
        assert_eq!(std::fs::read(&path).unwrap(), original, "目录重建不能提前保存磁盘文件");
        new_directory.node.as_mut().unwrap().index = 1;
        assert!(edit(&root, &draft, new_directory, SourceGlbOperation::PreparedMesh(confirmed)).is_err());

        let stale = SourceGlbEdits(Arc::new(BTreeMap::new()), None);
        assert!(edit(&root, &stale, target.clone(), SourceGlbOperation::PreparedMesh(prepared.clone())).is_err());
        let mut other = target.clone();
        other.world = Mat4::from_translation(Vec3::X);
        assert!(edit(&root, &draft, other, SourceGlbOperation::PreparedMesh(prepared.clone())).is_err());
        std::fs::write(&path, b"external change").unwrap();
        assert!(edit(&root, &draft, target, SourceGlbOperation::PreparedMesh(prepared)).is_err());
        std::fs::write(&path, &original).unwrap();

        let target = SourceGlbTarget { path: relative, world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 1, path: document.node_path_in_scene(0, 1).unwrap().into(),
                mesh: Some(document.node(1).unwrap().mesh.unwrap() as u32) }) };
        assert!(read_mesh(&root, &target, &draft).unwrap_err().contains("作者网格"));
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
        let version = SourceGlbVersion {
            mounted_surface: None,
            surface: None, cleanup: None, material_changes: Arc::default(),
            original_hash: bytes_hash(&original), content_hash: bytes_hash(&bytes),
            original: OriginalGlb { bytes: Arc::new(original.clone()), canonical: path.canonicalize().unwrap() },
            external: bevy::tasks::block_on(GlbExternalSnapshot::capture_async(&path, Arc::new(original.clone()))).unwrap(),
            preview_requires_rewrite: false,
            file: crate::ui::gltf_browser::mounted::MountedFile::from_bytes(&path, &bytes).unwrap(),
            data: SourceData::file(Arc::new(bytes)), original_node_poses: Arc::default(), original_scene_meshes: Arc::default(),
            geometry_projection: SourceGlbGeometryProjection::NeedsReload,
        };
        let draft = SourceGlbEdits(Arc::new(BTreeMap::from([(relative.clone(), version)])), None);
        let baseline = bevy::tasks::block_on(load_mesh_baseline(&root, &relative, &draft)).unwrap();
        assert!(verify_mesh_source_for_node(&document, baseline.as_deref(), None).unwrap_err().contains("作者网格"));
        std::fs::write(&path, b"external change").unwrap();
        assert!(bevy::tasks::block_on(load_mesh_baseline(&root, &relative, &draft)).err().unwrap().contains("外部修改"));
    }
}
