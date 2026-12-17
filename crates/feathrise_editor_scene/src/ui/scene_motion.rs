//! 场景动画在原视口预览摆放姿势与材质，再将当前帧写入所选通道。

mod controls;
mod input;
mod keys;
mod name;
mod overview;
pub(in crate::ui) mod preview;
mod tree;
#[cfg(feature = "validation")]
pub mod validation;

use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_core::{EditorHostOverlay, PresetWorkspaceState, PresetWorkspaceTab, animation_timeline::KeyingTracks};
use feathrise_scene_content::{SceneId, SceneMotionMaterialSample, ScenePlacementRecord};
use std::collections::HashMap;
use crate::{
    SceneEditorSystemSet,
    authoring::{EditorAuthoringSession, EditorSceneDraft, placement_pose::placement_rotation_degrees,
        scene_motion::{SceneMotionPlayback, SceneMotionKey, SceneMotionTrack}},
    resources::SceneEditorState,
    ui::{gltf_browser::EditorGltfBrowserState},
    viewport::{multi_select::PlacementSelectionSet, placement_move::PlacementMoveState},
};

pub(super) use controls::entry;
pub(in crate::ui) use name::{ClipNameHeading, clip_name_row};
const FPS: u32 = 30;

/// 动画选中身份独立于工作台仍需使用的摆放姿势目标。
pub(super) fn selected_clip_name<'a>(browser: &EditorGltfBrowserState, draft: &'a EditorSceneDraft) -> Option<&'a str> {
    draft.placement_glb_hash.as_ref()?;
    draft.motion.clip_name_for(browser.selected_scene_animation(&draft.scene_id)?)
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneMotionButton {
    Open, CopyId, ToggleAutoPlay,
    #[cfg(feature = "validation")] Close,
    #[cfg(feature = "validation")] First, #[cfg(feature = "validation")] TogglePlay,
    #[cfg(feature = "validation")] CyclePlayback, #[cfg(feature = "validation")] InsertKey,
    #[cfg(feature = "validation")] Fit, #[cfg(feature = "validation")] SelectPosition,
    #[cfg(feature = "validation")] SelectRotation, #[cfg(feature = "validation")] SelectScale,
}

#[cfg(feature = "validation")]
pub use feathrise_editor_animation_model::assembly::ClipFrameField as SceneMotionField;

/// 主场景树双击冻结的片段，交给当前场景原有工作台统一核对和打开。
#[derive(Message)]
pub(super) struct OpenSceneAnimation(pub(super) super::scene_context_menu::SceneObjectTarget);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel { Position, Rotation, Scale, MaterialColor, MaterialRoughness }

impl Channel {
    const COUNT: usize = 5;
    const ALL: [Self; Self::COUNT] =
        [Self::Position, Self::Rotation, Self::Scale, Self::MaterialColor, Self::MaterialRoughness];

    fn index(self) -> usize {
        self as usize
    }

    fn is_material(self) -> bool {
        matches!(self, Self::MaterialColor | Self::MaterialRoughness)
    }

    fn supported_by(self, record: &ScenePlacementRecord) -> bool {
        !self.is_material() || supports_material(record)
    }

    fn path(self) -> &'static str {
        match self {
            Self::Position => "translation",
            Self::Rotation => "rotation",
            Self::Scale => "scale",
            Self::MaterialColor => "baseColorFactor",
            Self::MaterialRoughness => "roughnessFactor",
        }
    }

    fn keys(self, track: &SceneMotionTrack) -> &[SceneMotionKey] {
        match self {
            Self::Position => &track.position, Self::Rotation => &track.rotation, Self::Scale => &track.scale,
            Self::MaterialColor => &track.material.color, Self::MaterialRoughness => &track.material.roughness,
        }
    }

    fn keys_mut(self, track: &mut SceneMotionTrack) -> &mut Vec<SceneMotionKey> {
        match self {
            Self::Position => &mut track.position, Self::Rotation => &mut track.rotation, Self::Scale => &mut track.scale,
            Self::MaterialColor => &mut track.material.color, Self::MaterialRoughness => &mut track.material.roughness,
        }
    }
}

fn supports_material(record: &ScenePlacementRecord) -> bool {
    !SceneMotionMaterialSample::base(&record.asset_target).is_empty()
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    scene_id: SceneId,
    placement_id: String,
}

impl Target {
    fn new(scene: &SceneId, record: &ScenePlacementRecord) -> Self {
        Self { scene_id: scene.clone(), placement_id: record.id.clone() }
    }

