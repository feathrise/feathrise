//! 完整 GLB 草稿复用普通 Scene0 加载和扫描，隐藏候选整代就绪后才切换唯一画布。

use bevy::{
    asset::io::{embedded::EmbeddedAssetRegistry, memory::Data},
    camera::{primitives::Aabb, visibility::VisibilitySystems},
    gltf::{Gltf, GltfAssetLabel, gltf},
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready},
    world_serialization::{WorldAsset, WorldInstanceReady},
};
use crate::authoring::mesh_edit::MeshEditState;
use feathrise_editor_animation_model::{
    assembly::AnimationSystems,
    data::AnimationDocument,
    host::AnimationHost,
    resources::{AnimationEditorState, BindingState},
    types::EmbeddedNodeIndex,
};
use std::{path::PathBuf, sync::Arc};

use super::{model, subassets, types::*};

#[derive(Clone)]
struct Version {
    document: Arc<AnimationDocument>,
    path: String,
    tab: u64,
    root: Entity,
    generation: u64,
}

impl Version {
    fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.document, &other.document) && self.path == other.path
            && self.tab == other.tab && self.root == other.root && self.generation == other.generation
    }
}

struct Candidate {
    version: Version,
    path: PathBuf,
    root: Entity,
    world: Handle<WorldAsset>,
    model: AssetPreviewModelSession,
    scan: Option<AssetPreviewBoundsScan>,
    reveal: bool,
}

struct ActiveProjection {
    root: Entity,
    path: PathBuf,
    source_gltf: Handle<Gltf>,
}


/// 每次只保留一次换代产生的对象；后台尚未回收时暂缓下一次换代。
#[derive(Default)]
struct RetiredProjection {
    data: Option<Data>,
    bytes: Option<Vec<u8>>,
    candidate: Option<Candidate>,
    model: Option<AssetPreviewModelSession>,
    content: Option<AssetPreviewContent>,
    document: Option<DisplayedModelDocument>,
    modeling_surface: Option<DisplayedModelingBase>,
    modeling_failure: Option<FailedModelingBase>,
    gesture: Option<DisplayedModelGesture>,
    receipt: Option<ModelGestureReceipt>,
    scans: Vec<AssetPreviewBoundsScan>,
    version: Option<Version>,
}

impl RetiredProjection {
    fn release(self) {
        drop((self.data, self.bytes, self.candidate, self.model, self.content,
            self.document, self.modeling_surface, self.modeling_failure, self.gesture, self.receipt, self.scans, self.version));
    }
}

#[derive(Resource, Default)]
pub(crate) struct DraftProjection {
    serial: u64,
    task: Option<(Version, Task<Result<Option<Vec<u8>>, String>>)>,
    candidate: Option<Candidate>,
    active: Option<ActiveProjection>,
    failed: Option<Version>,
    retired: Option<RetiredProjection>,
    retire_task: Option<Task<()>>,
}

impl DraftProjection {
    pub(super) fn retirement_busy(&self) -> bool { self.retired.is_some() }

    /// 失败只属于冻结的文档及模型实例；旧状态文案不能终止其他事务的预览。
    pub(crate) fn failed_document(&self, document: &Arc<AnimationDocument>, path: &str,
        tab: u64, root: Entity, generation: u64) -> bool {
        self.failed.as_ref().is_some_and(|failed| Arc::ptr_eq(&failed.document, document)
            && failed.path == path && failed.tab == tab && failed.root == root && failed.generation == generation)
    }

