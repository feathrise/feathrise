//! 手动静置关节沿用资产树的文件身份、公共数值控件和结构命令。仅表单与当前骨骼选择留在工具中。
use super::{
    super::{AnimationEditorState, AssetPreviewState, DocumentState, gltf_tree::TreeView, structure_edits},
    context::Context, resources::RiggingState, types::*,
};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState,
    ui::{placement_transform::numeric_field_style, scene::FONT_PATH,
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}}};
use bevy::prelude::*;
use feathrise_editor_animation_model::data::{AnimationDocument, JointEdit, PreviewJoint};
use feathrise_editor_glb_model::rigging::RiggingOperations;
use feathrise_editor_ui::{
    EditorButtonClick, NumericInputCommitOutcome, NumericInputCommitted, NumericInputScrubConfig,
    NumericInputSetValue, NumericInputSpec, NumericScrubFieldOptions, NumericValue,
    localization::EditorLocale, spawn_numeric_scrub_field,
};
use std::{path::PathBuf, sync::{Arc, Weak}};

#[derive(Default)]
pub(super) struct Tool {
    root: PathBuf,
    path: String,
    tab: u64,
    source: Weak<AnimationDocument>,
    slot: usize,
    pending: Option<usize>,
    values: [f32; 7],
    refresh: bool,
    pub(super) dragged: bool,
}

impl Tool {
    pub(super) fn matches(&self, preview: &AssetPreviewState) -> bool {
        preview.selected_tab == Some(self.tab) && preview.selected_path.as_deref() == Some(&self.path)
            && preview.external_preview.is_none()
    }

    pub(super) fn count(&self) -> usize {
        self.source.upgrade().map_or(0, |doc| doc.skin_preview_topology().len())
    }

    pub(super) fn caption(&self, locale: EditorLocale) -> String {
        let Some(doc) = self.source.upgrade() else { return self.path.clone() };
        let joints = doc.skin_preview_topology();
        let Some(joint) = joints.get(self.slot) else { return locale.text("rig.manual.empty").to_owned() };
        let length = if joint.parent.is_some() { format!("{:.3}", self.translation().length()) } else { "—".into() };
        locale.format("rig.manual.selected", &[("slot", (self.slot + 1).to_string()),
            ("total", joints.len().to_string()), ("name", doc.nodes[joint.node].name.clone()), ("length", length)])
    }

    fn select(&mut self, slot: usize, doc: &Arc<AnimationDocument>) {
        let joints = doc.skin_preview_topology();
        self.slot = slot.min(joints.len().saturating_sub(1));
        self.source = Arc::downgrade(doc);
        self.refresh = true;
        self.values = [0.;7];
        if let Some(joint) = joints.get(self.slot) {
            let pose = doc.nodes[joint.node].rest_transform();
            let (x, y, z) = pose.rotation.to_euler(EulerRot::XYZ);
            self.values = [pose.translation.x, pose.translation.y, pose.translation.z,
                x.to_degrees(), y.to_degrees(), z.to_degrees(), joint.parent.map_or(0., |p| (p + 1) as f32)];
        }
    }

    fn translation(&self) -> Vec3 { Vec3::from_slice(&self.values[..3]) }

    /// 复用人形校正的标记池，显示当前关节所在页。翻页和点选均按当前文档的关节槽定位。
    fn start(&self) -> usize { self.slot / LANDMARKS.len() * LANDMARKS.len() }
    pub(super) fn selected(&self) -> usize { self.slot - self.start() }

    pub(super) fn point(&self, dot: usize) -> Option<Vec3> {
        let doc = self.source.upgrade()?;
        let slot = self.start() + dot;
        let joint = *doc.skin_preview_topology().get(slot)?;
        let local = if slot == self.slot { self.translation() } else { Vec3::from_array(doc.nodes[joint.node].translation) };
        Some(doc.joint_parent_world(slot)?.transform_point3(local))
    }

    pub(super) fn name(&self) -> Option<String> {
        let doc = self.source.upgrade()?;
        Some(doc.nodes[doc.skin_preview_topology().get(self.slot)?.node].name.clone())
    }

    pub(super) fn pick(&mut self, dot: usize) {
        if let Some(doc) = self.source.upgrade() { self.select(self.start() + dot, &doc); }
    }

    pub(super) fn move_to(&mut self, position: Vec3) {
        let Some(parent) = self.source.upgrade().and_then(|doc| doc.joint_parent_world(self.slot)) else { return; };
        let local = parent.inverse().transform_point3(position);
        if local.is_finite() {
            self.values[..3].copy_from_slice(&local.to_array());
            self.refresh = true;
        }
    }