    fn matches(&self, scene: &SceneId, id: &str) -> bool {
        &self.scene_id == scene && self.placement_id == id
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SceneAnimationFramePose {
    pub(crate) translation: [f32; 3],
    pub(crate) rotation_degrees: [f32; 3],
    pub(crate) scale: [f32; 3],
    material: SceneMotionMaterialSample,
    base_material: SceneMotionMaterialSample,
}

impl SceneAnimationFramePose {
    fn base(record: &ScenePlacementRecord) -> Self {
        Self {
            translation: record.translation, rotation_degrees: placement_rotation_degrees(record), scale: record.scale,
            // 未键控的属性仍显示静态材质。只有曲线或临时编辑需要接管实际渲染材质。
            material: SceneMotionMaterialSample::default(),
            base_material: SceneMotionMaterialSample::base(&record.asset_target),
        }
    }

    pub(crate) fn color(self) -> Option<[f32; 3]> {
        self.material.color.or(self.base_material.color)
    }

    pub(crate) fn roughness(self) -> Option<f32> {
        self.material.roughness.or(self.base_material.roughness)
    }

    fn channel_value(self, channel: Channel) -> Option<[f32; 3]> {
        match channel {
            Channel::Position => Some(self.translation),
            Channel::Rotation => Some(self.rotation_degrees),
            Channel::Scale => Some(self.scale),
            Channel::MaterialColor => self.color(),
            Channel::MaterialRoughness => self.roughness().map(|value| [value, 0.0, 0.0]),
        }
    }

    pub(crate) fn rotation(self) -> Quat {
        let [x, y, z] = self.rotation_degrees.map(f32::to_radians);
        Quat::from_euler(EulerRot::XYZ, x, y, z)
    }
}

#[derive(Default)]
struct PoseDraft {
    position: Option<[f32; 3]>,
    rotation: Option<[f32; 3]>,
    scale: Option<[f32; 3]>,
    material: SceneMotionMaterialSample,
    // 只有实际调整才请求自动插帧。切换开关不会直接提交原有草稿。
    auto_insert: bool,
}

impl PoseDraft {
    fn is_empty(&self) -> bool {
        self.position.is_none() && self.rotation.is_none() && self.scale.is_none() && self.material.is_empty()
    }

    fn values(&self) -> [Option<[f32; 3]>; Channel::COUNT] {
        [self.position, self.rotation, self.scale, self.material.color, self.material.roughness.map(|value| [value, 0.0, 0.0])]
    }

    fn clear_keyed_value(&mut self, channel: Channel, value: [f32; 3]) {
        let same = |draft: &mut [f32; 3]| *draft == value;
        match channel {
            Channel::Position => { self.position.take_if(same); }
            Channel::Rotation => { self.rotation.take_if(same); }
            Channel::Scale => { self.scale.take_if(same); }
            Channel::MaterialColor => { self.material.color.take_if(same); }
            Channel::MaterialRoughness => { self.material.roughness.take_if(|draft| *draft == value[0]); }
        }
    }
}

/// 场景默认给摆放插入位置和旋转。其余操作沿用工作台的通道选择规则。
struct PlacementTracks {
    rows: KeyingTracks,
    primary: Option<usize>,
}

impl Default for PlacementTracks {
    fn default() -> Self {
        let mut rows = KeyingTracks::default();
        let mut primary = None;
        rows.select(&mut primary, Channel::Rotation.index(), false);
        rows.select(&mut primary, Channel::Position.index(), true);
        Self { rows, primary }
    }
}

/// 帧率只决定帧的显示与吸附。倍率只影响此工作台的预览时钟，两项均不写入场景 GLB。
struct PreviewClock { fps: u32, speed: f32 }

impl Default for PreviewClock {
    fn default() -> Self { Self { fps: FPS, speed: 1.0 } }
}

#[derive(Resource, Default)]
pub(crate) struct Workbench {
    clock: PreviewClock,
    scene: Option<SceneId>,
    clip_id: Option<String>,
    target: Option<Target>,
    seconds: f64,
    elapsed: f64,
    // 预览也可切换播放方式，仅在编辑时显式修改才产生场景历史。
    preview_mode: Option<SceneMotionPlayback>,
    playing: bool,
    editing: bool,
    pose: Option<preview::PreviewPose>,
    // 两个索引交替使用，在选择与热重载换根时只还原已接管的场景对象。
    previews: HashMap<Entity, preview::PreviewPose>,
    current_previews: HashMap<Entity, preview::PreviewPose>,
    sampled: Option<SceneAnimationFramePose>,
    draft: PoseDraft,
    keying_tracks: PlacementTracks,
    keys: keys::Selection,
    selection_revision: Option<u64>,
    clipboard: Option<keys::Clipboard>,
    pending_keys: Option<keys::Pending>,
    wheel_owned: bool,
    // 时间轴先消费按键，公共分派只接受同一场景修订上的命令。
    pub(super) document_command: Option<(SceneId, u64, feathrise_editor_core::EditorShortcutAction)>,
}

impl Workbench {
    pub(crate) fn editing_keys(&self) -> bool { self.pending_keys.is_some() }

    pub(crate) fn owns_wheel(&self) -> bool { self.wheel_owned }

    pub(super) fn shows_clip(&self, scene: &SceneId, clip: &str) -> bool {
        self.scene.as_ref() == Some(scene) && self.clip_id.as_deref() == Some(clip)
    }

    pub(crate) fn owns(&self, scene: &SceneId, id: &str) -> bool {
        self.target.as_ref().is_some_and(|target| target.matches(scene, id))
    }

    pub(crate) fn can_pose(&self, scene: &SceneId, id: &str) -> bool {
        self.editing && self.owns(scene, id) && self.sampled.is_some() && !self.playing
    }

    pub(crate) fn frame_time(&self) -> f64 { self.seconds }

    fn keys_channel(&self, channel: Channel) -> bool { self.keying_tracks.rows.contains(channel.index()) }

    fn select_track(&mut self, channel: Channel, additive: bool) {
        self.keying_tracks.rows.select(&mut self.keying_tracks.primary, channel.index(), additive);
    }

    fn active_channel(&self, record: &ScenePlacementRecord) -> Option<Channel> {
        self.keying_tracks.primary.into_iter().chain(self.keying_tracks.rows.iter())
            .map(|index| Channel::ALL[index]).find(|channel| channel.supported_by(record))
    }

    fn selected_key_time(&self, record: &ScenePlacementRecord) -> Option<f32> {
        if self.keys.len() != 1 { return None; }
        let &[(row, start, end)] = self.keys.get(&record.id)?.0.as_slice() else { return None; };
        (start == end && row == self.active_channel(record)?.index()).then_some(start)
    }

    fn has_keying_tracks(&self, record: &ScenePlacementRecord) -> bool {
        Channel::ALL.into_iter().any(|channel| self.keys_channel(channel) && channel.supported_by(record))
    }

    pub(crate) fn pose_for(&self, record: &ScenePlacementRecord, scene: &SceneId) -> Option<SceneAnimationFramePose> {
        if !self.owns(scene, &record.id) { return None; }
        let sampled = self.sampled?;
        Some(SceneAnimationFramePose {
            translation: self.draft.position.unwrap_or(sampled.translation),
            rotation_degrees: self.draft.rotation.unwrap_or(sampled.rotation_degrees),
            scale: self.draft.scale.unwrap_or(sampled.scale),
            material: SceneMotionMaterialSample {
                color: self.draft.material.color.or(sampled.material.color),
                roughness: self.draft.material.roughness.or(sampled.material.roughness),
            },
            ..sampled
        })
    }

    pub(crate) fn set_position(&mut self, scene: &SceneId, id: &str, value: [f32; 3]) -> bool {
        if !self.can_pose(scene, id) || !Vec3::from_array(value).is_finite() { return false; }
        self.draft.position = self.sampled.filter(|pose| pose.translation != value).map(|_| value);
        self.draft.auto_insert = true;
        true
    }

    pub(crate) fn set_rotation(&mut self, scene: &SceneId, id: &str, value: [f32; 3]) -> bool {
        if !self.can_pose(scene, id) || !Vec3::from_array(value).is_finite() { return false; }
        self.draft.rotation = self.sampled.filter(|pose| pose.rotation_degrees != value).map(|_| value);
        self.draft.auto_insert = true;
        true
    }

    pub(crate) fn set_scale(&mut self, scene: &SceneId, id: &str, value: [f32; 3]) -> bool {
        if !self.can_pose(scene, id) || value.into_iter().any(|axis| !(0.001..=1_000.0).contains(&axis)) { return false; }
        self.draft.scale = self.sampled.filter(|pose| pose.scale != value).map(|_| value);
        self.draft.auto_insert = true;
        true
    }

    pub(crate) fn set_material_color(&mut self, scene: &SceneId, id: &str, value: [f32; 3]) -> bool {
        if !self.can_pose(scene, id) || value.into_iter().any(|axis| !(0.0..=1.0).contains(&axis)) { return false; }
        let Some(sampled) = self.sampled.and_then(SceneAnimationFramePose::color) else { return false; };
        self.draft.material.color = (sampled != value).then_some(value);
        self.draft.auto_insert = true;
        true
    }

    pub(crate) fn set_material_roughness(&mut self, scene: &SceneId, id: &str, value: f32) -> bool {
        if !self.can_pose(scene, id) || !(0.0..=1.0).contains(&value) { return false; }
        let Some(sampled) = self.sampled.and_then(SceneAnimationFramePose::roughness) else { return false; };
        self.draft.material.roughness = (sampled != value).then_some(value);
        self.draft.auto_insert = true;
        true
    }

    fn seek(&mut self, seconds: f64, duration: f32) {
        let seconds = seconds.clamp(0.0, f64::from(duration));
        // 取另一帧时清除尚未插入的姿势，已写入的通道只由历史修改。
        if self.seconds != seconds || self.playing {
            self.draft = PoseDraft::default();
            self.sampled = None;
        }
        self.seconds = seconds;
        self.elapsed = seconds;
        self.playing = false;
    }

    fn target(&mut self, target: Option<Target>) {
        if self.target == target { return; }
        self.target = target;
        self.sampled = None;
        self.draft = PoseDraft::default();
    }

    fn target_for_selection(&mut self, scene: &SceneId, target: Option<Target>,
        mesh: Option<&crate::ui::gltf_browser::EditorGltfMeshSelection>) {
        if target.is_none() && mesh.is_some_and(|mesh| self.owns(scene, &mesh.placement_id)) {
            // 进入同一摆放的 GLB 子节点只是暂离场景姿势；已摆但未插帧的草稿不能丢失。
            self.sampled = None;
        } else {
            self.target(target);
        }
    }

    fn open(&mut self, scene: &SceneId, clip_id: Option<&str>, editing: bool) {
        if self.scene.as_ref() != Some(scene) || self.clip_id.as_deref() != clip_id {
            self.close();
            self.scene = Some(scene.clone());
            self.clip_id = clip_id.map(str::to_owned);
        }
        // 重新双击同一片段也回到预览。保留原播放头，编辑权限只能由明确的编辑操作开启。
        self.playing = false;
        self.preview_mode = None;
        self.elapsed = self.seconds;
        self.editing = editing;
    }

    fn close(&mut self) {
        self.editing = false;
        self.scene = None;
        self.clip_id = None;
        self.target(None);
        self.seconds = 0.0;
        self.elapsed = 0.0;
        self.playing = false;
        self.preview_mode = None;
        self.keys = Default::default();
        self.selection_revision = None;
        self.keying_tracks = PlacementTracks::default();
        // 关窗后由预览归还实际渲染根，以免覆盖新一代摆放。
    }
}

#[derive(SystemParam)]
struct Context<'w> {
    workspace: Res<'w, PresetWorkspaceState>,
    browser: Res<'w, EditorGltfBrowserState>,
    mesh_edit: Res<'w, crate::authoring::mesh_edit::MeshEditState>,
    selection: Res<'w, PlacementSelectionSet>,
    moving: Res<'w, PlacementMoveState>,
    host: Option<Res<'w, EditorHostOverlay>>,
    host_page: Option<Res<'w, crate::workbench::WorkbenchHostPageState>>,
    media: Option<Res<'w, crate::ui::asset_preview::AssetPreviewWorkspace>>,
    documents: Option<Res<'w, crate::ui::asset_preview::documents::DocumentState>>,
    cinematic: Option<Res<'w, crate::ui::asset_preview::documents::cinematic::CinematicPreview>>,
}

/// IME 标志只覆盖组合输入，普通文本焦点也应独占快捷键。
#[derive(SystemParam)]
struct TextFocus<'w, 's> {
    focus: Option<ResMut<'w, bevy::input_focus::InputFocus>>,
    fields: Query<'w, 's, (), Or<(With<feathrise_editor_core::EditorTextInput>, With<bevy::text::EditableText>)>>,
}

impl TextFocus<'_, '_> {
    fn active(&self) -> bool {
        self.focus.as_ref().and_then(|focus| focus.get()).is_some_and(|entity| self.fields.contains(entity))
    }
}

impl Context<'_> {
    fn scene<'a>(&self, editor: &SceneEditorState, session: &'a EditorAuthoringSession) -> Option<&'a SceneId> {
        if !editor.open || editor.close_requested || editor.scene_transition_in_progress
            || editor.pending_scene_transition.is_some() || self.workspace.active_tab != PresetWorkspaceTab::Scene
            || self.host_page.as_ref().is_some_and(|page| page.active)
            || self.mesh_edit.active() || self.mesh_edit.pending_scene_entry().is_some()
            || self.media.as_ref().is_some_and(|media| media.central_active || media.scene_animation.is_some())
            || self.documents.as_ref().is_some_and(|docs| docs.cinematic_in_scene(editor, self.workspace.active_tab))
            || self.cinematic.as_ref().is_some_and(|preview| preview.scene_overridden)
        { return None; }
        let draft = session.draft.as_ref()?;
        (editor.selected_scene_id.as_ref() == Some(&draft.scene_id)).then_some(&draft.scene_id)
    }

    fn record<'a>(&self, editor: &SceneEditorState, session: &'a EditorAuthoringSession) -> Option<(&'a SceneId, &'a ScenePlacementRecord)> {
        let scene = self.scene(editor, session)?;
        if self.selection.members.len() > 1 || self.browser.selection.is_some() { return None; }
        let id = self.browser.transform_placement_id()?;
        let record = self.placement(session, id)?;
        Self::can_target(record).then_some((scene, record))
    }

    fn can_target(record: &ScenePlacementRecord) -> bool {
        record.editor.selectable() && record.terrain_patch.is_none() && record.courtyard.is_none()
            && record.building_preset_id.is_none() && record.water_surfaces.is_empty()
    }

    fn placement<'a>(&self, session: &'a EditorAuthoringSession, id: &str) -> Option<&'a ScenePlacementRecord> {
        placement_record(&self.browser, session, id)
    }

    fn can_edit(&self, editor: &SceneEditorState, session: &EditorAuthoringSession) -> bool {
        !session.saving && !editor.new_scene_dialog_open && !editor.unsaved_changes_confirmation_open()
            && !self.mesh_edit.active() && self.mesh_edit.pending_scene_entry().is_none() && !self.moving.owns_mouse()
            && self.host.as_ref().is_none_or(|host| !host.active)
    }
}

