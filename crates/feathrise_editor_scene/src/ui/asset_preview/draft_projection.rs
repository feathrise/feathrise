//! 完整 GLB 草稿复用普通 Scene0 加载和扫描，隐藏候选整代就绪后才切换唯一画布。

use bevy::{
    asset::{AssetId, io::{embedded::EmbeddedAssetRegistry, memory::Data}},
    camera::{primitives::Aabb, visibility::VisibilitySystems},
    ecs::{change_detection::DetectChanges, message::Messages},
    gltf::{Gltf, gltf},
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready},
    world_serialization::{InstanceId, WorldAsset, WorldAssetRoot, WorldInstance, WorldInstanceReady},
};
use crate::authoring::mesh_edit::MeshEditState;
use crate::ui::mesh_projection::candidate_asset::{MeshCandidateAsset, RetiredMeshCandidate};
use feathrise_editor_animation_model::{
    assembly::AnimationSystems,
    data::AnimationDocument,
    host::AnimationHost,
    resources::{AnimationEditorState, BindingState, ModelEditOwner},
    types::EmbeddedNodeIndex,
};
use std::{path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}}};
use feathrise_scene_core::mesh_asset_versions::{self, MeshVersions, WorldAssetVersions};

use super::{model, subassets, types::*, weights::WeightEditor};

mod material;

#[derive(Clone)]
struct Version {
    document: Arc<AnimationDocument>,
    path: String,
    tab: u64,
    root: Entity,
    generation: u64,
    /// 后台任务开始时的实际 Scene0；同根下切换句柄也会使候选过期。
    scene: Handle<WorldAsset>,
    target: Target,
}

#[derive(Clone, PartialEq)]
enum Target {
    Scene,
    Primitive(PrimitiveTarget),
    Material(material::Selection),
}

// 三种目标共用一个计算槽和后台回收槽，只有当前目标能登记资源。
enum Prepared {
    Model(EncodedProjection),
    Material(material::Prepared),
}

/// 单图元保持原实体和取景，只从新草稿一次换入网格与材质。材质号不能代替来源代次。
#[derive(Clone, Copy, PartialEq, Eq)]
struct PrimitiveTarget {
    entity: Entity,
    catalog: AssetId<Gltf>,
    choice: AssetPreviewPrimitiveId,
    node: usize,
}

struct EncodedProjection {
    bytes: Vec<u8>,
    // 实际写入的网格和材质可能因本地覆盖、实例分离改变，不能直接沿用磁盘编号。
    primitive: Option<(AssetPreviewPrimitiveId, Option<usize>)>,
}

struct PrimitiveFile {
    version: Version,
    asset: MeshCandidateAsset,
    id: AssetPreviewPrimitiveId,
    material: Option<usize>,
}

/// 切回目录或取消实例检查时还原接管前的成对句柄。当前实体被别的入口换过就不回写。
struct VisiblePrimitive {
    file: PrimitiveFile,
    original: (Handle<Mesh>, Handle<StandardMaterial>),
    installed: (AssetId<Mesh>, AssetId<StandardMaterial>),
}

impl VisiblePrimitive {
    fn owns(&self, mesh: &Mesh3d, material: &MeshMaterial3d<StandardMaterial>) -> bool {
        (mesh.0.id(), material.0.id()) == self.installed
    }
}

impl PrimitiveFile {
    fn retire(self, registry: &EmbeddedAssetRegistry) -> RetiredProjection {
        RetiredProjection { primitive: Some(self.asset.retire(registry)), version: Some(self.version), ..default() }
    }

    /// 对同一份已就绪的 GLTF 取两个正式子资源。新法线贴图可能让加载器为原几何生成切线。
    fn handles(&self, server: &AssetServer) -> Result<Option<(Handle<Mesh>, Handle<StandardMaterial>)>, String> {
        if !self.asset.file_ready(server)? { return Ok(None); }
        let source = self.asset.gltf().and_then(|gltf| gltf.path()).ok_or("图元候选缺少来源")?.to_string();
        let mesh = server.get_handle::<Mesh>(subassets::primitive_reference(&source, self.id))
            .ok_or("图元候选缺少网格资源")?;
        let material = server.get_handle::<StandardMaterial>(subassets::material_reference(&source, self.material))
            .ok_or("图元候选缺少材质资源")?;
        if !subassets::asset_ready(server, mesh.id().untyped(), "图元网格")?
            || !subassets::asset_ready(server, material.id().untyped(), "图元材质")? { return Ok(None); }
        Ok(Some((mesh, material)))
    }
}

impl Version {
    fn owner(&self) -> ModelEditOwner {
        ModelEditOwner { tab: self.tab, root: self.root, generation: self.generation }
    }

    fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.document, &other.document) && self.path == other.path
            && self.tab == other.tab && self.root == other.root && self.generation == other.generation
            && self.scene == other.scene && self.target == other.target
    }
}

struct Candidate {
    version: Version,
    path: PathBuf,
    root: Option<Entity>,
    model: AssetPreviewModelSession,
    scan: Option<AssetPreviewBoundsScan>,
    rescan: bool,
    reveal: bool,
    instance: Option<InstanceId>,
}

/// 单个后台候选持有实际源和派生 Scene0 的监听，禁止同句柄原位换代被当作原画面。
struct WorldWatch {
    source: AssetId<WorldAsset>,
    source_version: MeshVersions,
    source_content: MeshVersions,
    source_instance: InstanceId,
    candidate: Option<CandidateWatch>,
    stale: bool,
}

struct CandidateWatch {
    scene: Handle<WorldAsset>,
    version: MeshVersions,
    content: MeshVersions,
}

/// 失败只冻结该 Scene0 的当前代次；同句柄真正更新后允许重新准备。
struct FailedWatch { scene: AssetId<WorldAsset>, content: MeshVersions }

enum WorldWatchStatus { Waiting, Current, Changed, SourceDependencies, CandidateDependencies }

impl WorldWatch {
    fn start(versions: &mut WorldAssetVersions, source: AssetId<WorldAsset>, source_instance: InstanceId,
        tick: bevy::ecs::change_detection::Tick) -> Option<Self> {
        let source_version = versions.watch_caught_up(source, tick)?;
        let source_content = versions.content_pair(source, source).expect("已收口的源场景必须有内容代次");
        Some(Self { source, source_version, source_content, source_instance, candidate: None, stale: false })
    }

    fn status(&self, versions: &WorldAssetVersions, assets: &Assets<WorldAsset>,
        messages: &Messages<AssetEvent<WorldAsset>>, tick: bevy::ecs::change_detection::Tick)
        -> WorldWatchStatus {
        if !versions.caught_up_notified(tick, messages) { return WorldWatchStatus::Waiting; }
        // 来源和候选任一真实写入均优先于同帧的依赖就绪，不能由自动重试覆盖冲突。
        if self.stale || !assets.contains(self.source)
            || versions.content_pair(self.source, self.source) != Some(self.source_content) {
            return WorldWatchStatus::Changed;
        }
        let candidate = self.candidate.as_ref();
        if candidate.is_some_and(|candidate| !assets.contains(candidate.scene.id())
            || versions.content_pair(candidate.scene.id(), candidate.scene.id()) != Some(candidate.content)) {
            return WorldWatchStatus::Changed;
        }
        if versions.pair(self.source, self.source) != Some(self.source_version) {
            return WorldWatchStatus::SourceDependencies;
        }
        if candidate.is_some_and(|candidate| versions.pair(candidate.scene.id(), candidate.scene.id()) != Some(candidate.version)) {
            return WorldWatchStatus::CandidateDependencies;
        }
        WorldWatchStatus::Current
    }

    fn release(self, versions: &mut WorldAssetVersions) {
        versions.unwatch(self.source);
        if let Some(candidate) = self.candidate { versions.unwatch(candidate.scene.id()); }
    }
}

struct ActiveProjection {
    root: Entity,
    path: PathBuf,
}

/// 保存磁盘源的强句柄，局部编辑和完整根换代都不能丢失热更事件。
struct SourceWatch {
    path: String,
    tab: u64,
    generation: u64,
    source_gltf: Handle<Gltf>,
    recheck_images: bool,
}


/// 每次只保留一次换代产生的对象；后台尚未回收时暂缓下一次换代。
#[derive(Default)]
struct RetiredProjection {
    data: Option<Data>,
    primitive: Option<RetiredMeshCandidate>,
    unused: Option<Prepared>,
    candidate: Option<Candidate>,
    model: Option<AssetPreviewModelSession>,
    content: Option<AssetPreviewContent>,
    document: Option<DisplayedModelDocument>,
    modeling_surface: Option<DisplayedModelingBase>,
    modeling_failure: Option<FailedModelingBase>,
    scans: Vec<AssetPreviewBoundsScan>,
    version: Option<Version>,
}

impl RetiredProjection {
    fn release(self) {
        drop((self.data, self.primitive, self.unused, self.candidate, self.model, self.content,
            self.document, self.modeling_surface, self.modeling_failure, self.scans, self.version));
    }
}

#[derive(Resource, Default)]
pub(crate) struct DraftProjection {
    serial: u64,
    task: Option<(Version, Task<Result<Prepared, String>>)>,
    candidate: Option<Candidate>,
    // 与 Scene0 共用 task 和退休槽。单体不要求文件存在场景，也不挂第二套相机或模型根。
    pending_primitive: Option<PrimitiveFile>,
    // 同一任务槽从编码到子资源就绪都保留起始句柄，首轮接管时也能识别其他入口换图。
    primitive_start: Option<(AssetId<Mesh>, AssetId<StandardMaterial>)>,
    visible_primitive: Option<VisiblePrimitive>,
    pending_material: Option<material::File>,
    visible_material: Option<material::File>,
    material_cancel: Option<Arc<AtomicBool>>,
    world_watch: Option<WorldWatch>,
    active: Option<ActiveProjection>,
    source: Option<SourceWatch>,
    failed: Option<Version>,
    failed_watch: Option<FailedWatch>,
    retired: Option<RetiredProjection>,
    retire_task: Option<Task<()>>,
}