    /// 切标签同样把旧目录、扫描和文档移交后台，避免在输入帧析构规模相关数据。
    pub(super) fn retire_preview(&mut self, preview: &mut AssetPreviewState) {
        preview.modeling_surface_active = false;
        if preview.model.is_none() && preview.bounds_scan.is_none() && preview.displayed_document.is_none()
            && preview.modeling_surface.is_none() && preview.modeling_surface_failure.is_none()
            && preview.displayed_gesture.is_none() && preview.gesture_receipt.is_none() { return; }
        debug_assert!(self.retired.is_none());
        self.retired = Some(RetiredProjection {
            model: preview.model.take(),
            document: preview.displayed_document.take(),
            modeling_surface: preview.modeling_surface.take(),
            modeling_failure: preview.modeling_surface_failure.take(),
            gesture: preview.displayed_gesture.take(),
            receipt: preview.gesture_receipt.take(),
            scans: preview.bounds_scan.take().into_iter().collect(),
            content: Some(std::mem::take(&mut preview.content)),
            ..default()
        });
    }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<DraftProjection>()
        .add_observer(world_ready)
        .add_systems(Update, watch_source
            .before(AnimationSystems::Drive)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, prepare
            .after(super::loading::sync_asset_preview_selection)
            .after(super::surface_projection::prepare)
            .after(AnimationSystems::Drive)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(PostUpdate, scan
            .after(VisibilitySystems::CalculateBounds)
            .after(VisibilitySystems::VisibilityPropagate))
        .add_systems(PostUpdate, adopt.before(VisibilitySystems::VisibilityPropagate));
}

/// 候选使用临时资产路径，仍须保留源 GLB 句柄观察磁盘换代。
fn watch_source(
    mut events: feathrise_scene_core::residency::ResidentAssetEventReader<Gltf>,
    projection: Res<DraftProjection>,
    mut preview: ResMut<AssetPreviewState>,
    mut editor: ResMut<AnimationEditorState>,
    host: Res<AnimationHost>,
) {
    let source = projection.active.as_ref().filter(|active| preview.modeling_base().is_some_and(|(_, root)| root == active.root));
    let overflow = events.len() > 128;
    let changed = events.read().take(128).any(|event| match event {
        AssetEvent::Modified { id } | AssetEvent::Removed { id } => {
            source.is_some_and(|active| active.source_gltf.id() == *id)
        }
        _ => false,
    });
    events.clear();
    if source.is_none() || (!overflow && !changed) { return; }
    let Some(path) = preview.selected_path.as_ref().map(|path| host.asset_root().join(path)) else { return; };
    if editor.active.as_deref() != Some(path.as_path()) { return; }
    if let Some(session) = editor.current_mut() {
        session.source_changed = true;
        session.external_change_confirmed = false;
        if let Some(displayed) = preview.displayed_document.as_mut() { displayed.valid = false; }
        preview.status = "源文件已更新，正在核对磁盘版本".into();
    }
}

fn wanted(preview: &AssetPreviewState, workspace: &AssetPreviewWorkspace,
    editor: &AnimationEditorState, host: &AnimationHost) -> Option<Version> {
    let tab = workspace.expanded.as_ref().filter(|tab| workspace.central_active
        && preview.selected_path.as_deref() == Some(tab.path.as_str()))?;
    if preview.is_embedded() || preview.external_preview.is_some() || editor.rig_preview.is_some()
        || editor.active.as_deref() != Some(host.asset_root().join(&tab.path).as_path())
        || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
    { return None; }
    let session = editor.current().filter(|session| !session.source_changed)?;
    let (model, root) = preview.modeling_base()?;
    if model.target != AssetPreviewModelTarget::Scene0 { return None; }
    Some(Version { document: session.document.clone(), path: tab.path.clone(), tab: tab.id,
        root, generation: model.generation })
}

fn discard_candidate(projection: &mut DraftProjection, registry: &EmbeddedAssetRegistry, commands: &mut Commands, failed: bool) {
    if projection.retired.is_some() { return; }
    if let Some(candidate) = projection.candidate.take() {
        commands.entity(candidate.root).try_insert((Visibility::Hidden, AssetPreviewRetiredRoot));
        let version = failed.then(|| projection.failed.replace(candidate.version.clone())).flatten();
        projection.retired = Some(RetiredProjection {
            data: registry.remove_asset(&candidate.path), candidate: Some(candidate), version,
            ..default()
        });
    }
}

/// 源文档与编码都在唯一后台槽冻结；旧画面在新资源失败或过期时保持完整可见。
fn prepare(
    mut commands: Commands,
    server: Res<AssetServer>,
    registry: Res<EmbeddedAssetRegistry>,
    mut preview: ResMut<AssetPreviewState>,
    workspace: Res<AssetPreviewWorkspace>,
    editor: Res<AnimationEditorState>,
    host: Res<AnimationHost>,
    mesh: Option<Res<MeshEditState>>,
    surface: Res<super::surface_projection::SurfaceProjection>,
    mut projection: ResMut<DraftProjection>,
) {
    if projection.retire_task.as_mut().is_some_and(|task| check_ready(task).is_some()) {
        projection.retire_task = None;
    }
    if projection.retire_task.is_none() && let Some(retired) = projection.retired.take() {
        projection.retire_task = Some(IoTaskPool::get().spawn(async move { retired.release(); }));
    }
    if projection.retired.is_some() { return; }
    if projection.active.as_ref().is_some_and(|active| preview.modeling_base().is_none_or(|(_, root)| root != active.root)) {
        let active = projection.active.take().expect("已确认当前草稿来源");
        projection.retired = Some(RetiredProjection { data: registry.remove_asset(&active.path), ..default() });
        return;
    }
    // 临时表面保持原节点和文档根，手势完成前不能采用新的完整根。
    if !surface.quiescent() || editor.mesh_geometry_transition.is_some()
        || mesh.as_deref().and_then(MeshEditState::native_surface_candidate).is_some() { return; }
    let wanted = wanted(&preview, &workspace, &editor, &host);
    if projection.candidate.as_ref().is_some_and(|candidate| {
        wanted.as_ref().is_none_or(|wanted| !candidate.version.matches(wanted))
    }) {
        discard_candidate(&mut projection, &registry, &mut commands, false);
        return;
    }
    if let Some(result) = projection.task.as_mut().and_then(|(_, task)| check_ready(task)) {
        let (version, _) = projection.task.take().expect("刚完成的草稿任务");
        if wanted.as_ref().is_some_and(|wanted| version.matches(wanted)) {
            match result {
                Ok(Some(bytes)) => {
                    projection.serial = projection.serial.wrapping_add(1).max(1);
                    let uri = format!("embedded://feathrise/glb-draft/{}/model.glb", projection.serial);
                    let path = PathBuf::from(format!("feathrise/glb-draft/{}/model.glb", projection.serial));
                    registry.insert_asset(path.clone(), &path, bytes);
                    let gltf: Handle<Gltf> = server.load(uri.clone());
                    let world: Handle<WorldAsset> = server.load(GltfAssetLabel::Scene(0).from_asset(uri.clone()));
                    let root = model::spawn_scene0(&mut commands, &uri, world.clone());
                    projection.candidate = Some(Candidate {
                        model: AssetPreviewModelSession::new(version.generation, gltf),
                        version, path, root, world, scan: None, reveal: false,
                    });
                }
                Ok(None) => unreachable!("完整文档编码始终有字节"),
                Err(error) => {
                    warn!("GLB 草稿完整预览未采用：{error}");
                    preview.status = format!("草稿预览未更新：{error}");
                    let old = projection.failed.replace(version);
                    if old.is_some() { projection.retired = Some(RetiredProjection { version: old, ..default() }); }
                }
            }
        } else if let Ok(Some(bytes)) = result {
            projection.retired = Some(RetiredProjection { bytes: Some(bytes), version: Some(version), ..default() });
        } else {
            projection.retired = Some(RetiredProjection { version: Some(version), ..default() });
        }
    }
    if projection.retired.is_some() { return; }
    let Some(version) = wanted else { return; };
    if projection.task.is_some() || projection.candidate.is_some()
        || projection.failed.as_ref().is_some_and(|failed| failed.matches(&version))
        || surface.blocks_document(&version.document, version.root, version.generation)
        || preview.modeling_base_document(&version.document).is_some()
    { return; }
    let document = version.document.clone();
    projection.task = Some((version, AsyncComputeTaskPool::get().spawn(async move {
        encode_self_contained(&document).map(Some)
    })));
}

fn encode_self_contained(document: &AnimationDocument) -> Result<Vec<u8>, String> {
    // 临时显示版本使用文档已有的冻结外链，作者文件本身仍保留原 URI。
    check_self_contained(document.encode_self_contained_preview()?)
}

pub(super) fn check_self_contained(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let gltf = gltf::Gltf::from_slice(&bytes).map_err(|error| format!("无法读取草稿 GLB：{error}"))?;
    let external_buffer = gltf.buffers().any(|buffer| matches!(buffer.source(), gltf::buffer::Source::Uri(uri) if !uri.starts_with("data:")));
    let external_image = gltf.images().any(|image| matches!(image.source(), gltf::image::Source::Uri { uri, .. } if !uri.starts_with("data:")));
    if external_buffer || external_image {
        return Err("GLB 草稿包含外链资源，当前画面保留原版本，等待按原文件来源解析".into());
    }
    Ok(bytes)
}

fn world_ready(event: On<WorldInstanceReady>, mut projection: ResMut<DraftProjection>) {
    let Some(candidate) = projection.candidate.as_mut().filter(|candidate| candidate.root == event.entity) else { return; };
    candidate.model.scene_ready = true;
    candidate.scan = Some(AssetPreviewBoundsScan::new(event.entity));
}

fn scan(
    mut commands: Commands,
    server: Res<AssetServer>,
    registry: Res<EmbeddedAssetRegistry>,
    mut preview: ResMut<AssetPreviewState>,
    mut projection: ResMut<DraftProjection>,
    children: Query<&Children>,
    nodes: Query<&EmbeddedNodeIndex>,
    bounds: Query<(&GlobalTransform, &Aabb, &Mesh3d, Option<&ChildOf>, Option<&Transform>)>,
    mut cameras: Query<&mut Camera, Without<AssetPreviewCamera>>,
) {
    let Some(candidate) = projection.candidate.as_mut() else { return; };
    let ready = subassets::asset_ready(&server, candidate.model.catalog.gltf.id().untyped(), "GLB 草稿");
    if let Err(error) = ready {
        warn!("GLB 草稿完整预览未采用：{error}");
        preview.status = format!("草稿预览未更新：{error}");
        discard_candidate(&mut projection, &registry, &mut commands, true);
        return;
    }
    if !ready.unwrap_or(false) || candidate.reveal { return; }
    let Some(scan) = candidate.scan.as_mut() else { return; };
    model::scan_model_bounds(&mut commands, scan, &mut candidate.model, &children, &nodes, &bounds, &mut cameras);
    if !scan.pending.is_empty() { return; }
    if !scan.has_bounds() || scan.mesh_count == 0 {
        preview.status = "草稿预览未更新：Scene0 没有可显示的网格".into();
        discard_candidate(&mut projection, &registry, &mut commands, true);
        return;
    }
    candidate.model.scene_bounds = Some(AssetPreviewModelBounds { minimum: scan.minimum, maximum: scan.maximum });
    candidate.model.scene_mesh_count = scan.mesh_count;
    candidate.reveal = true; // 延迟到下一帧，使隔离层命令先落地。
}

/// 与原预览相同，在可见性传播前一次切换整根和版本；动画双容器按新 Scene 句柄重新绑定。
fn adopt(
    mut commands: Commands,
    registry: Res<EmbeddedAssetRegistry>,
    mut preview: ResMut<AssetPreviewState>,
    workspace: Res<AssetPreviewWorkspace>,
    mut editor: ResMut<AnimationEditorState>,
    host: Res<AnimationHost>,
    mut binding: Option<ResMut<BindingState>>,
    mut visibility: Query<&mut Visibility>,
    surface: Res<super::surface_projection::SurfaceProjection>,
    mut projection: ResMut<DraftProjection>,
) {
    let Some(candidate) = projection.candidate.as_ref().filter(|candidate| candidate.reveal) else { return; };
    // 手势表面正在使用原节点时，不能让完整文档候选抢先替换该根。
    if projection.retired.is_some() || !surface.quiescent() { return; }
    if wanted(&preview, &workspace, &editor, &host)
        .is_none_or(|version| !candidate.version.matches(&version)) { return; }
    let Some(visible_root) = preview.scene_root() else { return; };
    let Ok([mut old, mut next]) = visibility.get_many_mut([visible_root, candidate.root]) else { return; };
    *old = Visibility::Hidden;
    *next = Visibility::Inherited;
    drop((old, next));
    if let Some(binding) = binding.as_mut() {
        for root in binding.banks.iter().filter_map(|bank| bank.root) {
            if let Ok(mut value) = visibility.get_mut(root) { *value = Visibility::Hidden; }
        }
        binding.active = false;
    }
    editor.model_binding_revision = editor.model_binding_revision.wrapping_add(1);
    let mut candidate = projection.candidate.take().expect("已校验完整候选");
    commands.entity(candidate.version.root).try_insert(AssetPreviewRetiredRoot);
    let mut retired = RetiredProjection::default();
    let source_gltf = if let Some(active) = projection.active.take() {
        retired.data = registry.remove_asset(&active.path);
        active.source_gltf
    } else {
        preview.model.as_ref().expect("候选身份已经核对").catalog.gltf.clone()
    };
    projection.active = Some(ActiveProjection { root: candidate.root, path: candidate.path, source_gltf });
    preview.model_bounds = candidate.model.scene_bounds;
    retired.scans.extend(preview.bounds_scan.take());
    retired.scans.extend(candidate.scan.take());
    retired.content = Some(std::mem::replace(&mut preview.content, AssetPreviewContent::Model {
        handle: candidate.world, root: candidate.root, phase: AssetPreviewPhase::Ready,
    }));
    retired.document = preview.displayed_document.replace(DisplayedModelDocument { document: candidate.version.document,
        root: candidate.root, generation: candidate.version.generation, gltf: candidate.model.catalog.gltf.clone(), valid: true, complete_root: true });
    retired.model = preview.model.replace(candidate.model);
    preview.status = "GLB 草稿完整预览已更新".into();
    retired.version = projection.failed.take();
    projection.retired = Some(retired);
}
