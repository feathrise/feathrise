//! 属性面板在源 GLB、场景和世界坐标中查看与编辑同一节点的源变换。

use super::{actions, properties, resolve_source_target};
use super::file_node::{FileContext, FileNode, SceneJoint};
use super::spaces::{EditFrame, Frames, Space};
use crate::{
    SceneEditorSystemSet,
    authoring::{EditorAuthoringSession, source_glbs::{self, SourceMeshProperties}},
    resources::SceneEditorState,
    ui::{
        gltf_browser::EditorGltfBrowserState,
        placement_transform::{PlacementTransformField as Field, TransformInputs,
            property_button_visual, property_column, property_panel_layout},
        scene_context_menu::{SceneObjectKey, SceneObjectTarget},
    },
};
use bevy::{
    asset::AssetId,
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
    ui::InteractionDisabled,
    world_serialization::WorldAsset,
};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, EditorButtonClick, NumericInputConfig,
    NumericInputDisabled, NumericInputScrubConfig, NumericInputScrubMapping, NumericInputSetValue,
    NumericInputValue, NumericValue, UiInteraction, normalize_numeric_value,
};

#[derive(Component, Clone, Copy, Default)]
struct Panel;
#[derive(Component, Clone, Copy)]
enum Section { Transform, Scene, Geometry, Materials, Bake, Animation }
pub(super) use crate::ui::placement_transform::SourceTransformField as Control;

#[cfg(feature = "validation")]
pub(crate) fn source_position_field_for_validation(world: &mut World) -> Option<(Entity, &'static str)> {
    let space = world.resource::<Inspector>().frame?.space.label();
    let mut fields = world.query_filtered::<(Entity, &Control), Without<NumericInputDisabled>>();
    fields.iter(world).find_map(|(entity, field)| (field.0 == Field::TranslationX).then_some((entity, space)))
}

/// 两种入口只挂一组输入框。按已发布的姿势逐轴核对实际显示值和精度。
#[cfg(feature = "validation")]
pub(crate) fn file_axes_for_validation(world: &mut World, name: &str, local: Option<Transform>) -> Option<[f32; 9]> {
    let inspector = world.resource::<Inspector>();
    let (shown_name, pose) = if let Some(joint) = &inspector.joint {
        (joint.target.name.as_str(), joint.local)
    } else {
        let file = inspector.file.as_ref()?;
        (file.name(), file.pose)
    };
    if shown_name != name { return None; }
    let displayed = inspector.frame?.pose(local.unwrap_or(pose))?;
    let mut axes = [f32::NAN; 9];
    let mut fields = world.query::<(&Control, &NumericInputValue, &NumericInputConfig, &ComputedNode, &InheritedVisibility)>();
    for (control, input, config, node, visible) in fields.iter(world) {
        if !visible.get() || node.size().min_element() <= 0. { return None; }
        let field = control.0;
        let index = field.translation_axis().or_else(|| field.animation_rotation_axis().map(|i| i + 3))
            .or_else(|| field.scale_axis().map(|i| i + 6))?;
        if axes[index].is_finite()
            || input.0 != normalize_numeric_value(NumericValue::F32(value(displayed, field)), config.0)
        { return None; }
        axes[index] = input.0.as_f32()?;
    }
    axes.iter().all(|value| value.is_finite()).then_some(axes)
}

impl Control {
    pub(super) fn apply(self, pose: &mut Transform, next: f32) {
        if let Some(axis) = self.0.translation_axis() {
            pose.translation[axis] = next;
        } else if let Some(axis) = self.0.scale_axis() {
            pose.scale[axis] = next;
        } else {
            let (x, y, z) = pose.rotation.to_euler(EulerRot::XYZ);
            let mut angles = [x, y, z];
            angles[self.0.animation_rotation_axis().unwrap()] = next.to_radians();
            pose.rotation = Quat::from_euler(EulerRot::XYZ, angles[0], angles[1], angles[2]);
        }
    }
}

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::ui) struct AdoptNodeSnapshot;

type NodeRead = (Transform, Mat4, SourceMeshProperties, Option<feathrise_editor_animation_model::data::MeshGeometry>, String);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SourcePublication {
    Draft,
    Scene(AssetId<WorldAsset>, u64),
}