    fn command(&self, action: ManualAction, joints: &[PreviewJoint]) -> Result<JointEdit, String> {
        use ManualAction::*;
        if action == Root { return Ok(JointEdit::Add { parent: None, offset: Vec3::ZERO }); }
        let node = joints.get(self.slot).ok_or("当前模型尚无选中关节")?.node;
        Ok(match action {
            Extrude => JointEdit::Add { parent: Some(node), offset: Vec3::Y * 0.2 },
            Apply => JointEdit::Rest { node, translation: self.translation(), rotation: Quat::from_euler(
                EulerRot::XYZ, self.values[3].to_radians(), self.values[4].to_radians(), self.values[5].to_radians()) },
            Parent => {
                let p = self.values[6];
                if p.fract() != 0. || p < 0. || p > joints.len() as f32 { return Err("父关节序号不存在".into()); }
                let parent = (p as usize).checked_sub(1).map(|slot| joints[slot].node);
                JointEdit::Reparent { node, parent }
            }
            Delete => JointEdit::Delete { node },
            Mirror => JointEdit::Mirror { node },
            _ => return Err("无效的关节操作".into()),
        })
    }
}

pub(super) fn mount(mut commands: Commands, assets: Option<Res<AssetServer>>, rows: Query<Entity, Added<ManualFields>>) {
    let Some(assets) = assets else { return; };
    for row in &rows {
        let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
        commands.entity(row).with_children(|parent| {
            for (index, label) in ["X", "Y", "Z", "RX", "RY", "RZ", "P"].into_iter().enumerate() {
                let step = if index < 3 { 0.01 } else { 1. };
                let options = NumericScrubFieldOptions::new(label, "", NumericValue::F32(0.),
                    NumericInputSpec::f32(if index == 6 { 0 } else { 3 }).with_step_buttons(false)
                        .with_live_update(false).with_replace_on_first_key(true),
                    NumericInputScrubConfig::linear(step, step, f32::MIN, f32::MAX, 1.))
                    .with_style(numeric_field_style(false));
                let field = spawn_numeric_scrub_field(parent, ManualField(index), font.clone(), options);
                parent.commands().entity(field).entry::<Node>().and_modify(|mut n| n.width = percent(100));
            }
        });
    }
}