impl DraftProjection {
    pub(super) fn retirement_busy(&self) -> bool { self.retired.is_some() }

    #[cfg(test)]
    pub(super) fn preparing_document(&self, document: &Arc<AnimationDocument>) -> bool {
        self.task.as_ref().is_some_and(|(version, _)| Arc::ptr_eq(&version.document, document))
            || self.candidate.as_ref().is_some_and(|candidate| Arc::ptr_eq(&candidate.version.document, document))
    }

    /// 失败只属于冻结的文档及模型实例；旧状态文案不能终止其他事务的预览。
    pub(crate) fn failed_document(&self, document: &Arc<AnimationDocument>, path: &str,
        tab: u64, root: Entity, generation: u64, scene: &Handle<WorldAsset>,
        versions: &WorldAssetVersions, messages: &Messages<AssetEvent<WorldAsset>>,
        tick: bevy::ecs::change_detection::Tick) -> bool {
        self.failed.as_ref().is_some_and(|failed| Arc::ptr_eq(&failed.document, document)
            && failed.path == path && failed.tab == tab && failed.root == root && failed.generation == generation
            && &failed.scene == scene)
            && self.failed_watch.as_ref().is_some_and(|watch| watch.scene == scene.id()
                && versions.caught_up_notified(tick, messages)
                && versions.content_pair(watch.scene, watch.scene) == Some(watch.content))
    }

    /// 切标签同样把旧目录、扫描和文档移交后台，避免在输入帧析构规模相关数据。
    pub(super) fn retire_preview(&mut self, preview: &mut AssetPreviewState) {
        preview.modeling_surface_active = false;
        if preview.model.is_none() && preview.bounds_scan.is_none() && preview.displayed_document.is_none()
            && preview.modeling_surface.is_none() && preview.modeling_surface_failure.is_none() { return; }
        debug_assert!(self.retired.is_none());
        self.retired = Some(RetiredProjection {
            model: preview.model.take(),
            document: preview.displayed_document.take(),
            modeling_surface: preview.modeling_surface.take(),
            modeling_failure: preview.modeling_surface_failure.take(),
            scans: preview.bounds_scan.take().into_iter().collect(),
            content: Some(std::mem::take(&mut preview.content)),
            ..default()
        });
    }
}