#[derive(Resource, Default)]
pub(crate) struct Inspector {
    pub(super) file: Option<FileNode>,
    pub(super) joint: Option<SceneJoint>,
    visible: bool,
    displayed: Option<SceneObjectTarget>,
    requested: Option<SceneObjectTarget>,
    requested_publication: Option<SourcePublication>,
    pose: Option<Transform>,
    pub(super) parent_in_glb: Mat4,
    pub(super) space: Space,
    pub(super) frame: Option<EditFrame>,
    pub(super) space_notice: &'static str,
    content_hash: Option<String>,
    pub(super) mesh_properties: Option<SourceMeshProperties>,
    pub(super) geometry: Option<feathrise_editor_animation_model::data::MeshGeometry>,
    file_geometry: Option<Task<Option<feathrise_editor_animation_model::data::MeshGeometry>>>,
    pub(super) read_error: Option<String>,
    pub(super) selection_changed: bool,
    read: Option<(SceneObjectTarget, SourcePublication, Task<Result<NodeRead, String>>)>,
}

impl Inspector {
    /// 切帧后等右栏绑定到同一文档、节点和姿势，再让验收点击实际的变换字段。
    #[cfg(feature = "validation")]
    pub(crate) fn animation_field(world: &mut World, field: Field) -> Option<Entity> {
        use feathrise_editor_animation_model::resources::AnimationEditorState;
        let file = world.resource::<Self>().file.as_ref()?;
        let session = world.resource::<AnimationEditorState>().current()?;
        if !file.pose_enabled() || !file.editing || file.animation != Some((session.clip, session.position))
            || session.selected_node != Some(file.index) || !std::sync::Arc::ptr_eq(&file.document, &session.document)
        { return None; }
        world.query_filtered::<(Entity, &Control), Without<NumericInputDisabled>>().iter(world)
            .find_map(|(id, c)| (c.0 == field).then_some(id))
    }

    pub(in crate::ui) fn file_node(&self) -> Option<(Option<u64>, usize, &str, bool)> {
        if let Some(joint) = &self.joint {
            return Some((None, joint.node, &joint.path, false));
        }
        self.file.as_ref().map(|node| (Some(node.binding.tab), node.index, node.binding.path.as_str(), node.animation.is_some()))
    }

    pub(in crate::ui) fn has_collision_lod_overrides(&self) -> bool {
        self.mesh_properties.is_some_and(|p| p.collision.is_some() || p.display_lod.is_some() || p.collision_lod.is_some())
    }

    pub(super) fn identity(&self) -> Option<(&SceneObjectTarget, &str)> {
        Some((self.displayed.as_ref()?, self.content_hash.as_deref()?))
    }

    /// 视口只借用已从源文件或当前草稿读到的节点局部姿势。
    pub(crate) fn selected_pose(
        &self,
        browser: &EditorGltfBrowserState,
        editor: &SceneEditorState,
        session: &EditorAuthoringSession,
    ) -> Option<(&SceneObjectTarget, Transform, &str)> {
        let target = self.editable_target(browser, editor, session)?;
        is_mesh(target).then_some((target, self.pose?, self.content_hash.as_deref()?))
    }

    /// 引用坐标系可能只支持位置，此时仍需保留源节点的静置旋转和缩放。
    pub(in crate::ui) fn displays_full_transform(
        &self, browser: &EditorGltfBrowserState, editor: &SceneEditorState, session: &EditorAuthoringSession,
    ) -> bool {
        self.selected_pose(browser, editor, session)
            .is_some_and(|(_, pose, _)| self.frame.and_then(|frame| frame.pose(pose)).is_some())
    }

    pub(in crate::ui) fn editable_target(
        &self,
        browser: &EditorGltfBrowserState,
        editor: &SceneEditorState,
        session: &EditorAuthoringSession,
    ) -> Option<&SceneObjectTarget> {
        let object = self.displayed.as_ref()?;
        let SceneObjectKey::Placement {
            mesh: Some(mesh), ..
        } = &object.key
        else {
            return None;
        };
        (self.visible
            && !object.hidden
            && !object.locked
            && object.current(editor, session)
            && self.requested_publication.is_some()
            && source_publication(object, browser, session) == self.requested_publication
            && browser.transform_source_node() == Some(mesh))
        .then_some(object)
    }