pub(super) fn input(
    mut context: ParamSet<(
        Context, (TreeView, Res<SceneEditorState>),
        (ResMut<AnimationEditorState>, ResMut<SceneEditorSidebarState>, ResMut<SceneEditorState>),
    )>,
    mut state: ResMut<RiggingState>,
    session: Option<Res<EditorAuthoringSession>>,
    documents: Res<DocumentState>,
    weights: Option<Res<super::super::weights::WeightEditor>>,
    operations: Res<RiggingOperations>,
    clicks: Query<(&RigAction, &EditorButtonClick), Changed<EditorButtonClick>>,
    fields: Query<(Entity, &ManualField)>,
    mut commits: MessageReader<NumericInputCommitted>,
    mut values: MessageWriter<NumericInputSetValue>,
) {
    use ManualAction::*;
    let mut intent = clicks.iter().find_map(|(action, click)| match action {
        RigAction::Manual(action) if click.is_clicked() => Some(*action),
        _ => None,
    });
    if state.manual.is_none() && intent.is_none() { return; }
    let view = context.p0();
    if state.manual.as_ref().is_some_and(|tool| !tool.matches(&view.preview) || view.asset_root() != tool.root) {
        state.manual = None;
        state.drag = None;
        return;
    }
    if !view.can_input() || state.work.is_some() { return; }
    if state.manual.as_ref().is_some_and(|tool| tool.dragged) { intent = Some(Apply); }
    let opening = matches!(intent, Some(Open | FromMarkers));
    if !opening && !view.rigging_sidebar_shown() { return; }
    let (Some(tab), Some(path)) = (view.active_tab_id(), view.manual_path()) else { return; };
    let source = view.asset_root().join(path);
    let opening_tool = opening.then(|| Tool { root: view.asset_root().to_owned(), path: path.into(), tab, ..default() });
    let binding = intent.and_then(|_| {
        let (tree, editor) = context.p1();
        tree.menu_active(&editor).then(|| tree.freeze_file()).flatten()
    });
    let (mut animation, mut sidebar, mut editor) = context.p2();
    if intent == Some(Close) {
        state.manual = None;
        state.drag = None;
        sidebar.reveal_asset_properties();
        return;
    }
    if weights.as_deref().is_some_and(|weights| weights.dirty()) {
        if intent.is_some() { editor.status = "请先保存或丢弃调权草稿".into(); }
        return;
    }
    if let Some(tool) = opening_tool {
        state.panel_open = false;
        state.session = None;
        state.manual = Some(tool);
        sidebar.rigging_available = true;
        sidebar.right = EditorRightSidebarTab::Rigging;
        animation.playing = false;
    }
    let Some(tool) = state.manual.as_mut() else { return; };
    // 采用工作台会话键。磁盘快照经过 canonicalize，Windows 可能为其增加扩展路径前缀。
    let Some(doc) = animation.document_snapshot().filter(|doc| animation.author_path() == Some(source.as_path()) && !doc.read_only) else {
        if intent.is_some() { editor.status = "请先打开可写模型并结束外部动作预览".into(); }
        return;
    };
    let joints = doc.skin_preview_topology();
    if !std::ptr::eq(tool.source.as_ptr(), Arc::as_ptr(&doc)) {
        let slot = tool.pending.take().unwrap_or(tool.slot);
        tool.select(slot, &doc);
        if !opening { intent = None; } // 迟到的点击不能应用到刚换代的文档。
    }
    for commit in commits.read() {
        if commit.outcome == NumericInputCommitOutcome::Accepted
            && let Ok((_, axis)) = fields.get(commit.entity)
            && let Some(value) = commit.value.as_f32().filter(|value| value.is_finite()) {
            tool.values[axis.0] = value;
        }
    }
    if let Some(action) = intent && !opening {
        tool.dragged = false;
        if matches!(action, Previous | Next) && !joints.is_empty() {
            let step = if action == Previous { joints.len() - 1 } else { 1 };
            tool.select((tool.slot + step) % joints.len(), &doc);
        } else {
            let mut submit = || -> Result<(), String> {
                let binding = binding.as_ref().filter(|key| key.tab == tool.tab && key.path == tool.path)
                    .ok_or("请等待当前模型目录完成刷新")?;
                let edit = (action != Bind).then(|| tool.command(action, &joints)).transpose()?;
                let bind = operations.bind_manual;
                structure_edits::queue_from_if_changed(&mut animation, binding, session.as_deref().ok_or("缺少工程文档")?,
                    &documents, &doc, None, move |structure| {
                        if let Some(edit) = edit { structure.edit_joint(edit)?; }
                        else { bind(structure)?; }
                        Ok(true)
                    })
            };
            match submit() {
                Ok(()) => tool.pending = match action {
                    Root | Extrude => Some(joints.len()),
                    Delete => joints.get(tool.slot).and_then(|joint| joint.parent),
                    _ => None,
                },
                Err(error) => editor.status = error,
            }
        }
    }
    if std::mem::take(&mut tool.refresh) {
        for (entity, field) in &fields {
            values.write(NumericInputSetValue { entity, value: NumericValue::F32(tool.values[field.0]), cancel_edit: true });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quick_joint_drag_uses_the_press_and_lost_input_restores_the_original_pose() {
        use bevy::{ecs::system::RunSystemOnce, ui::RelativeCursorPosition};
        use crate::{authoring::test_support::{asset_pointer_canvas, quick_drag},
            ui::{asset_preview::AssetPreviewWorkspace, vegetation_preset_editor::VegetationPresetEditorState}};
        use feathrise_editor_core::PresetWorkspaceTab;

        let path = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb"));
        let doc = Arc::new(AnimationDocument::load(path).unwrap());
        for interrupted in [false, true] {
            let mut tool = Tool { path: "fixture.glb".into(), tab: 1, ..default() };
            tool.select(0, &doc);
            let before = tool.point(0).unwrap();
            let mut app = App::new();
            app.init_resource::<SceneEditorState>().init_resource::<SceneEditorSidebarState>()
                .init_resource::<VegetationPresetEditorState>().init_resource::<DocumentState>()
                .init_resource::<AssetPreviewWorkspace>()
                .insert_resource(AssetPreviewState { selected_tab: Some(1), selected_path: Some(tool.path.clone()), ..default() })
                .init_resource::<RiggingState>();
            app.world_mut().resource_mut::<RiggingState>().manual = Some(tool);
            app.world_mut().resource_mut::<VegetationPresetEditorState>().workspace.active_tab = PresetWorkspaceTab::AssetPreview;
            app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Rigging;
            let canvas = asset_pointer_canvas(&mut app, before);
            let end = Vec2::X * 0.08;
            let input = super::super::landmarks::input;
            let point = |app: &App| app.world().resource::<RiggingState>().manual.as_ref().unwrap().point(0).unwrap();
            if interrupted {
                app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
                app.world_mut().run_system_once(input).unwrap();
                app.world_mut().get_mut::<RelativeCursorPosition>(canvas).unwrap().normalized = Some(end);
                app.world_mut().run_system_once(input).unwrap();
                assert!(point(&app).x > before.x);
                *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
            } else {
                quick_drag(&mut app, Vec2::ZERO, end);
            }
            app.world_mut().run_system_once(input).unwrap();
            let state = app.world().resource::<RiggingState>();
            assert!(state.drag.is_none());
            assert_eq!(state.manual.as_ref().unwrap().dragged, !interrupted);
            if interrupted { assert!(point(&app).abs_diff_eq(before, 1e-6)); }
            else { assert!(point(&app).x > before.x); }
        }
    }

    use bevy::ecs::system::{IntoSystem, System};
    #[test]
    fn manual_skeleton_controls_share_workspace_resources() {
        let mut world = World::new();
        IntoSystem::into_system(input).initialize(&mut world);
        IntoSystem::into_system(super::super::systems::present).initialize(&mut world);
    }
}