pub(super) fn install(app: &mut App) {
    mesh_asset_versions::install_world_assets(app);
    app.init_resource::<DraftProjection>()
        .add_observer(world_ready)
        .add_systems(Update, watch_source
            .before(AnimationSystems::Drive)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, prepare
            .after(super::loading::sync_asset_preview_selection)
            .after(super::surface_projection::prepare)
            .after(super::gltf_tree::update)
            .before(AnimationSystems::Preview)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(PostUpdate, scan
            .after(VisibilitySystems::CalculateBounds)
            .after(VisibilitySystems::VisibilityPropagate))
        .add_systems(PostUpdate, adopt.before(feathrise_editor_scene_model::preview::PreviewStage::Position).before(VisibilitySystems::VisibilityPropagate));
}

/// 候选使用临时资产路径，仍须保留源 GLB 句柄观察磁盘换代。
fn watch_source(
    mut events: feathrise_scene_core::residency::ResidentAssetEventReader<Gltf>,
    mut images: Option<feathrise_scene_core::residency::ResidentAssetEventReader<Image>>,
    mut projection: ResMut<DraftProjection>,
    mut preview: ResMut<AssetPreviewState>,
    workspace: Res<AssetPreviewWorkspace>,
    mut editor: ResMut<AnimationEditorState>,
    host: Res<AnimationHost>,
    server: Res<AssetServer>,
) {
    // 暂停的完整模型仍须订阅原文件和外链贴图。场景此时可能已切换动画会话，
    // 不能把另一份文档的变化当成该模型的来源。
    let idle = super::workspace::idle_model_tab(&workspace, &preview);
    let source = workspace.model_document().or_else(|| idle.map(|tab| (tab.id, &tab.path)))
        .filter(|(_, path)| preview.selected_path.as_ref() == Some(*path))
        .and_then(|tab| preview.modeling_base().map(|(model, _)| (tab, model)))
        .filter(|(_, _)| !preview.is_embedded() && preview.external_preview.is_none())
        .map(|((tab, path), model)| (tab, path, model, host.asset_root().join(path)))
        .filter(|(_, _, _, absolute)| idle.is_some() || editor.active.as_ref() == Some(absolute));
    let Some((tab, path, model, absolute)) = source else {
        projection.source = None;
        events.clear();
        if let Some(images) = images.as_mut() { images.clear(); }
        return;
    };
    let same_source = projection.source.as_ref().is_some_and(|source|
        &source.path == path && source.tab == tab && source.generation == model.generation);
    if !same_source {
        projection.source = Some(SourceWatch { path: path.clone(), tab,
            generation: model.generation, source_gltf: server.load(std::path::PathBuf::from(path)), recheck_images: false });
        // 新订阅也须消费已排队的同句柄事件；文件比较会过滤属于自身保存的通知。
    }
    // 完整根升级不改变磁盘源，仍要消费同一帧已排队事件。
    let projecting = projection.task.is_some() || projection.candidate.is_some()
        || projection.pending_primitive.is_some() || projection.pending_material.is_some();
    let source = projection.source.as_mut().expect("已认领当前磁盘来源");
    let overflow = events.len() > 128;
    let changed = events.read().take(128).any(|event| match event {
        AssetEvent::Modified { id } | AssetEvent::Removed { id } => {
            source.source_gltf.id() == *id
        }
        _ => false,
    });
    events.clear();
    // 完整预览已将外链贴图冻结到临时 GLB，原 PNG 修改只发 Image 事件。
    // 仅认领当前模型引用的项目图片，仍由动画单槽复核磁盘，脏会话保留历史。
    let mut reload = overflow || changed;
    if let Some(images) = images.as_mut() {
        if !reload && let Some(session) = editor.sessions.get(&absolute)
            && session.document.has_external_files() {
            source.recheck_images |= images.len() > 128;
            reload = images.read().take(128).any(|event| {
                let AssetEvent::Modified { id } = event else { return false; };
                server.get_path(*id).is_some_and(|asset| asset.label().is_none()
                    && asset.source() == &bevy::asset::io::AssetSourceId::Default
                    && session.document.references_external(&host.asset_root().join(asset.path())))
            });
        }
        images.clear();
    }
    // 临时 GLB 自己也能产生大量图片 Added 事件。超预算时只约一次空闲磁盘复核，
    // 不让候选反复取消和重建。已确认的源文件修改仍立即阻止采用旧版本。
    if !reload && (!source.recheck_images || projecting || editor.busy()) { return; }
    source.recheck_images = false;
    mark_model_changed(&mut editor, &absolute, reload.then_some(&mut *preview));
}

#[cfg(test)]
pub(super) fn install_source_watch_for_tests(app: &mut App) {
    app.init_resource::<DraftProjection>().add_systems(Update, watch_source.before(AnimationSystems::Drive));
}

/// 停放的模型标签没有活动画布，收不到该画布的资产事件。写回回执按路径命中这些会话，
/// 仍由同一模型文档任务复核磁盘。未写入或只复制到另一文件时不得提前丢弃历史。
pub(crate) fn model_source_published(world: &mut World, path: &std::path::Path) {
    let Some(editor) = world.get_resource::<AnimationEditorState>() else { return; };
    let targets: Vec<_> = editor.sessions.source_sessions(path)
        .map(|(path, session)| (path.to_owned(), session.document.clone())).collect();
    if targets.is_empty() { return; }
    world.resource_scope(|world, mut editor: Mut<AnimationEditorState>| {
        let mut preview = world.get_resource_mut::<AssetPreviewState>();
        for (path, document) in targets {
            let displayed = preview.as_deref_mut().filter(|preview| preview.displayed_document.as_ref()
                .is_some_and(|shown| Arc::ptr_eq(&shown.document, &document)));
            mark_model_changed(&mut editor, &path, displayed);
        }
        editor.changed();
    });
}

fn mark_model_changed(editor: &mut AnimationEditorState, path: &std::path::Path, preview: Option<&mut AssetPreviewState>) {
    // 外部动作播放时 current 指向动作文件；磁盘事件属于画布中的模型文件。
    if let Some(session) = editor.sessions.get_mut(path) {
        session.source_changed = true;
        session.external_change_confirmed = false;
        // 失败后不会逐帧重试；只有新的真实文件事件才能允许下一轮重验。
        if editor.failed.as_deref() == Some(path) { editor.failed = None; }
        let Some(preview) = preview else { return; };
        if let Some(displayed) = preview.displayed_document.as_mut() { displayed.valid = false; }
        preview.status = "源文件已更新，正在核对磁盘版本".into();
    }
}

fn wanted(preview: &AssetPreviewState, workspace: &AssetPreviewWorkspace,
    editor: &AnimationEditorState, host: &AnimationHost, weights: Option<&WeightEditor>,
    material: Option<material::Selection>) -> Option<Version> {
    let (tab, path) = workspace.model_document()
        .filter(|(id, path)| preview.selected_tab == Some(*id) && preview.selected_path.as_ref() == Some(*path))?;
    if preview.is_embedded() || preview.external_preview.is_some()
        || editor.active.as_deref() != Some(host.asset_root().join(path).as_path())
    { return None; }
    let AssetPreviewContent::Model { handle: scene, phase, .. } = &preview.content else { return None; };
    // 纯材质库的目录和依赖也由公共加载器发布 Ready，不能吞掉场景或图元的真实错误。
    if *phase != AssetPreviewPhase::Ready { return None; }
    // 工程动作可以来自另一份 GLB，完整画布始终投影当前模型作者会话。
    // 原图元发生真实冲突后，作者历史换版本不能绕过保护并自动用整根覆盖外部画面。
    let session = editor.sessions.get(editor.active.as_ref()?)
        .filter(|session| !session.source_changed && !session.mesh_visual_needs_proof()
            && !session.mesh_local_recovery)?;
    let (model, root) = preview.modeling_base()?;
    let target = match (material, model.target) {
        (Some(selection), _) if !editor.busy() => Target::Material(selection),
        (Some(_), _) | (None, AssetPreviewModelTarget::Material(_)) => return None,
        (None, AssetPreviewModelTarget::Scene0) => Target::Scene,
        (None, AssetPreviewModelTarget::Primitive(choice)) => {
            if model.selected_primitive?.id != choice { return None; }
            let slot = session.projected_material_slot(choice.mesh, choice.primitive)?;
            Target::Primitive(PrimitiveTarget { entity: model.primitive_root?, catalog: model.catalog.gltf.id(), choice, node: slot.node })
        }
    };
    let version = Version { document: session.document.clone(), path: path.clone(), tab,
        root, generation: model.generation, scene: scene.clone(), target };
    // 同版局部画面足以继续建模与对象操作。动画、调权需要用新 Scene0 实例化独立蒙皮容器，
    // 才在这里升级整根。其它文档、换根、换代和画面失效继续走原来的完整校验。
    if version.target == Target::Scene && preview.modeling_base_document(&version.document).is_some_and(|shown| !shown.complete_root)
        && !editor.preview_requested(preview) && !editor.in_place_rig_preview() && !host.weights_own_viewport
        && !weights.is_some_and(|weights| weights.opening_for(host.asset_root(), path, version.owner())) {
        return None;
    }
    Some(version)
}

fn clear_failed(projection: &mut DraftProjection, versions: &mut WorldAssetVersions) -> Option<Version> {
    if let Some(watch) = projection.failed_watch.take() { versions.unwatch(watch.scene); }
    projection.failed.take()
}

fn hold_failed(projection: &mut DraftProjection, version: Version,
    versions: &mut WorldAssetVersions) -> Option<Version> {
    if let Some(old) = projection.failed_watch.take() { versions.unwatch(old.scene); }
    if let Some(watch) = projection.world_watch.take() {
        if let Some(candidate) = watch.candidate { versions.unwatch(candidate.scene.id()); }
        if let Some(content) = versions.content_pair(watch.source, watch.source) {
            projection.failed_watch = Some(FailedWatch { scene: watch.source, content });
        } else {
            versions.unwatch(watch.source);
        }
    }
    projection.failed.replace(version)
}

fn discard_candidate(projection: &mut DraftProjection, registry: &EmbeddedAssetRegistry,
    commands: &mut Commands, versions: &mut WorldAssetVersions, failed: bool) {
    if projection.retired.is_some() { return; }
    if let Some(candidate) = projection.candidate.take() {
        if let Some(root) = candidate.root { commands.entity(root).try_insert((Visibility::Hidden, AssetPreviewRetiredRoot)); }
        let version = if failed { hold_failed(projection, candidate.version.clone(), versions) }
            else { if let Some(watch) = projection.world_watch.take() { watch.release(versions); } None };
        projection.retired = Some(RetiredProjection {
            data: registry.remove_asset(&candidate.path), candidate: Some(candidate), version,
            ..default()
        });
    }
}

/// 源文档与编码都在唯一后台槽冻结；旧画面在新资源失败或过期时保持完整可见。
pub(super) fn prepare(
    mut commands: Commands,
    assets: (Res<AssetServer>, Res<EmbeddedAssetRegistry>, Query<(&mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>)>),
    mut preview: ResMut<AssetPreviewState>,
    workspace: Res<AssetPreviewWorkspace>,
    editor: Res<AnimationEditorState>,
    host: Res<AnimationHost>,
    mesh: Option<Res<MeshEditState>>,
    gltfs: Res<Assets<Gltf>>,
    weights: Option<Res<WeightEditor>>,
    surface: Res<super::surface_projection::SurfaceProjection>,
    worlds: Res<Assets<WorldAsset>>,
    world_events: Res<Messages<AssetEvent<WorldAsset>>>,
    mut versions: ResMut<WorldAssetVersions>,
    instances: Query<(&WorldAssetRoot, &WorldInstance)>,
    mut projection: ResMut<DraftProjection>,
    mut ball: material::Context,
) {
    let (server, registry, mut primitives) = assets;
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
        || mesh.as_deref().and_then(|mesh| mesh.native_surface_candidate()).is_some() { return; }
    let selection = ball.rows.selected(&preview, &workspace, &editor, &host);
    if selection.is_none() && preview.model.as_ref().is_some_and(|model| model.material_return.is_some()) {
        ball.restore(&mut commands, &mut preview, &primitives);
        // 单图元的原句柄经 Commands 恢复，下一帧才允许 P1 校验已安装身份。
        return;
    }
    let wanted = wanted(&preview, &workspace, &editor, &host, weights.as_deref(), selection);
    if let Some(cancel) = &projection.material_cancel
        && projection.task.as_ref().is_some_and(|(version, _)| wanted.as_ref().is_none_or(|v| !version.matches(v)))
    {
        cancel.store(true, Ordering::Release);
    }
    if projection.pending_material.is_some() || projection.visible_material.is_some()
        && preview.model.as_ref().is_none_or(|m| m.material_return.is_none())
    {
        ball.advance(&mut projection, &mut preview, wanted.as_ref(), &mut commands,
            &server, &registry, &gltfs, &primitives);
        return;
    }
    if let Some(visible) = &projection.visible_primitive
        && let Target::Primitive(old) = &visible.file.version.target
        && wanted.as_ref().is_none_or(|v| match &v.target {
            Target::Material(row) => !row.retains(old),
            _ => v.target != visible.file.version.target,
        })
        && preview.model.as_ref().is_none_or(|m| m.material_return.is_none() || m.primitive_root != Some(old.entity))
    {
        let old = *old;
        let visible = projection.visible_primitive.take().unwrap();
        if preview.model.as_ref().is_some_and(|m| m.primitive_root == Some(old.entity) && m.catalog.gltf.id() == old.catalog)
            && let Ok((mut mesh, mut material)) = primitives.get_mut(old.entity)
            && visible.owns(&mesh, &material)
        {
            (mesh.0, material.0) = visible.original;
        }
        projection.retired = Some(visible.file.retire(&registry));
        return;
    }
    if let Some(file) = projection.pending_primitive.as_ref() {
        let current = wanted.as_ref().is_some_and(|version| file.version.matches(version));
        let result = if current { file.handles(&server) } else { Ok(None) };
        if current && matches!(result, Ok(None)) { return; }
        let file = projection.pending_primitive.take().expect("已检查待接收图元");
        let start = projection.primitive_start.take();
        let Target::Primitive(target) = &file.version.target else { unreachable!("单图元候选有明确落点") };
        match (result, primitives.get_mut(target.entity)) {
            (Ok(Some((mesh, material))), Ok((mut old_mesh, mut old_material))) => {
                // 任务期间同一实体也可能被其他工具接管。旧候选既不能覆盖新画面，也不能逐帧重复投递。
                if start != Some((old_mesh.0.id(), old_material.0.id()))
                    || projection.visible_primitive.as_ref().is_some_and(|old| !old.owns(&old_mesh, &old_material))
                {
                    projection.failed = Some(file.version.clone());
                    projection.retired = Some(file.retire(&registry));
                    return;
                }
                let installed = (mesh.id(), material.id());
                let original = if let Some(old) = projection.visible_primitive.take() {
                    projection.retired = Some(old.file.retire(&registry));
                    old.original
                } else {
                    (old_mesh.0.clone(), old_material.0.clone())
                };
                (old_mesh.0, old_material.0) = (mesh, material);
                projection.visible_primitive = Some(VisiblePrimitive { file, original, installed });
                preview.status = "图元材质预览已更新".into();
            }
            (Err(error), _) => {
                preview.status = format!("图元预览未更新：{error}");
                projection.failed = Some(file.version.clone());
                projection.retired = Some(file.retire(&registry));
            }
            _ => projection.retired = Some(file.retire(&registry)),
        }
        return;
    }
    let tick = worlds.last_changed();
    let expired_failure = projection.failed.as_ref().is_some_and(|failed| {
        wanted.as_ref().is_none_or(|wanted| !failed.matches(wanted))
            || projection.failed_watch.as_ref().is_some_and(|watch| versions.caught_up_notified(tick, &world_events)
                && versions.content_pair(watch.scene, watch.scene) != Some(watch.content))
    });
    if expired_failure {
        let version = clear_failed(&mut projection, &mut versions);
        projection.retired = Some(RetiredProjection { version, ..default() });
        return;
    }
    if projection.candidate.as_ref().is_some_and(|candidate| {
        wanted.as_ref().is_none_or(|wanted| !candidate.version.matches(wanted))
    }) {
        discard_candidate(&mut projection, &registry, &mut commands, &mut versions, false);
        return;
    }
    let watch_status = projection.world_watch.as_ref().map(|watch| {
        let version = projection.task.as_ref().map(|(version, _)| version)
            .or_else(|| projection.candidate.as_ref().map(|candidate| &candidate.version));
        let candidate_current = projection.candidate.as_ref().is_none_or(|candidate| {
            candidate.instance.is_none() || candidate.root.is_some_and(|root| instances.get(root).is_ok_and(|(asset, instance)|
                watch.candidate.as_ref().is_some_and(|next| asset.0 == next.scene) && Some(**instance) == candidate.instance))
        });
        if version.is_none_or(|version| !instances.get(version.root).is_ok_and(|(asset, instance)|
            asset.0 == version.scene && **instance == watch.source_instance)) || !candidate_current {
            WorldWatchStatus::Changed
        } else {
            watch.status(&versions, &worlds, &world_events, tick)
        }
    });
    // 首载 Scene0 可能先出现实例，再送达依赖就绪。旧结果撤回后按新代次重做，不冻结同一份草稿。
    let retry = matches!(watch_status, Some(WorldWatchStatus::SourceDependencies));
    match watch_status {
        Some(WorldWatchStatus::Waiting) => return,
        Some(WorldWatchStatus::SourceDependencies) if projection.candidate.is_some() => {
            discard_candidate(&mut projection, &registry, &mut commands, &mut versions, false);
            return;
        }
        Some(WorldWatchStatus::Changed) if projection.candidate.is_some() => {
            preview.status = "场景资产在草稿准备期间变化，已保留当前画面和未保存草稿".into();
            discard_candidate(&mut projection, &registry, &mut commands, &mut versions, true);
            return;
        }
        Some(WorldWatchStatus::Changed) => {
            if let Some(watch) = projection.world_watch.as_mut() { watch.stale = true; }
        }
        Some(WorldWatchStatus::CandidateDependencies) => {
            let watch = projection.world_watch.as_mut().unwrap().candidate.as_mut().unwrap();
            watch.version = versions.pair(watch.scene.id(), watch.scene.id()).expect("依赖事件已收口");
            let candidate = projection.candidate.as_mut().expect("依赖通知必须属于当前候选");
            candidate.reveal = false;
            if candidate.scan.is_some() { candidate.rescan = true; }
            else if let (Some(root), Some(_)) = (candidate.root, candidate.instance) {
                candidate.scan = Some(AssetPreviewBoundsScan::new(root));
            }
            return;
        }
        _ => {}
    }
    if let Some(result) = projection.task.as_mut().and_then(|(_, task)| check_ready(task)) {
        let (version, _) = projection.task.take().expect("刚完成的草稿任务");
        let source_current = version.target != Target::Scene || projection.world_watch.as_ref().is_some_and(|watch| !watch.stale);
        let canceled = projection.material_cancel.take().is_some_and(|cancel| cancel.load(Ordering::Acquire));
        if source_current && !retry && !canceled && wanted.as_ref().is_some_and(|wanted| version.matches(wanted)) {
            match result {
                Ok(Prepared::Material(ready)) => {
                    projection.pending_material = Some(ready.register(version, &registry, &server));
                    return;
                }
                Ok(Prepared::Model(EncodedProjection { bytes, primitive: Some((id, material)) })) => {
                    let asset = MeshCandidateAsset::register(&registry, &server, bytes);
                    projection.pending_primitive = Some(PrimitiveFile { version, asset, id, material });
                    return;
                }
                Ok(Prepared::Model(EncodedProjection { bytes, primitive: None })) => {
                    projection.serial = projection.serial.wrapping_add(1).max(1);
                    let uri = format!("embedded://feathrise/glb-draft/{}/model.glb", projection.serial);
                    let path = PathBuf::from(format!("feathrise/glb-draft/{}/model.glb", projection.serial));
                    registry.insert_asset(path.clone(), &path, bytes);
                    let gltf: Handle<Gltf> = server.load(uri);
                    projection.candidate = Some(Candidate {
                        model: AssetPreviewModelSession::new(version.generation, gltf),
                        version, path, root: None, scan: None, rescan: false, reveal: false, instance: None,
                    });
                }
                Err(error) => {
                    warn!("GLB 草稿完整预览未采用：{error}");
                    if matches!(version.target, Target::Material(_)) {
                        ball.failed(&mut commands, &mut preview, &primitives, &error);
                    } else {
                        preview.status = format!("草稿预览未更新：{error}");
                    }
                    let old = hold_failed(&mut projection, version, &mut versions);
                    if old.is_some() { projection.retired = Some(RetiredProjection { version: old, ..default() }); }
                }
            }
        } else if let Ok(unused) = result {
            if !source_current && wanted.as_ref().is_some_and(|wanted| version.matches(wanted)) {
                let old = hold_failed(&mut projection, version.clone(), &mut versions);
                debug_assert!(old.is_none());
                preview.status = "场景资产在草稿准备期间变化，已保留当前画面和未保存草稿".into();
            } else if let Some(watch) = projection.world_watch.take() {
                watch.release(&mut versions);
            }
            projection.retired = Some(RetiredProjection { unused: Some(unused), version: Some(version), ..default() });
        } else {
            if let Some(watch) = projection.world_watch.take() { watch.release(&mut versions); }
            projection.retired = Some(RetiredProjection { version: Some(version), ..default() });
        }
    }
    if retire_obsolete_scan(&mut projection) { return; }
    if projection.candidate.as_ref().is_some_and(|candidate| candidate.root.is_none()) {
        let candidate = projection.candidate.as_ref().unwrap();
        let scene = match super::scene0(&server, &gltfs, &candidate.model.catalog.gltf) {
            Ok(Some(scene)) => scene,
            Ok(None) => return,
            Err(error) => {
                preview.status = format!("草稿预览未更新：{error}");
                discard_candidate(&mut projection, &registry, &mut commands, &mut versions, true);
                return;
            }
        };
        // 只在根与 Scene0 的完整依赖就绪且本帧事件收口后登记，初载 Added 不属于后续改写。
        if !worlds.contains(scene.id()) || !versions.caught_up_notified(tick, &world_events) { return; }
        let Some(version) = versions.watch_caught_up(scene.id(), tick) else { return; };
        let content = versions.content_pair(scene.id(), scene.id()).expect("刚登记的场景必须有内容代次");
        let uri = format!("embedded://{}", candidate.path.display());
        let root = model::spawn_scene0(&mut commands, &uri, Some(scene.clone()));
        projection.world_watch.as_mut().expect("候选必须持有源监听").candidate =
            Some(CandidateWatch { scene, version, content });
        projection.candidate.as_mut().unwrap().root = Some(root);
        return;
    }
    if projection.retired.is_some() { return; }
    let Some(version) = wanted else { return; };
    if projection.task.is_some() || projection.candidate.is_some()
        || projection.failed.as_ref().is_some_and(|failed| failed.matches(&version))
        || surface.blocks_document(&version.document, version.root, version.generation)
        || version.target == Target::Scene && preview.displayed_model_document(&version.document).is_some()
    { return; }
    if let Target::Material(row) = &version.target {
        if projection.visible_material.as_ref().is_some_and(|shown| shown.version.matches(&version)) { return; }
        projection.primitive_start = material::displayed_pair(&preview, &primitives);
        let cancel = Arc::new(AtomicBool::new(false));
        let task = row.prepare(&preview, &version.document, host.asset_root(), cancel.clone());
        projection.material_cancel = Some(cancel);
        projection.task = Some((version, task));
        return;
    }
    let primitive = if let Target::Primitive(primitive) = &version.target {
        if projection.visible_primitive.as_ref().is_some_and(|shown| shown.file.version.matches(&version))
            || projection.visible_primitive.is_none() && !version.document.has_structure_draft()
                && !version.document.has_material_draft() && preview.displayed_document.as_ref()
                    .is_none_or(|shown| Arc::ptr_eq(&shown.document, &version.document)) { return; }
        let Ok((mesh, material)) = primitives.get(primitive.entity) else { return; };
        projection.primitive_start = Some((mesh.0.id(), material.0.id()));
        Some(*primitive)
    } else {
        if !versions.caught_up_notified(tick, &world_events) || !worlds.contains(version.scene.id()) { return; }
        let Ok((asset, instance)) = instances.get(version.root) else { return; };
        if asset.0 != version.scene { return; }
        let Some(watch) = WorldWatch::start(&mut versions, version.scene.id(), **instance, tick) else { return; };
        projection.world_watch = Some(watch);
        None
    };
    let document = version.document.clone();
    projection.task = Some((version, AsyncComputeTaskPool::get().spawn(async move {
        // 临时显示版本使用文档已有的冻结外链，作者文件本身仍保留原 URI。
        checked_projection(document.encode_self_contained_preview()?, primitive).map(Prepared::Model)
    })));
}

pub(super) fn check_self_contained(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    Ok(checked_projection(bytes, None)?.bytes)
}

fn checked_projection(bytes: Vec<u8>, target: Option<PrimitiveTarget>) -> Result<EncodedProjection, String> {
    let gltf = gltf::Gltf::from_slice(&bytes).map_err(|error| format!("无法读取草稿 GLB：{error}"))?;
    let external_buffer = gltf.buffers().any(|buffer| matches!(buffer.source(), gltf::buffer::Source::Uri(uri) if !uri.starts_with("data:")));
    let external_image = gltf.images().any(|image| matches!(image.source(), gltf::image::Source::Uri { uri, .. } if !uri.starts_with("data:")));
    if external_buffer || external_image {
        return Err("GLB 草稿包含外链资源，当前画面保留原版本，等待按原文件来源解析".into());
    }
    let primitive = if let Some(target) = target {
        let mesh = gltf.nodes().nth(target.node).and_then(|n| n.mesh()).ok_or("预览节点已没有网格")?;
        let id = AssetPreviewPrimitiveId { mesh: mesh.index(), primitive: target.choice.primitive };
        let item = mesh.primitives().nth(id.primitive).ok_or("预览图元不存在")?;
        Some((id, item.material().index()))
    } else { None };
    Ok(EncodedProjection { bytes, primitive })
}

/// Ready 重入时旧队列可能很大；退休槽占用期间保留它，不在观察器中同步析构。
fn retire_obsolete_scan(projection: &mut DraftProjection) -> bool {
    if !projection.candidate.as_ref().is_some_and(|candidate| candidate.rescan) { return false; }
    if projection.retired.is_some() { return true; }
    let candidate = projection.candidate.as_mut().expect("重扫候选仍存在");
    let old = candidate.scan.take();
    candidate.scan = candidate.root.map(AssetPreviewBoundsScan::new);
    candidate.rescan = false;
    if let Some(old) = old {
        projection.retired = Some(RetiredProjection { scans: vec![old], ..default() });
    }
    true
}

fn world_ready(event: On<WorldInstanceReady>, instances: Query<(&WorldAssetRoot, &WorldInstance)>,
    mut projection: ResMut<DraftProjection>) {
    let Some(scene) = projection.world_watch.as_ref().and_then(|watch| watch.candidate.as_ref())
        .map(|candidate| candidate.scene.id()) else { return; };
    let Some(candidate) = projection.candidate.as_mut().filter(|candidate| candidate.root == Some(event.entity)) else { return; };
    if !instances.get(event.entity).is_ok_and(|(asset, instance)|
        asset.0.id() == scene && **instance == event.instance_id) { return; }
    // 同一 InstanceId 的 WorldAsset 修改也会重新 Ready，旧扫描和可见票据立即失效。
    candidate.reveal = false;
    candidate.instance = Some(event.instance_id);
    candidate.model.scene_ready = true;
    if candidate.scan.is_some() { candidate.rescan = true; }
    else { candidate.scan = Some(AssetPreviewBoundsScan::new(event.entity)); }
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
    worlds: Res<Assets<WorldAsset>>,
    world_events: Res<Messages<AssetEvent<WorldAsset>>>,
    mut versions: ResMut<WorldAssetVersions>,
) {
    if projection.world_watch.as_ref().is_none_or(|watch|
        !matches!(watch.status(&versions, &worlds, &world_events, worlds.last_changed()), WorldWatchStatus::Current)) { return; }
    let Some(candidate) = projection.candidate.as_mut() else { return; };
    let ready = subassets::asset_ready(&server, candidate.model.catalog.gltf.id().untyped(), "GLB 草稿");
    if let Err(error) = ready {
        warn!("GLB 草稿完整预览未采用：{error}");
        preview.status = format!("草稿预览未更新：{error}");
        discard_candidate(&mut projection, &registry, &mut commands, &mut versions, true);
        return;
    }
    if !ready.unwrap_or(false) || candidate.reveal || candidate.rescan { return; }
    let Some(scan) = candidate.scan.as_mut() else { return; };
    model::scan_model_bounds(&mut commands, scan, preview.scene_tool_layer, &mut candidate.model, &children, &nodes, &bounds, &mut cameras);
    if !scan.pending.is_empty() { return; }
    if !scan.has_bounds() || scan.mesh_count == 0 {
        preview.status = "草稿预览未更新：Scene0 没有可显示的网格".into();
        discard_candidate(&mut projection, &registry, &mut commands, &mut versions, true);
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
    mut weights: Option<ResMut<WeightEditor>>,
    mut visibility: Query<&mut Visibility>,
    surface: Res<super::surface_projection::SurfaceProjection>,
    worlds: Res<Assets<WorldAsset>>,
    world_events: Res<Messages<AssetEvent<WorldAsset>>>,
    mut versions: ResMut<WorldAssetVersions>,
    instances: Query<(&WorldAssetRoot, &WorldInstance)>,
    mut projection: ResMut<DraftProjection>,
    rows: material::Rows,
) {
    let Some(candidate) = projection.candidate.as_ref().filter(|candidate| candidate.reveal) else { return; };
    // 手势表面正在使用原节点时，不能让完整文档候选抢先替换该根。
    if projection.retired.is_some() || !surface.quiescent() { return; }
    let selection = rows.selected(&preview, &workspace, &editor, &host);
    if wanted(&preview, &workspace, &editor, &host, weights.as_deref(), selection)
        .is_none_or(|version| !candidate.version.matches(&version)) { return; }
    let Some(watch) = projection.world_watch.as_ref() else { return; };
    if !matches!(watch.status(&versions, &worlds, &world_events, worlds.last_changed()), WorldWatchStatus::Current)
        { return; }
    let Some(scene) = watch.candidate.as_ref().map(|candidate| candidate.scene.clone()) else { return; };
    if !instances.get(candidate.version.root).is_ok_and(|(asset, instance)|
        asset.0 == candidate.version.scene && **instance == watch.source_instance) { return; }
    let Some(candidate_root) = candidate.root else { return; };
    if !instances.get(candidate_root).is_ok_and(|(asset, instance)|
        asset.0 == scene && Some(**instance) == candidate.instance) { return; }
    let Some(visible_root) = preview.scene_root() else { return; };
    let Ok([mut old, mut next]) = visibility.get_many_mut([visible_root, candidate_root]) else { return; };
    *old = Visibility::Hidden;
    *next = Visibility::Inherited;
    drop((old, next));
    if let Some(binding) = binding.as_mut() {
        for root in binding.banks.iter().filter_map(|bank| bank.root) {
            if let Ok(mut value) = visibility.get_mut(root) { *value = Visibility::Hidden; }
        }
        binding.active = false;
    }
    // 首次打开 GLB 时属性按钮可能先于作者画布就绪。仅首份画布和同版局部升级可接续
    // 这次待打开请求，换文件、换代及已开始的笔画仍须由原身份校验拒绝。
    if let Some(weights) = weights.as_mut()
        && (preview.displayed_document.is_none()
            || preview.modeling_base_document(&candidate.version.document).is_some_and(|shown| !shown.complete_root)) {
        weights.project_opening(host.asset_root(), &candidate.version.path, candidate.version.owner(), candidate_root);
    }
    editor.model_binding_revision = editor.model_binding_revision.wrapping_add(1);
    let mut candidate = projection.candidate.take().expect("已校验完整候选");
    if let Some(watch) = projection.world_watch.take() { watch.release(&mut versions); }
    commands.entity(candidate.version.root).try_insert(AssetPreviewRetiredRoot);
    let mut retired = RetiredProjection::default();
    if let Some(active) = projection.active.take() {
        retired.data = registry.remove_asset(&active.path);
    }
    projection.active = Some(ActiveProjection { root: candidate_root, path: candidate.path });
    preview.model_bounds = candidate.model.scene_bounds;
    retired.scans.extend(preview.bounds_scan.take());
    retired.scans.extend(candidate.scan.take());
    retired.content = Some(std::mem::replace(&mut preview.content, AssetPreviewContent::Model {
        handle: scene.clone(), root: candidate_root, phase: AssetPreviewPhase::Ready,
    }));
    retired.document = preview.displayed_document.replace(DisplayedModelDocument { document: candidate.version.document,
        root: candidate_root, generation: candidate.version.generation, gltf: candidate.model.catalog.gltf.clone(),
        scene, valid: true, complete_root: true });
    retired.model = preview.model.replace(candidate.model);
    preview.status = "GLB 草稿完整预览已更新".into();
    retired.version = clear_failed(&mut projection, &mut versions);
    projection.retired = Some(retired);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::{AssetApp, AssetPlugin};
    use feathrise_editor_animation_model::{request::{PreviewRigAnimation, RigPreviewRequest}, resources::Session};
    use feathrise_editor_core::PresetWorkspaceTab;

    fn document(path: &str) -> AnimationDocument {
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend((20_u32 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(json);
        AnimationDocument::from_glb_bytes(path.as_ref(), bytes).unwrap()
    }

    #[test]
    fn blender_publication_requires_a_disk_recheck_in_the_parked_model_session_only() {
        use std::path::Path;
        let mut editor = AnimationEditorState { active: Some("active.glb".into()), ..default() };
        editor.sessions.insert("active.glb".into(), Session::new(document("active.glb")));
        let parked = Session::new(document("parked.glb"));
        let before = parked.document.clone();
        editor.sessions.insert("parked.glb".into(), parked);
        editor.failed = Some("parked.glb".into());
        let mut world = World::new();
        world.insert_resource(editor);
        model_source_published(&mut world, Path::new(if cfg!(windows) { "PARKED.GLB" } else { "parked.glb" }));
        let editor = world.resource::<AnimationEditorState>();
        let parked = &editor.sessions[Path::new("parked.glb")];
        assert!(parked.source_changed && !parked.external_change_confirmed && !parked.dirty());
        assert!(Arc::ptr_eq(&parked.document, &before), "复核前保留原文档和历史");
        assert!(editor.failed.is_none());
        assert!(!editor.sessions[Path::new("active.glb")].source_changed);
    }

    #[test]
    fn external_motion_projects_the_model_document_and_rejects_its_hot_change() {
        let root = Entity::PLACEHOLDER;
        let model = Session::new(document("model.glb"));
        let target = model.document.clone();
        let motion = Session::new(document("motion.glb"));
        let motion_source = motion.document.clone();
        let mut editor = AnimationEditorState { active: Some("model.glb".into()), ..default() };
        editor.sessions.insert("model.glb".into(), model);
        editor.sessions.insert("motion.glb".into(), motion);
        editor.rig_preview = Some(RigPreviewRequest { ticket: 1, source: "motion.glb".into(), ready: true, failed: false,
            request: PreviewRigAnimation { model_path: "model.glb".into(), animation_path: "motion.glb".into(),
                clip_index: 0, host_path: "model.glb".into(), host_generation: 1, host_tab: 1,
                asset_root: default(), recheck_source: false } });
        let mut model = AssetPreviewModelSession::new(1, default());
        model.scene_ready = true;
        model.scene_mesh_count = 1;
        let mut preview = AssetPreviewState { selected_path: Some("model.glb".into()), selected_tab: Some(1), render_visible: true,
            content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready },
            displayed_document: Some(DisplayedModelDocument { document: target.clone(), root, generation: 1,
                gltf: default(), scene: default(), valid: true, complete_root: false }),
            model: Some(model), ..default() };
        let workspace = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview { id: 1, path: "model.glb".into(),
            return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
            framed: false, target: default(), audio_position: 0.0 }), central_active: true, ..default() };
        let host = AnimationHost::default();
        let version = wanted(&preview, &workspace, &editor, &host, None, None).expect("动作播放也需更新模型画布");
        assert!(Arc::ptr_eq(&version.document, &target));
        assert!(!Arc::ptr_eq(&version.document, &motion_source));
        editor.failed = Some("model.glb".into());
        mark_model_changed(&mut editor, std::path::Path::new("model.glb"), Some(&mut preview));
        assert!(wanted(&preview, &workspace, &editor, &host, None, None).is_none());
        assert!(editor.failed.is_none(), "新文件事件应允许失败后的下一次重验");
        assert!(!editor.sessions[std::path::Path::new("motion.glb")].source_changed);
    }

    pub(super) fn projection_app(complete_root: bool) -> (App, Arc<AnimationDocument>) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(),
            bevy::world_serialization::WorldSerializationPlugin)).init_asset::<Gltf>();
        mesh_asset_versions::install_world_assets(&mut app);
        projection_session(app, document("model.glb"), complete_root)
    }

    fn projection_session(mut app: App, initial: AnimationDocument, complete_root: bool) -> (App, Arc<AnimationDocument>) {
        let document = Arc::new(initial);
        let mut session = Session::new((*document).clone());
        session.document = document.clone();
        let mut editor = AnimationEditorState { active: Some("model.glb".into()), ..default() };
        editor.sessions.insert("model.glb".into(), session);
        let mut model = AssetPreviewModelSession::new(1, default());
        model.scene_ready = true;
        model.scene_mesh_count = 1;
        app.init_resource::<super::super::surface_projection::SurfaceProjection>()
            .init_resource::<DraftProjection>()
            .add_observer(world_ready);
        let scene = app.world_mut().resource_mut::<Assets<WorldAsset>>().add(WorldAsset::new(World::new()));
        let root = app.world_mut().spawn((WorldAssetRoot(scene.clone()), Visibility::Inherited)).id();
        app.update(); // 实际实例由 Bevy 原生 WorldInstanceSpawner 创建。
        app.update(); // 资产事件完成收口后才允许认领。
        assert!(app.world().get::<WorldInstance>(root).is_some());
        let preview = AssetPreviewState { selected_path: Some("model.glb".into()), selected_tab: Some(1), render_visible: true,
            content: AssetPreviewContent::Model { handle: scene.clone(), root, phase: AssetPreviewPhase::Ready },
            displayed_document: Some(DisplayedModelDocument { document: document.clone(), root, generation: 1,
                gltf: default(), scene, valid: true, complete_root }), model: Some(model), ..default() };
        let workspace = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview { id: 1, path: "model.glb".into(),
            return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
            framed: false, target: default(), audio_position: 0.0 }), central_active: true, ..default() };
        app.insert_resource(AnimationHost::default()).insert_resource(editor)
            .insert_resource(preview).insert_resource(workspace);
        (app, document)
    }

    #[test]
    fn material_import_on_an_unshared_primitive_publishes_one_ready_mesh_and_material_pair() {
        use feathrise_editor_animation_model::{data::{ContentItem, ContentKind, MaterialSlot}, resources::AnimationDocumentVersion};
        use feathrise_editor_mesh_projection::test_glb;
        use std::time::{Duration, Instant};

        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/scene").canonicalize().unwrap();
        let initial = AnimationDocument::load(&folder.join("probe.glb")).unwrap();
        let library = AnimationDocument::from_glb_bytes(&folder.join("tiles.glb"), test_glb::glb(serde_json::json!({
            "asset":{"version":"2.0"}, "images":[{"uri":"albedo.png"}], "textures":[{"source":0}],
            "materials":[{"normalTexture":{"index":0},"pbrMetallicRoughness":{"roughnessFactor":0.375}}]
        }))).unwrap();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        test_glb::install_model_assets(&mut app, true);
        app.finish();
        app.cleanup();
        let (mut app, before) = projection_session(app, initial, true);
        let id = AssetPreviewPrimitiveId { mesh: 0, primitive: 0 };
        let slot = MaterialSlot { node: 0, primitive: 0 };
        let current = |world: &World| wanted(world.resource(), world.resource(), world.resource(), world.resource(), None, None);
        // 先从真实目录取得无切线的单体。两份文件的材质均为 0，导入后网格仍是 0。
        let base = PrimitiveFile {
            version: current(app.world()).unwrap(), id, material: Some(0),
            asset: MeshCandidateAsset::register(app.world().resource(), app.world().resource(),
                before.encode_self_contained_preview().unwrap()),
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        let (mesh, material) = loop {
            app.update();
            if let Some(pair) = base.handles(app.world().resource()).unwrap() { break pair; }
            assert!(Instant::now() < deadline, "原图元未就绪");
            std::thread::yield_now();
        };
        assert!(!app.world().resource::<Assets<Mesh>>().get(&mesh).unwrap().contains_attribute(Mesh::ATTRIBUTE_TANGENT));
        let entity = app.world_mut().spawn((Mesh3d(mesh.clone()), MeshMaterial3d(material.clone()))).id();
        let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
        let model = preview.model.as_mut().unwrap();
        model.catalog.gltf = base.asset.gltf().unwrap().clone();
        model.primitive_root = Some(entity);
        model.target = AssetPreviewModelTarget::Primitive(id);
        model.selected_primitive = Some(AssetPreviewPrimitiveChoice { id, material: Some(0), requires_skinning: false });
        let item = ContentItem { kind: ContentKind::Material, id: 0 };
        let after = before.edit_structure(|target| target.import_material_slot(
            library.source_structure(), item, slot, &folder, &AtomicBool::new(false))).unwrap();
        assert_eq!(after.disk_mesh_index(slot.node), Some(id.mesh));
        assert_eq!(after.slot_material(slot), Some(Some(1)));
        let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = editor.current_mut().unwrap();
        session.document = Arc::new(after);
        session.material_target = Some((AnimationDocumentVersion::capture(session), slot));
        let wanted = current(app.world()).unwrap();
        assert!(matches!(&wanted.target, Target::Primitive(p) if p.entity == entity && p.choice == id && p.node == slot.node));
        app.add_systems(Update, prepare);
        loop {
            app.update();
            let world = app.world();
            let projection = world.resource::<DraftProjection>();
            let pair = (&world.get::<Mesh3d>(entity).unwrap().0, &world.get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap().0);
            if let Some(visible) = &projection.visible_primitive {
                assert!(visible.file.version.matches(&wanted));
                assert_ne!(pair.0, &mesh);
                assert_ne!(pair.1, &material);
                assert!(world.resource::<Assets<Mesh>>().get(pair.0).unwrap().contains_attribute(Mesh::ATTRIBUTE_TANGENT));
                let tile = world.resource::<Assets<StandardMaterial>>().get(pair.1).unwrap();
                assert_eq!(tile.perceptual_roughness, 0.375);
                assert!(world.resource::<Assets<Image>>().get(tile.normal_map_texture.as_ref().unwrap()).is_some());
                break;
            }
            assert_eq!(pair, (&mesh, &material), "就绪前必须保留整对原句柄");
            assert!(projection.failed.is_none() && Instant::now() < deadline, "{}", world.resource::<AssetPreviewState>().status);
            std::thread::yield_now();
        }
        app.update();
        let projection = app.world().resource::<DraftProjection>();
        assert!(projection.visible_primitive.is_some() && projection.task.is_none() && projection.pending_primitive.is_none(),
            "同一版本不应重复编码单体");
    }

    #[test]
    fn material_import_closing_the_inspector_releases_only_the_owned_primitive_pair() {
        for intervening_edit in [false, true] {
            let (mut app, _) = projection_app(true);
            app.init_asset::<Mesh>().init_asset::<StandardMaterial>();
            let base = (app.world().resource::<Assets<Mesh>>().reserve_handle(),
                app.world().resource::<Assets<StandardMaterial>>().reserve_handle());
            let installed = (app.world().resource::<Assets<Mesh>>().reserve_handle(),
                app.world().resource::<Assets<StandardMaterial>>().reserve_handle());
            let entity = app.world_mut().spawn((Mesh3d(installed.0.clone()), MeshMaterial3d(installed.1.clone()))).id();
            let mut version = wanted(app.world().resource(), app.world().resource(), app.world().resource(),
                app.world().resource(), None, None).unwrap();
            let id = AssetPreviewPrimitiveId { mesh: 0, primitive: 1 };
            let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
            let model = preview.model.as_mut().unwrap();
            model.primitive_root = Some(entity);
            model.target = AssetPreviewModelTarget::Primitive(id);
            model.selected_primitive = Some(AssetPreviewPrimitiveChoice { id, material: None, requires_skinning: false });
            version.target = Target::Primitive(PrimitiveTarget { entity, catalog: model.catalog.gltf.id(), choice: id, node: 0 });
            let asset = MeshCandidateAsset::File { gltf: default(), path: Arc::new("test/tiles.glb".into()) };
            app.world_mut().resource_mut::<DraftProjection>().visible_primitive = Some(VisiblePrimitive {
                file: PrimitiveFile { version, asset, id, material: Some(1) },
                installed: (installed.0.id(), installed.1.id()), original: base.clone(),
            });
            if intervening_edit {
                app.world_mut().get_mut::<Mesh3d>(entity).unwrap().0 = Handle::default();
            }
            let visible = app.world().resource::<DraftProjection>().visible_primitive.as_ref().unwrap();
            assert_eq!(visible.owns(app.world().get::<Mesh3d>(entity).unwrap(),
                app.world().get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap()), !intervening_edit);
            // 面板已收起，目录和实体未变。再次换历史版本也不能让旧绑定接管同号的分店。
            app.add_systems(Update, prepare);
            app.update();
            app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().document = Arc::new(document("model.glb"));
            app.update();
            let mesh = &app.world().get::<Mesh3d>(entity).unwrap().0;
            let material = &app.world().get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap().0;
            if intervening_edit {
                assert_eq!(mesh, &Handle::default());
                assert_eq!(material, &installed.1);
            } else {
                assert_eq!((mesh, material), (&base.0, &base.1));
            }
            assert!(app.world().resource::<DraftProjection>().visible_primitive.is_none());
        }
    }

    #[test]
    fn local_projection_is_held_until_a_tool_requires_a_full_root() {
        for complete in [false, true] {
            let (mut app, document) = projection_app(complete);
            let root = app.world().resource::<AssetPreviewState>().scene_root().unwrap();
            app.add_systems(Update, prepare);
            app.update();
            let projection = app.world().resource::<DraftProjection>();
            assert!(!projection.preparing_document(&document), "同版网格可直接用于对象操作");
            app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = true;
            app.update();
            let projection = app.world().resource::<DraftProjection>();
            assert_eq!(projection.task.is_some(), !complete, "调权需要完整同版根");
            let preview = app.world().resource::<AssetPreviewState>();
            let shown = preview.displayed_document.as_ref().unwrap();
            assert!(Arc::ptr_eq(&shown.document, &document));
            assert_eq!(shown.complete_root, complete);
            assert_eq!(preview.scene_root(), Some(root), "等待期间继续显示旧草稿根");
        }
    }

    #[test]
    fn image_backlog_rechecks_disk_once_without_invalidating_the_complete_root() {
        let (mut app, _) = projection_app(true);
        app.add_systems(Update, watch_source);
        app.update();
        app.world_mut().resource_mut::<DraftProjection>().source.as_mut().unwrap().recheck_images = true;
        app.update();
        let path = std::path::Path::new("model.glb");
        let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = editor.sessions.get_mut(path).unwrap();
        assert!(session.source_changed);
        session.source_changed = false; // 单槽复核磁盘未变化。
        app.update();
        assert!(!app.world().resource::<AnimationEditorState>().sessions[path].source_changed);
        assert!(app.world().resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid);
    }

    #[test]
    fn inactive_model_tab_still_detects_external_replacement_of_its_source() {
        let (mut app, _) = projection_app(true);
        app.add_systems(Update, watch_source);
        app.update();
        let id = app.world().resource::<DraftProjection>().source.as_ref().unwrap().source_gltf.id();
        app.world_mut().resource_mut::<AssetPreviewWorkspace>().central_active = false;
        app.world_mut().resource_mut::<AnimationEditorState>().active = None;
        app.world_mut().resource_mut::<AssetPreviewState>().render_visible = false;
        app.update();
        app.world_mut().write_message(AssetEvent::<Gltf>::Modified { id });
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().sessions[std::path::Path::new("model.glb")].source_changed);
        assert!(!app.world().resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid);
    }

    #[test]
    fn original_source_event_survives_partial_catalog_and_complete_root_replacement() {
        let (mut app, document) = projection_app(false);
        app.add_systems(Update, watch_source);
        app.update();
        let source = app.world().resource::<DraftProjection>().source.as_ref().unwrap().source_gltf.id();
        let temporary = app.world().resource::<Assets<Gltf>>().reserve_handle().id();
        app.world_mut().write_message(AssetEvent::<Gltf>::Modified { id: temporary });
        app.update();
        assert!(!app.world().resource::<AnimationEditorState>().sessions[std::path::Path::new("model.glb")].source_changed);
        {
            let root = app.world_mut().spawn_empty().id();
            let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
            preview.content = AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready };
            let shown = preview.displayed_document.as_mut().unwrap();
            shown.root = root;
            shown.complete_root = true;
        }
        app.world_mut().write_message(AssetEvent::<Gltf>::Modified { id: source });
        app.update();
        let editor = app.world().resource::<AnimationEditorState>();
        let session = &editor.sessions[std::path::Path::new("model.glb")];
        assert!(session.source_changed, "磁盘源事件必须跨完整根换代保留");
        assert!(Arc::ptr_eq(&session.document, &document));
        assert!(!app.world().resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid);
    }

    fn ready_candidate_app(change_before_ready: bool) -> (App, Arc<AnimationDocument>, Entity, Entity,
        Handle<WorldAsset>, Handle<WorldAsset>, Handle<WorldAsset>) {
        let (mut app, document) = projection_app(false);
        app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = true;
        let old_root = app.world().resource::<AssetPreviewState>().scene_root().unwrap();
        let source = match &app.world().resource::<AssetPreviewState>().content {
            AssetPreviewContent::Model { handle, .. } => handle.clone(), _ => unreachable!(),
        };
        let (replacement, next_scene) = {
            let mut scenes = app.world_mut().resource_mut::<Assets<WorldAsset>>();
            (scenes.add(WorldAsset::new(World::new())), scenes.add(WorldAsset::new(World::new())))
        };
        app.update(); // 先收口候选和无关资产的首次 Added。
        let source_instance = **app.world().get::<WorldInstance>(old_root).unwrap();
        let tick = app.world().get_resource_ref::<Assets<WorldAsset>>().unwrap().last_changed();
        let (mut watch, candidate_version) = {
            let mut versions = app.world_mut().resource_mut::<WorldAssetVersions>();
            (WorldWatch::start(&mut versions, source.id(), source_instance, tick).unwrap(),
                versions.watch_caught_up(next_scene.id(), tick).unwrap())
        };
        let version = wanted(app.world().resource::<AssetPreviewState>(), app.world().resource::<AssetPreviewWorkspace>(),
            app.world().resource::<AnimationEditorState>(), app.world().resource::<AnimationHost>(), None, None).unwrap();
        let model = AssetPreviewModelSession::new(version.generation, default());
        let next_root = app.world_mut().spawn((WorldAssetRoot(next_scene.clone()), Visibility::Hidden)).id();
        let content = app.world().resource::<WorldAssetVersions>().content_pair(next_scene.id(), next_scene.id()).unwrap();
        {
            let mut projection = app.world_mut().resource_mut::<DraftProjection>();
            watch.candidate = Some(CandidateWatch { scene: next_scene.clone(), version: candidate_version, content });
            projection.world_watch = Some(watch);
            projection.candidate = Some(Candidate {
                version, path: "test/complete.glb".into(), root: Some(next_root), instance: None,
                model, scan: None, rescan: false, reveal: false,
            });
        }
        if change_before_ready {
            // 来源已经登记，但 WorldInstanceReady 尚未投递。
            app.world_mut().resource_mut::<Assets<WorldAsset>>().get_mut(&next_scene).unwrap().world.spawn_empty();
        }
        app.update(); // 真正先监听再收到 WorldInstanceReady。
        let instance = **app.world().get::<WorldInstance>(next_root).unwrap();
        let mut projection = app.world_mut().resource_mut::<DraftProjection>();
        let candidate = projection.candidate.as_mut().unwrap();
        assert_eq!(candidate.instance, Some(instance));
        assert!(candidate.scan.is_some());
        // 此夹具只替代耗时的网格范围扫描；资产事件、Ready 与最终采用都走实际系统。
        candidate.model.scene_mesh_count = 1;
        candidate.reveal = true;
        drop(projection);
        (app, document, old_root, next_root, source, next_scene, replacement)
    }

    #[test]
    fn initial_projection_hands_pending_weights_to_the_first_complete_root() {
        // 保留夹具的第三份资产。提前丢弃最后一个强句柄会在采用帧引入额外的资产移除事件。
        let (mut app, document, old, next, _source, scene, _other) = ready_candidate_app(false);
        app.world_mut().resource_mut::<AssetPreviewState>().displayed_document = None;
        app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = false;
        let owner = ModelEditOwner { tab: 1, root: old, generation: 1 };
        let key = feathrise_editor_weights_model::session::Key {
            root: app.world().resource::<AnimationHost>().asset_root().to_owned(),
            path: "model.glb".into(), tab: owner.tab,
        };
        app.insert_resource(WeightEditor { opening: Some((key.clone(), owner, None)), ..default() });
        app.add_systems(Update, adopt);
        app.update();
        let preview = app.world().resource::<AssetPreviewState>();
        assert_eq!(preview.scene_root(), Some(next));
        assert_eq!(preview.displayed_model_document(&document).unwrap().scene, scene);
        assert!(app.world().resource::<WeightEditor>().opening_for(
            &key.root, &key.path, ModelEditOwner { root: next, ..owner }));
    }

    #[test]
    fn closing_the_requesting_tool_discards_a_ready_upgrade_and_keeps_the_same_instance() {
        let (mut app, document, root, next, _, _, _) = ready_candidate_app(false);
        app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = false;
        app.add_systems(Update, (prepare, adopt).chain());
        app.update();
        let preview = app.world().resource::<AssetPreviewState>();
        let displayed = preview.modeling_base_document(&document).expect("局部草稿仍可继续建模");
        assert_eq!(displayed.root, root);
        assert!(!displayed.complete_root);
        assert_eq!(app.world().get::<Visibility>(next), Some(&Visibility::Hidden));
        assert!(!app.world().resource::<DraftProjection>().preparing_document(&document));
    }

    #[test]
    fn conflicted_mesh_history_cannot_start_or_adopt_a_full_root() {
        let (mut app, original) = projection_app(true);
        let root = app.world().resource::<AssetPreviewState>().scene_root().unwrap();
        {
            let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
            let session = editor.sessions.get_mut(std::path::Path::new("model.glb")).unwrap();
            session.mesh_visual_conflict = true;
            session.document = Arc::new((*original).clone()); // 撤销实际产生新的作者 Arc。
        }
        app.world_mut().resource_mut::<AssetPreviewState>().displayed_document.as_mut().unwrap().valid = false;
        app.add_systems(Update, prepare);
        for _ in 0..3 { app.update(); }
        let projection = app.world().resource::<DraftProjection>();
        assert!(projection.task.is_none() && projection.candidate.is_none(), "冲突不能因作者 Arc 换代而重建画面");
        assert_eq!(app.world().resource::<AssetPreviewState>().scene_root(), Some(root));

        let (mut app, _, old_root, next_root, _, _, _) = ready_candidate_app(false);
        app.world_mut().resource_mut::<AnimationEditorState>().sessions
            .get_mut(std::path::Path::new("model.glb")).unwrap().mesh_visual_conflict = true;
        app.add_systems(Update, (prepare, adopt).chain());
        app.update();
        assert_eq!(app.world().resource::<AssetPreviewState>().scene_root(), Some(old_root));
        assert_eq!(app.world().get::<Visibility>(old_root), Some(&Visibility::Inherited));
        assert_eq!(app.world().get::<Visibility>(next_root), Some(&Visibility::Hidden));
        assert!(app.world().resource::<DraftProjection>().candidate.is_none(), "已准备候选也必须退休");
    }

    #[test]
    fn complete_draft_adoption_rejects_replaced_source_scene_on_the_same_root() {
        for replaced in [false, true] {
            let (mut app, document, old_root, next_root, source, next_scene, replacement) = ready_candidate_app(false);
            assert_eq!(source, source.clone(), "克隆句柄必须保持同一资产身份");
            assert_ne!(source, replacement, "不同 Scene0 的句柄必须有不同身份");
            if replaced {
                app.world_mut().resource_mut::<AssetPreviewState>().content = AssetPreviewContent::Model {
                    handle: replacement.clone(), root: old_root, phase: AssetPreviewPhase::Ready,
                };
            }
            let request = app.world().resource::<AnimationEditorState>().model_binding_revision;
            app.add_systems(Update, adopt);
            app.update();
            let preview = app.world().resource::<AssetPreviewState>();
            if replaced {
                assert_eq!(preview.scene_root(), Some(old_root));
                assert!(matches!(&preview.content, AssetPreviewContent::Model { handle, .. } if handle == &replacement));
                assert_eq!(app.world().get::<Visibility>(old_root), Some(&Visibility::Inherited));
                assert_eq!(app.world().get::<Visibility>(next_root), Some(&Visibility::Hidden));
                assert_eq!(app.world().resource::<AnimationEditorState>().model_binding_revision, request);
                assert!(app.world().resource::<DraftProjection>().candidate.is_some(), "迟到候选等待正式回收");
                app.add_systems(Update, prepare.before(adopt));
                app.update();
                assert!(app.world().resource::<DraftProjection>().candidate.is_none());
            } else {
                assert_eq!(preview.scene_root(), Some(next_root));
                assert_eq!(app.world().get::<Visibility>(old_root), Some(&Visibility::Hidden));
                assert_eq!(app.world().get::<Visibility>(next_root), Some(&Visibility::Inherited));
                let shown = preview.displayed_model_document(&document).expect("完整根与作者文档同时发布");
                assert_eq!(shown.scene, next_scene);
                assert_eq!(app.world().resource::<AnimationEditorState>().model_binding_revision, request.wrapping_add(1));
            }
        }
    }

    #[test]
    fn actual_world_asset_writes_between_ready_and_adoption_preserve_the_draft() {
        for changed in ["source", "candidate", "unrelated"] {
            let (mut app, document, old_root, next_root, source, next_scene, other) = ready_candidate_app(false);
            let handle = match changed { "source" => &source, "candidate" => &next_scene, _ => &other };
            app.add_systems(Update, adopt);
            app.world_mut().resource_mut::<Assets<WorldAsset>>().get_mut(handle).unwrap().world.spawn_empty();
            app.update(); // 真实写入尚未收口，不能采用扫描完成的候选。
            assert_eq!(app.world().resource::<AssetPreviewState>().scene_root(), Some(old_root), "{changed}");
            assert_eq!(app.world().get::<Visibility>(next_root), Some(&Visibility::Hidden));
            if changed == "unrelated" {
                app.update(); // 无关事件收口后两个被监听的句柄代次仍有效。
                assert_eq!(app.world().resource::<AssetPreviewState>().scene_root(), Some(next_root));
                assert!(app.world().resource::<AssetPreviewState>().displayed_model_document(&document).is_some());
            } else {
                app.add_systems(Update, prepare.before(adopt));
                app.update(); // 当前源或候选的 Modified 已收口，旧候选必须退休。
                let projection = app.world().resource::<DraftProjection>();
                assert!(projection.candidate.is_none(), "{changed}");
                assert!(projection.world_watch.is_none(), "监听必须随旧候选释放");
                let preview = app.world().resource::<AssetPreviewState>();
                assert_eq!(preview.scene_root(), Some(old_root));
                assert!(Arc::ptr_eq(&preview.displayed_document.as_ref().unwrap().document, &document));
            }
        }
    }

    #[test]
    fn repeated_real_world_ready_with_same_instance_clears_old_reveal() {
        let (mut app, _, _, next_root, _, next_scene, _) = ready_candidate_app(false);
        let instance = **app.world().get::<WorldInstance>(next_root).unwrap();
        for _ in 0..8 { app.update(); } // 等 Bevy 的首次加载事件去抖结束。
        app.world_mut().resource_mut::<Assets<WorldAsset>>().get_mut(&next_scene).unwrap().world.spawn_empty();
        for _ in 0..8 {
            app.update();
            if !app.world().resource::<DraftProjection>().candidate.as_ref().unwrap().reveal { break; }
        }
        let projection = app.world().resource::<DraftProjection>();
        let candidate = projection.candidate.as_ref().unwrap();
        assert!(!candidate.reveal, "同句柄再次 Ready 后旧扫描结果不能发布");
        assert_eq!(candidate.instance, Some(instance), "Bevy 实际复用了实例编号");
        assert!(candidate.scan.is_some(), "必须从真实新实例重新扫描");
    }

    #[test]
    fn world_asset_change_before_ready_or_before_scan_retires_old_candidate() {
        for before_ready in [true, false] {
            let (mut app, document, old_root, next_root, _, next_scene, _) = ready_candidate_app(before_ready);
            if !before_ready {
                // Ready 已真实送达；扫描尚未完成时再做实际原位写入。
                app.world_mut().resource_mut::<DraftProjection>().candidate.as_mut().unwrap().reveal = false;
                app.world_mut().resource_mut::<Assets<WorldAsset>>().get_mut(&next_scene).unwrap().world.spawn_empty();
            }
            app.add_systems(Update, (prepare, adopt).chain());
            for _ in 0..4 {
                app.update();
                if app.world().resource::<DraftProjection>().candidate.is_none() { break; }
            }
            let projection = app.world().resource::<DraftProjection>();
            assert!(projection.candidate.is_none(), "before_ready={before_ready}");
            assert!(projection.world_watch.is_none());
            let preview = app.world().resource::<AssetPreviewState>();
            assert_eq!(preview.scene_root(), Some(old_root));
            assert!(Arc::ptr_eq(&preview.displayed_document.as_ref().unwrap().document, &document));
            assert_eq!(app.world().get::<Visibility>(next_root), Some(&Visibility::Hidden));
        }
    }

    #[test]
    fn failed_source_requires_same_scene_and_retries_after_its_real_new_version() {
        let (mut app, document, old_root, _, source, next_scene, other) = ready_candidate_app(false);
        app.add_systems(Update, (prepare, adopt).chain());
        app.world_mut().resource_mut::<Assets<WorldAsset>>().get_mut(&next_scene).unwrap().world.spawn_empty();
        for _ in 0..4 {
            app.update();
            if app.world().resource::<DraftProjection>().failed.is_some() { break; }
        }
        let failed_for = |app: &App, scene: &Handle<WorldAsset>| {
            let assets = app.world().get_resource_ref::<Assets<WorldAsset>>().unwrap();
            app.world().resource::<DraftProjection>().failed_document(&document, "model.glb", 1, old_root, 1,
                scene, app.world().resource::<WorldAssetVersions>(),
                app.world().resource::<Messages<AssetEvent<WorldAsset>>>(), assets.last_changed())
        };
        assert!(failed_for(&app, &source), "当前句柄和已收口失败代次必须能报告失败");
        assert!(!failed_for(&app, &other), "同根换句柄不能继承旧失败");
        app.world_mut().write_message(AssetEvent::<WorldAsset>::LoadedWithDependencies { id: source.id() });
        app.update();
        app.update();
        assert!(failed_for(&app, &source), "依赖到齐不能清除真实失败或触发重试");
        app.world_mut().resource_mut::<Assets<WorldAsset>>().get_mut(&source).unwrap().world.spawn_empty();
        assert!(!failed_for(&app, &source), "迟写未收口时不能授信旧失败");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            app.update();
            let projection = app.world().resource::<DraftProjection>();
            if projection.failed.is_none() && projection.task.is_some() { break; }
            assert!(std::time::Instant::now() < deadline, "同句柄真实换代后应重新准备草稿");
            std::thread::yield_now();
        }
        let preview = app.world().resource::<AssetPreviewState>();
        assert_eq!(preview.scene_root(), Some(old_root));
        assert!(Arc::ptr_eq(&preview.displayed_document.as_ref().unwrap().document, &document));
    }

    #[test]
    fn repeated_ready_keeps_large_scan_until_background_retirement_has_room() {
        use feathrise_editor_animation_model::media::AssetPreviewScanStep;
        let (mut app, _, _, root, _, _, _) = ready_candidate_app(false);
        let instance = **app.world().get::<WorldInstance>(root).unwrap();
        {
            let mut projection = app.world_mut().resource_mut::<DraftProjection>();
            let scan = projection.candidate.as_mut().unwrap().scan.as_mut().unwrap();
            scan.pending.extend((0..16_384).map(|_| AssetPreviewScanStep::Visit(root)));
            projection.retired = Some(RetiredProjection::default());
        }
        app.world_mut().trigger(WorldInstanceReady { entity: root, instance_id: instance });
        app.world_mut().flush();
        let mut projection = app.world_mut().resource_mut::<DraftProjection>();
        assert!(projection.candidate.as_ref().unwrap().rescan);
        assert!(retire_obsolete_scan(&mut projection));
        assert_eq!(projection.candidate.as_ref().unwrap().scan.as_ref().unwrap().pending.len(), 16_385,
            "退休槽占用时必须保留整条旧队列");
        projection.retired = None; // 测试占位没有待回收数据。
        assert!(retire_obsolete_scan(&mut projection));
        assert_eq!(projection.retired.as_ref().unwrap().scans[0].pending.len(), 16_385,
            "旧扫描应整体移交现有后台退休槽");
        assert_eq!(projection.candidate.as_ref().unwrap().scan.as_ref().unwrap().pending.len(), 1);
        assert!(!projection.candidate.as_ref().unwrap().rescan);
    }

    include!("draft_projection_notification_tests.rs");
}