    #[cfg(test)]
    pub(super) fn test_snapshot(target: SceneObjectTarget, pose: Transform, properties: SourceMeshProperties,
        content_hash: &str, browser: &EditorGltfBrowserState, session: &EditorAuthoringSession) -> Self {
        Self { visible: true, requested: Some(target.clone()), requested_publication: source_publication(&target, browser, session),
            displayed: Some(target), pose: Some(pose), content_hash: Some(content_hash.to_owned()),
            frame: Some(EditFrame::glb(Mat4::IDENTITY)),
            mesh_properties: Some(properties), ..Self::default() }
    }
}

pub(super) fn is_mesh(target: &SceneObjectTarget) -> bool {
    matches!(&target.key, SceneObjectKey::Placement { mesh: Some(mesh), .. } if !mesh.is_source_folder())
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<Inspector>()
        .add_systems(
            Update,
            (refresh.in_set(AdoptNodeSnapshot).before(crate::ui::scene_inspector::sync_scene_inspector), preview)
                .chain()
                .in_set(SceneEditorSystemSet::Presentation),
        );
    properties::install(app);
}

struct AppliedPose {
    entity: Entity,
    index: usize,
    before: Transform,
    current: Transform,
}

impl AppliedPose {
    fn without_preview(&self, mut live: Transform) -> Transform {
        // 只归还预览仍持有的分量。运行时只刷新高度时，不能把已有水平差量加第二次。
        live.translation = Vec3::select(
            live.translation.cmpeq(self.current.translation), self.before.translation, live.translation,
        );
        live.scale = Vec3::select(live.scale.cmpeq(self.current.scale), self.before.scale, live.scale);
        if live.rotation == self.current.rotation {
            live.rotation = self.before.rotation;
        }
        live
    }
}

fn preview_pose(live: Transform, original: Transform, edited: Transform) -> Transform {
    // 在实际实例姿态上叠加源位移，保留运行时已经算出的贴地修正。
    let mut next = live;
    next.translation += edited.translation - original.translation;
    if edited.rotation != original.rotation {
        next.rotation = edited.rotation;
    }
    if edited.scale != original.scale {
        next.scale = edited.scale;
    }
    next
}

fn preview(
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    state: Res<Inspector>,
    selection: Res<crate::SelectedPlacementViewportState>,
    movement: Option<Res<crate::viewport::placement_move::PlacementMoveState>>,
    parents: Query<&ChildOf>,
    groups: Query<(&crate::ui::asset_preview::surface_projection::NodeSurfaceGroup, Option<&ChildOf>)>,
    mut nodes: Query<(
        &feathrise_editor_animation_model::types::EmbeddedNodeIndex,
        &mut Transform,
    )>,
    mut applied: Local<Option<AppliedPose>>,
) {
    let wanted = (|| {
        let object = state
            .displayed
            .as_ref()
            .filter(|object| object.current(&editor, &session))?;
        let SceneObjectKey::Placement {
            index,
            mesh: Some(mesh),
            ..
        } = &object.key
        else {
            return None;
        };
        let draft = session.draft.as_ref()?;
        let record = draft.placements.placements.get(*index)?;
        let node_index = mesh.node_index?;
        // 碰撞、LOD 和其它节点的草稿不会获得当前节点的变换预览权。
        let original = draft.source_glb_edits
            .version(&record.asset_path)?
            .original_node_pose(node_index)?;
        let primitive = selection.exact_primitive(&draft.scene_id, mesh)?;
        Some((
            crate::viewport::primitive_source_node(parents.get(primitive).ok()?.parent(), &groups)?,
            node_index,
            original,
            state.pose?,
        ))
    })();
    if wanted.as_ref().is_some_and(|(entity, ..)| {
        movement
            .as_ref()
            .is_some_and(|movement| movement.owns_source_node(*entity))
    }) {
        return; // 本次手柄持有同一实时节点，属性预览在松手或取消后再继续。
    }
    if let Some(old) = applied.as_ref()
        && wanted.is_none_or(|(entity, index, ..)| (entity, index) != (old.entity, old.index))
    {
        let old = applied.take().unwrap();
        if let Ok((index, mut transform)) = nodes.get_mut(old.entity)
            && index.0 == old.index
        {
            let restored = old.without_preview(*transform);
            transform.set_if_neq(restored);
        }
    }
    if let Some((entity, index, original, edited)) = wanted
        && let Ok((marker, mut transform)) = nodes.get_mut(entity)
        && marker.0 == index
    {
        let before = applied.as_ref().map_or(*transform, |old| old.without_preview(*transform));
        let next = preview_pose(before, original, edited);
        transform.set_if_neq(next);
        *applied = (next != before).then_some(AppliedPose { entity, index, before, current: next });
    }
}

