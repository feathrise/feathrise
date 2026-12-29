//! 场景网格文档。内置参数只在首次有效写入时移除，外链沿用场景联合保存。
//! 与几何操作共用冻结来源、历史、显示版本及联合保存，不创建独立文件。

use super::*;
pub use feathrise_editor_animation_model::resources::MeshCommitKind;
use crate::{motion::SceneMotionDocument, tree::{main_file::MainFile, SceneObjectTarget}};
use feathrise_scene_content::ScenePlacementRecord;
#[path = "objects.rs"]
mod objects;
pub use objects::{Companion, MainMeshChange};

#[derive(Clone)]
pub struct MountedSurface {
    pub(super) data: Arc<SourceData>,
    pub(super) hash: String,
}

pub struct SurfaceState {
    pub index: usize,
    pub companion: Option<Companion>,
    pub before: ScenePlacementRecord,
    pub after: ScenePlacementRecord,
    pub before_file: Option<Arc<MainFile>>,
    pub after_file: Arc<MainFile>,
    pub nodes: BTreeMap<String, usize>,
    pub displayed: MountedSurface,
}

impl SourceGlbEdits {
    /// 几何手势会沿用上个表面快照，撤销该手势时不回退材质或对象类型。
    pub fn surface_change_since(&self, previous: &Self) -> Option<&SurfaceState> {
        let path = &self.1.as_ref()?.path;
        let surface = self.version(path)?.surface.as_ref()?;
        if previous.version(path).and_then(|v| v.surface.as_ref()).is_some_and(|old| Arc::ptr_eq(old, surface)) {
            return None;
        }
        Some(surface)
    }
}

pub struct SurfaceInput {
    pub before: SourceGlbEdits,
    pub target: Option<SourceGlbTarget>,
    pub path: String,
    pub motion: SceneMotionDocument,
    pub record: ScenePlacementRecord,
    pub object: SceneObjectTarget,
    pub index: usize,
}

pub struct SurfaceDraft {
    pub input: SurfaceInput,
    pub document: Arc<AnimationDocument>,
    pub source: SourceGlbTarget,
    pub hash: String,
    pub node: usize,
    pub frozen: FrozenSource,
}

pub fn with_native_mesh(record: &ScenePlacementRecord, changed: &ScenePlacementRecord) -> ScenePlacementRecord {
    let mut after = record.clone();
    after.asset_path = changed.asset_path.clone();
    after.asset_target = changed.asset_target.clone();
    // 主场景中的碰撞开关可能仍是未保存的摆放属性，表面事务只替换网格与材质绑定。
    if let (ScenePlacementAssetTarget::Primitive { collision: previous, .. } | ScenePlacementAssetTarget::Mesh { collision: previous, .. },
            ScenePlacementAssetTarget::Primitive { collision, .. } | ScenePlacementAssetTarget::Mesh { collision, .. })
        = (&record.asset_target, &mut after.asset_target) {
        *collision = *previous;
    }
    after
}

impl SurfaceInput {
    pub fn edits(&self) -> &SourceGlbEdits { &self.before }

    /// 主场景在首次转换后也会持有源节点地址，不能用 target 是否为空区分外链。
    pub fn main_scene(&self) -> bool { self.before.scene(&self.path).is_some() }

    /// 首次转换前，场景中的直接图元仍由原配方生成。编辑身份来自展开后的文档。
    pub fn builtin(&self) -> Option<(usize, &ScenePlacementRecord)> {
        self.record.asset_target.is_builtin_mesh().then_some((self.index, &self.record))
    }
}

impl MountedSurface {
    /// 网格手势和表面写入共用唯一修订。构造时不提前编码几何。
    pub fn new(document: Arc<AnimationDocument>, baseline: Arc<GlbStructure>) -> Self {
        static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);
        Self {
            data: Arc::new(SourceData { document, baseline: Some(baseline), encoded: OnceLock::new() }),
            hash: format!("mesh:{}", NEXT_VERSION.fetch_add(1, Ordering::Relaxed)),
        }
    }

    pub fn encoded_bytes(&self, frozen: &FrozenSource) -> Result<Arc<Vec<u8>>, String> {
        self.data.encoded_bytes(frozen.external())
    }
}

impl SurfaceDraft {
    /// 只组装待核验的内存版本。保留几何的物化基线和表面的撤销身份，不在此处读写文件。
    pub fn record_mesh(&self, displayed: MountedSurface, file: Arc<MountedFile>, state: Option<SurfaceState>,
        replace_surface: bool, preview_requires_rewrite: bool, bytes: usize) -> PreparedSceneMeshEdit {
        let input = &self.input;
        let before = &input.before;
        let frozen = &self.frozen;
        let source = &self.source;
        let path = &source.path;
        let previous = before.version(path);
        let node = self.node;
        let data = displayed.data.clone();
        let content_hash = displayed.hash.clone();
        let mut material_changes = previous.map(|v| v.material_changes.clone()).unwrap_or_default();
        let mut surface = previous.and_then(|v| v.surface.clone());
        let mut mounted_surface = previous.and_then(|v| v.mounted_surface.clone());
        let mut original_node_poses = before.original_poses(path);
        let mut geometry_projection = previous.map(|v| v.geometry_projection.clone()).unwrap_or_default().after_edit(Some(node));
        if let Some(state) = state {
            surface = Some(Arc::new(state));
            // 该对象已采用当前材质号，保存时不再重放此前的清理映射。
            if material_changes.contains_key(&input.record.id) {
                Arc::make_mut(&mut material_changes).remove(&input.record.id);
            }
        } else if replace_surface {
            mounted_surface = Some(Arc::new(displayed));
            geometry_projection = Default::default();
            // 外链完整重挂会载入整份节点姿态；不能将旧差量再次叠加。
            original_node_poses = Arc::default();
        }
        let version = SourceGlbVersion {
            cleanup: None, material_changes, surface, mounted_surface, geometry_projection,
            original_hash: frozen.original_hash.clone(), original: frozen.original.clone(), external: frozen.external.clone(),
            original_scene_meshes: SourceGlbVersion::original_meshes_after(previous, source.node.as_ref(), &file),
            original_node_poses,
            content_hash, data, file, preview_requires_rewrite,
        };
        let mut after = before.clone();
        Arc::make_mut(&mut after.0).insert(path.clone(), version);
        PreparedSceneMeshEdit { source: source.clone(), before: before.clone(), after,
            revision: input.object.revision, bytes }
    }
}