pub(in crate::ui) fn placement_record<'a>(
    browser: &EditorGltfBrowserState, session: &'a EditorAuthoringSession, id: &str,
) -> Option<&'a ScenePlacementRecord> {
    if browser.duplicate_placement_ids.contains(id) { return None; }
    let index = browser.placement_record_index(id, session.placement_structure_revision)?;
    session.draft.as_ref()?.placements.placements.get(index).filter(|record| record.id == id)
}

pub(crate) fn install(app: &mut App) {
    if !app.is_plugin_added::<feathrise_editor_ui::animation_timeline::TimelineDockInputPlugin>() {
        app.add_plugins(feathrise_editor_ui::animation_timeline::TimelineDockInputPlugin);
    }
    app.init_resource::<Workbench>()
        .init_resource::<tree::SceneTimeline>()
        .init_resource::<feathrise_editor_animation_model::assembly::SceneTimelineHost>()
        .init_resource::<bevy::clipboard::Clipboard>()
        .add_systems(Update, (keys::finish, tree::build, controls::project).chain()
            .before(feathrise_editor_animation_model::assembly::AnimationSystems::ProjectTimeline)
            .in_set(feathrise_editor_ui::animation_timeline::TimelineViewInputSet::Prepare)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, tree::select
            .in_set(feathrise_editor_ui::animation_timeline::TimelineViewInputSet::Apply)
            .after(super::scene_layers::read_tree_selection)
            .after(super::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .before(super::scene_context_menu::SceneMenuDispatch)
            .run_if(crate::scene_browser_general_input_available)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, input::input
            .in_set(feathrise_editor_ui::animation_timeline::TimelineViewInputSet::Apply)
            .before(super::systems::scroll_editor_side_panels)
            .after(super::asset_preview::animation::SceneAnimationOpen)
            .after(super::scene_context_menu::SceneMenuDispatch)
            // 点插帧会使右栏数值框失焦。先接收同一帧的提交，再采样姿势。
            .after(crate::ui::placement_transform::handle_placement_transform_numeric_input)
            // I、空格及 Delete 在当前时间轴受理后由它消费，不泄漏给可配置场景快捷键。
            .before(crate::ui::actions::handle_editor_shortcuts)
            .before(crate::authoring::apply_undo_redo)
            .run_if(crate::scene_browser_general_input_available)
            .in_set(SceneEditorSystemSet::Input));
    controls::install(app);
    name::install(app);
}