#[test]
fn source_pose_preview_applies_authored_changes_to_settled_height() {
    let original = Transform::from_xyz(1.0, 0.0, 2.0);
    let live = Transform::from_xyz(1.0, 7.25, 2.0);
    assert_eq!(preview_pose(live, original, original), live);

    let edited = Transform::from_xyz(4.0, 0.0, 2.0)
        .with_rotation(Quat::from_rotation_y(0.5))
        .with_scale(Vec3::splat(2.0));
    let visual = preview_pose(live, original, edited);
    assert_eq!(visual.translation, Vec3::new(4.0, 7.25, 2.0));
    assert_eq!(visual.rotation, edited.rotation);
    assert_eq!(visual.scale, edited.scale);

    let preview = AppliedPose { entity: Entity::PLACEHOLDER, index: 0, before: live, current: visual };
    let mut refreshed = visual;
    refreshed.translation.y = 9.0;
    refreshed.rotation = Quat::from_rotation_x(0.75);
    let restored = preview.without_preview(refreshed);
    assert_eq!(restored.translation, Vec3::new(1.0, 9.0, 2.0));
    assert_eq!(restored.rotation, refreshed.rotation);
    assert_eq!(restored.scale, live.scale);
    assert_eq!(preview_pose(restored, original, edited).translation, Vec3::new(4.0, 9.0, 2.0));
}

pub(in crate::ui) fn panel(material_slots: impl Scene) -> impl Scene {
    let (position, rotation, scale) = TransformInputs::Source.axes();
    let spaces: Vec<_> = Space::ALL.into_iter()
        .map(|space| properties::property_button(space.label(), space)).collect();
    bsn! { Panel ~{property_panel_layout()}
        Children [
            @actions::name_row()--
            ~{Section::Transform} ~{property_column()} Children [
            ~{Section::Animation} Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
                Children [@actions::animation_button()]--
            @crate::ui::context_help::section_header("变换", "切换位置、旋转、缩放共用的参考坐标。源 GLB 以所属模型根为准，当前场景以所在场景为准，世界包含外层引用。修改后换算为直属父节点的局部变换并保存到源 GLB。")--
            ~{Section::Scene} Text("坐标系 · 切换坐标系不改变写入范围") @feathrise_editor_ui::localization::label_scene("坐标系 · 切换坐标系不改变写入范围")
                TextFont { font: bevy::text::FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(crate::ui::scene::FONT_PATH)),
                    font_size: px(feathrise_editor_ui::metrics::FONT_HINT) }
                ~{TextColor(crate::ui::theme::TEXT_MUTED)}
                Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }--
            ~{Section::Scene} Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, flex_wrap: FlexWrap::Wrap, column_gap: px(3), row_gap: px(3) }
                Children [{spaces}]--
            @position--
            @rotation--
            @scale--
            @properties::read_status()--
            ~{Section::Bake} @actions::apply_menu()--
            ~{Section::Geometry} @properties::geometry()--
            ~{Section::Materials} @material_slots--
            ~{Section::Scene} @properties::panel()
            ]
        ]
    }
}

fn node_scale_scrub(mut config: NumericInputScrubConfig, shown: f32) -> NumericInputScrubConfig {
    // 保留常用正倍率的指数手感。超出普通范围时从实际值起拖，避免首帧跳变。
    config.maximum = config.maximum.max((2.0 * shown.abs()).min(f32::MAX));
    if shown > 0.0 {
        config.minimum = config.minimum.min(shown * 0.5);
    } else if let NumericInputScrubMapping::Exponential { exponent_per_pixel } = config.mapping {
        config.minimum = -config.maximum;
        config.mapping = NumericInputScrubMapping::Linear {
            units_per_pixel: exponent_per_pixel * shown.abs().max(1.0),
        };
    }
    config
}

#[test]
fn source_glb_scale_input_preserves_combined_and_mirrored_scale() {
    let field = Field::ScaleX;
    let spec = TransformInputs::Source.spec(field);
    let base = field.scrub_config(&feathrise_editor_core::EditorSettings::default(), None, true);
    assert_eq!(node_scale_scrub(base, 1.0), base);
    for shown in [-2500.0, -0.5, 0.0, 0.0006, 2500.0] {
        let expected = if shown == 0.0006 { 0.001 } else { shown };
        let proposed = NumericValue::F32(shown);
        let actual = normalize_numeric_value(proposed, spec).as_f32().unwrap();
        assert_eq!(actual, expected);
        let config = node_scale_scrub(base, actual);
        assert!(config.minimum < actual && actual < config.maximum);
        assert_eq!(matches!(config.mapping, NumericInputScrubMapping::Exponential { .. }), actual > 0.0);
    }
}

/// 文件树与坐标面板只接收属于当前外部 GLB 摆放的 Scene0 源节点。
pub(in crate::ui) fn selected_record<'a>(
    browser: &EditorGltfBrowserState,
    editor: &SceneEditorState,
    session: &'a EditorAuthoringSession,
) -> Option<(usize, &'a feathrise_scene_content::ScenePlacementRecord)> {
    if !editor.open || editor.scene_transition_in_progress {
        return None;
    }
    let mesh = browser.transform_source_node()?;
    let draft = session.draft.as_ref()?;
    let index =
        browser.placement_record_index(&mesh.placement_id, session.placement_structure_revision)?;
    let record = draft.placements.placements.get(index)?;
    if editor.selected_scene_id.as_ref() != Some(&draft.scene_id) || !record.asset_target.is_scene0()
        || record.id != mesh.placement_id || !feathrise_editor_animation_model::media::is_glb(&record.asset_path)
        || record.asset_path == draft.placements_path()
    {
        return None;
    }
    Some((index, record))
}

fn selected(browser: &EditorGltfBrowserState, editor: &SceneEditorState, session: &EditorAuthoringSession) -> Option<SceneObjectTarget> {
    let (index, record) = selected_record(browser, editor, session)?;
    let mesh = browser.selection.as_ref()?;
    Some(SceneObjectTarget {
        scene_id: editor.selected_scene_id.clone()?,
        revision: session.revision,
        key: SceneObjectKey::Placement {
            index,
            id: record.id.clone(),
            mesh: Some(mesh.clone()),
        },
        name: mesh.node_path.last().cloned().unwrap_or_default(),
        hidden: record.editor.hidden,
        locked: record.editor.locked,
        copyable: false,
    })
}

pub(super) fn source_publication(
    object: &SceneObjectTarget,
    browser: &EditorGltfBrowserState,
    session: &EditorAuthoringSession,
) -> Option<SourcePublication> {
    let SceneObjectKey::Placement { index, .. } = &object.key else { return None; };
    let draft = session.draft.as_ref()?;
    let path = &draft.placements.placements.get(*index)?.asset_path;
    if draft.source_glb_edits.version(path).is_some() {
        return Some(SourcePublication::Draft);
    }
    let (asset, revision) = browser.ready_source_revision(path)?;
    Some(SourcePublication::Scene(asset, revision))
}

fn value(pose: Transform, field: Field) -> f32 {
    if let Some(axis) = field.translation_axis() {
        return pose.translation[axis];
    }
    if let Some(axis) = field.scale_axis() {
        return pose.scale[axis];
    }
    let (x, y, z) = pose.rotation.to_euler(EulerRot::XYZ);
    [x, y, z][field.animation_rotation_axis().unwrap()].to_degrees()
}

fn refresh(
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    browser: Res<EditorGltfBrowserState>,
    settings: Res<feathrise_editor_core::EditorSettings>,
    active: Res<ActiveNumericInput>,
    scrub: Res<ActiveNumericInputScrub>,
    mut panel_nodes: Query<(&mut Node, Option<&Section>), Or<(With<Panel>, With<Section>)>>,
    mut fields: Query<(
        Entity,
        &Control,
        &NumericInputValue,
        &NumericInputConfig,
        &mut NumericInputScrubConfig,
        Has<NumericInputDisabled>,
    )>,
    frames: Frames,
    mut file: FileContext,
    mut buttons: Query<(Entity, &Space, &UiInteraction, Has<InteractionDisabled>, &mut BackgroundColor, &mut BorderColor, &mut EditorButtonClick)>,
    mut state: ResMut<Inspector>,
    mut values: MessageWriter<NumericInputSetValue>,
    mut commands: Commands,
) {
    let joint = file.scene_joint(&editor, &browser, &session);
    let file = file.snapshot(&editor);
    let chosen = if file.is_some() || joint.is_some() { None } else { selected(&browser, &editor, &session) };
    let publication = chosen.as_ref().and_then(|object| source_publication(object, &browser, &session));
    let changed = state.requested != chosen || state.requested_publication != publication || state.joint != joint
        || match (&state.file, &file) {
            (Some(old), Some(new)) => !old.same_target(new),
            (None, None) => false,
            _ => true,
        };
    // 只在节点或完整草稿换代时读取一次访问器摘要。切换动画帧不重复遍历所有图元。
    let file_changed = match (&state.file, &file) {
        (Some(old), Some(new)) => old.index != new.index || !std::sync::Arc::ptr_eq(&old.document, &new.document),
        (None, None) => false,
        _ => true,
    };
    if file_changed {
        state.file_geometry = file.as_ref().filter(|file| file.has_mesh).map(|file| {
            let document = file.document.clone();
            let index = file.index;
            bevy::tasks::AsyncComputeTaskPool::get().spawn(async move { document.mesh_geometry(index) })
        });
    }
    state.file = file;
    state.joint = joint;
    state.selection_changed = changed;
    if changed {
        state.requested = chosen.clone();
        state.requested_publication = publication;
        state.displayed = None;
        state.pose = None;
        state.content_hash = None;
        state.mesh_properties = None;
        if state.file.is_none() || file_changed { state.geometry = None; }
        state.read_error = None;
    }
    if let Some(result) = state.file_geometry.as_mut().and_then(check_ready) {
        state.geometry = result;
        state.file_geometry = None;
    }
    if let Some((_, _, task)) = state.read.as_mut()
        && let Some(result) = check_ready(task)
    {
        let (read, read_publication, _) = state.read.take().unwrap();
        if chosen.as_ref() == Some(&read) && publication == Some(read_publication) {
            state.displayed = Some(read);
            match result {
                Ok((pose, parent, mesh_properties, geometry, content_hash)) => {
                    state.pose = Some(pose);
                    state.parent_in_glb = parent;
                    state.mesh_properties = Some(mesh_properties);
                    state.geometry = geometry;
                    state.content_hash = Some(content_hash);
                }
                Err(error) => state.read_error = Some(error),
            }
        }
    }
    if state.read.is_none()
        && state.displayed.is_none()
        && let Some(publication) = publication
        && let Some(object) = chosen.as_ref().filter(|object| object.current(&editor, &session))
        && let Some(draft) = session.draft.as_ref()
    {
        match resolve_source_target(object, draft, false) {
            Ok(owner) => {
                let root = feathrise_editor_core::workspace_asset_root();
                let edits = draft.source_glb_edits.clone();
                // 局部姿态和四项属性来自同一份源或草稿，只解析一次 GLB。
                let task = IoTaskPool::get().spawn(async move {
                    source_glbs::read_node_async(&root, &owner, &edits).await
                });
                state.read = Some((object.clone(), publication, task));
            }
            Err(error) => {
                state.displayed = Some(object.clone());
                state.read_error = Some(error);
            }
        }
    }
    let show = chosen.is_some() || state.file.is_some() || state.joint.is_some();
    let show_mesh = chosen.as_ref().is_some_and(is_mesh);
    state.visible = show;
    for (mut node, section) in &mut panel_nodes {
        let visible = match section {
            None => show,
            Some(Section::Transform) => show_mesh || state.file.is_some() || state.joint.is_some(),
            Some(Section::Scene) => show_mesh,
            Some(Section::Geometry) => show_mesh || state.file.as_ref().is_some_and(|node| node.has_mesh),
            Some(Section::Materials) => state.geometry.is_some_and(|mesh| mesh.replaceable_slots > 0)
                && (state.file.is_some() || show_mesh && state.editable_target(&browser, &editor, &session).is_some()),
            Some(Section::Bake) => show_mesh || state.file.as_ref().is_some_and(|node| node.has_mesh && node.animation.is_none()),
            Some(Section::Animation) => show_mesh || state.joint.is_some() || state.file.as_ref().is_some_and(|node| node.can_animate && !node.editing),
        };
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
    for (entity, space, hover, disabled, mut background, mut border, mut click) in &mut buttons {
        if changed { click.invalidate(); }
        if show_mesh == disabled {
            if show_mesh { commands.entity(entity).remove::<InteractionDisabled>(); }
            else { commands.entity(entity).insert(InteractionDisabled); }
        }
        let (next_background, next_border) = property_button_visual(if show_mesh { *hover } else { UiInteraction::None }, *space == state.space);
        background.set_if_neq(next_background);
        border.set_if_neq(next_border);
    }
    let pose = state.joint.as_ref().map(|joint| joint.local).or_else(|| state.file.as_ref().map(|file| file.pose)).or(state.pose);
    let frame = state.joint.as_ref().map(|_| EditFrame::joint()).or_else(|| state.file.as_ref().map(|file| file.frame))
        .or_else(|| state.pose.and_then(|_| chosen.as_ref()
        .filter(|object| is_mesh(object)).and_then(|object| frames.get(state.space, object, state.parent_in_glb))));
    let reference_changed = changed || frame != state.frame;
    state.frame = frame;
    let position = frame.zip(pose).map(|(frame, pose)| frame.position(pose)).filter(|point| point.is_finite());
    let displayed = frame.zip(pose).and_then(|(frame, pose)| frame.pose(pose));
    state.space_notice = if pose.is_none() { "" }
        else if frame.is_none() && state.space == Space::Glb { "源 GLB 父级坐标无法换算" }
        else if frame.is_none() { "当前引用的坐标尚未就绪" }
        else if displayed.is_none() { "当前坐标系的旋转和缩放无法精确表示，可编辑位置" }
        else { "" };
    let enabled = !reference_changed && !session.source_glb_busy
        && (state.file.as_ref().is_some_and(FileNode::pose_enabled)
            || show_mesh && state.editable_target(&browser, &editor, &session).is_some());
    for (entity, field, current, input, mut drag, disabled) in &mut fields {
        let next = match field.0.translation_axis() {
            Some(axis) => position.map(|position| position[axis]),
            None => displayed.map(|pose| value(pose, field.0)),
        };
        // 让上一代拖动先走完共享捕获的取消/松手，再把同一数值框交给新节点。
        let field_enabled = enabled && next.is_some() && (!disabled || scrub.entity != Some(entity));
        if field_enabled == disabled {
            if field_enabled {
                commands.entity(entity).remove::<NumericInputDisabled>();
            } else {
                commands.entity(entity).insert(NumericInputDisabled);
            }
        }
        if let Some(next) = next {
            let next = normalize_numeric_value(NumericValue::F32(next), input.0);
            let idle = active.entity != Some(entity) && scrub.entity != Some(entity);
            if idle && field.0.scale_axis().is_some() {
                let mut base = field.0.scrub_config(&settings, None, true);
                base.sensitivity = drag.sensitivity;
                drag.set_if_neq(node_scale_scrub(base, next.as_f32().unwrap()));
            }
            if reference_changed || idle && current.0 != next {
                values.write(NumericInputSetValue {
                    entity,
                    value: next,
                    cancel_edit: true,
                });
            }
        } else if reference_changed {
            values.write(NumericInputSetValue {
                entity,
                value: current.0,
                cancel_edit: true,
            });
        }
    }
}
