//! 新建形态键只维护局部位移表单，网格选择、姿态归还和输入都由公共工作台负责。

use super::{AnimationEditorState, DocumentState, gltf_tree::TreeView};
use crate::{
    SceneEditorSystemSet,
    authoring::{EditorAuthoringSession, mesh_edit::{MeshEditAction, MeshEditInput, MeshEditState, MorphSource}},
    resources::SceneEditorState,
    ui::{
        placement_transform::{
            numeric_field_style, property_button, property_button_visual, property_column,
        },
        scene::FONT_PATH,
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
        theme,
    },
};
use bevy::{
    prelude::*,
    text::{FontSourceTemplate, LineBreak},
    ui::InteractionDisabled,
};
use feathrise_editor_animation_model::host::AnimationHost;
use feathrise_editor_ui::{
    EditorButtonClick, NumericInputCommitOutcome, NumericInputCommitted, NumericInputScrubConfig,
    NumericInputSetValue, NumericInputSpec, NumericScrubFieldOptions, NumericValue, UiInteraction,
    localization::{EditorLocale, label_scene},
    metrics, spawn_numeric_scrub_field,
};

struct Edit {
    entered_mesh: bool,
    offset: Vec3,
}

#[derive(Resource, Default)]
pub(crate) struct Tool {
    source: Option<MorphSource>,
    edit: Option<Edit>,
}

impl Tool {
    #[cfg(feature = "validation")]
    pub(crate) fn editing_source(&self) -> Option<&MorphSource> {
        self.edit.as_ref().and(self.source.as_ref())
    }

    pub(crate) fn world_offset(&self, state: &MeshEditState) -> Option<Vec3> {
        let offset = self.edit.as_ref()?.offset;
        if offset == Vec3::ZERO || !self.source.as_ref()?.has_selection(state) { return None; }
        let world = state.native_model_base()?.world.transform_vector3(offset);
        world.is_finite().then_some(world)
    }

    fn finish(&mut self, state: &mut MeshEditState) {
        if self.edit.take().is_some_and(|edit| edit.entered_mesh)
            && self.source.as_ref().is_some_and(|source| source.matches(state))
        {
            state.request = Some(MeshEditAction::Toggle);
        }
    }
}

#[derive(Component, Clone, Copy)]
pub(crate) enum Action {
    Start,
    Apply,
    Cancel,
}

#[derive(Component, Clone, Copy)]
enum Part {
    Panel,
    Entry,
    Form,
}

#[derive(Component, Clone, Copy, Default)]
struct Hint;

#[derive(Component, Clone, Copy, Default)]
struct Offsets;

#[derive(Component, Clone, Copy)]
pub(super) struct Axis(usize);

pub(super) fn panel() -> impl Scene {
    let button = |label, action| property_button(label, action, 0.0);
    bsn! {
        ~{Part::Panel} ~{Node { display: Display::None, ..property_column() }}
        Children [
            ~{Part::Entry} ~{Node { display: Display::None, ..property_column() }}
            Children [@button("新建形态键", Action::Start)]--
            ~{Part::Form} ~{Node { display: Display::None, ..property_column() }}
            Children [
                Hint Text("") TextLayout { linebreak: LineBreak::AnyCharacter } Pickable::IGNORE
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                    font_size: px(metrics::FONT_HINT) } TextColor(theme::TEXT_MUTED)--
                Text("模型局部偏移") @label_scene("模型局部偏移") Pickable::IGNORE
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                    font_size: px(metrics::FONT_HINT) } TextColor(theme::TEXT_PRIMARY)--
                Offsets ~{property_column()}--
                Node { width: percent(100), column_gap: px(3) }
                Children [@button("应用形态键", Action::Apply)-- @button("取消", Action::Cancel)]
            ]
        ]
    }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<Tool>()
        .add_systems(
            Update,
            input
                // 按已显示的树选区接收点击，切换标签和数字提交先完成。进出工作台与 Tab 共用请求。
                .after(super::workspace::actions)
                .after(feathrise_editor_ui::EditorUiSystemSet::NumericInput)
                .before(MeshEditInput)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            (mount_offsets, present).in_set(SceneEditorSystemSet::Presentation),
        )
        .add_systems(Update, sync_base_mesh.after(MeshEditInput).in_set(SceneEditorSystemSet::Input));
}

#[cfg(test)]
pub(crate) fn install_base_mesh_sync_for_test(app: &mut App) {
    app.add_systems(Update, sync_base_mesh.after(MeshEditInput));
}

fn sync_base_mesh(
    mut tool: ResMut<Tool>,
    mesh_edit: Option<Res<MeshEditState>>,
    surface: Option<Res<super::surface_projection::SurfaceProjection>>,
    rigging: Option<Res<super::rigging::RiggingState>>,
    preview: Option<Res<super::AssetPreviewState>>,
    sidebar: Option<Res<SceneEditorSidebarState>>,
    mut host: ResMut<AnimationHost>,
    mut animation: ResMut<AnimationEditorState>,
) {
    if tool.edit.is_some() && !tool.source.as_ref().zip(mesh_edit.as_deref())
        .is_some_and(|(source, state)| source.matches(state))
    {
        tool.edit = None;
    }
    // 场景和 GLB 共用静置画面及动画占用门，保留文件的默认形态权重。
    let owns_viewport = mesh_edit.as_deref().is_some_and(|state|
        state.active() || state.pending_scene_entry().is_some())
        || surface.as_deref().is_some_and(|surface| surface.held_modeling_node().is_some())
        // 手动骨架的点位和逆绑定都针对静置姿态，不能叠加在暂停的动画帧上。
        || sidebar.is_some_and(|bar| bar.right == EditorRightSidebarTab::Rigging)
            && rigging.zip(preview).is_some_and(|(state, preview)| state.manual_active(&preview));
    if host.geometry_owns_viewport != owns_viewport {
        host.geometry_owns_viewport = owns_viewport;
        animation.playing = false;
    }
}

fn mount_offsets(
    mut commands: Commands,
    assets: Option<Res<AssetServer>>,
    rows: Query<Entity, Added<Offsets>>,
) {
    let Some(assets) = assets else {
        return;
    };
    for row in &rows {
        let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
        commands.entity(row).with_children(|parent| {
            for (axis, label) in ["X", "Y", "Z"].into_iter().enumerate() {
                let options = NumericScrubFieldOptions::new(
                    label,
                    "",
                    NumericValue::F32(0.0),
                    NumericInputSpec::f32(3)
                        .with_step_buttons(false)
                        .with_live_update(false)
                        .with_replace_on_first_key(true),
                    NumericInputScrubConfig::linear(0.01, 0.001, f32::MIN, f32::MAX, 1.0),
                )
                .with_style(numeric_field_style(false));
                let field = spawn_numeric_scrub_field(parent, Axis(axis), font.clone(), options);
                parent
                    .commands()
                    .entity(field)
                    .entry::<Node>()
                    .and_modify(|mut node| node.width = percent(100));
            }
        });
    }
}

pub(super) fn input(
    mut context: ParamSet<(TreeView, ResMut<AnimationEditorState>)>,
    documents: Res<DocumentState>,
    session: Option<Res<EditorAuthoringSession>>,
    mut editor: ResMut<SceneEditorState>,
    mut mesh_edit: ResMut<MeshEditState>,
    mut tool: ResMut<Tool>,
    mut actions: Query<(&Action, &mut EditorButtonClick), Without<InteractionDisabled>>,
    fields: Query<(Entity, &Axis)>,
    mut commits: MessageReader<NumericInputCommitted>,
    mut values: MessageWriter<NumericInputSetValue>,
    reveal: Option<Res<crate::ui::gltf_browser::TreeReveal>>,
) {
    use crate::ui::gltf_browser::SourceTool;
    let mut requested = None;
    let source = {
        // 树可能读取同一动画草稿。固化选中图元后，才借用会话写入修改。
        let tree = context.p0();
        if tree.menu_active(&editor) && !editor.scene_transition_in_progress {
            requested = reveal.as_ref().and_then(|reveal| reveal.ready_tool.as_ref())
                .filter(|(file, _)| tree.file_binding_matches(file)).map(|(_, action)| *action);
            tree.morph_source()
        } else {
            None
        }
    };
    if source != tool.source {
        tool.source = source;
        tool.edit = None;
        for (_, mut click) in &mut actions {
            click.invalidate();
        }
    }

    for commit in commits.read() {
        if let Some(edit) = tool.edit.as_mut()
            && commit.outcome == NumericInputCommitOutcome::Accepted
            && let Ok((_, axis)) = fields.get(commit.entity)
            && let Some(value) = commit.value.as_f32().filter(|value| value.is_finite())
        {
            edit.offset[axis.0] = value;
        }
    }

    if requested == Some(SourceTool::Mesh) && !mesh_edit.active() && mesh_edit.request.is_none() {
        mesh_edit.request = Some(MeshEditAction::Toggle);
    }
    let mut animation = context.p1();
    let start = matches!(requested, Some(SourceTool::Morph(_))).then_some(Action::Start);
    for action in actions.iter().filter_map(|(action, click)| click.is_clicked().then_some(*action)).chain(start) {
        match action {
            Action::Start if tool.source.is_some() && !mesh_edit.moving() && mesh_edit.request.is_none() => {
                let entered_mesh = !mesh_edit.active();
                if entered_mesh {
                    mesh_edit.request = Some(MeshEditAction::Toggle);
                }
                tool.edit = Some(Edit { entered_mesh, offset: Vec3::ZERO });
                for (entity, _) in &fields {
                    values.write(NumericInputSetValue {
                        entity,
                        value: NumericValue::F32(0.0),
                        cancel_edit: true,
                    });
                }
            }
            Action::Cancel => tool.finish(&mut mesh_edit),
            Action::Apply => {
                let Some(((source, edit), session)) = tool
                    .source
                    .as_ref()
                    .zip(tool.edit.as_ref())
                    .zip(session.as_deref())
                else {
                    continue;
                };
                if edit.offset == Vec3::ZERO { continue; }
                match source.queue(&mesh_edit, edit.offset, &mut animation, session, &documents) {
                    Ok(()) => tool.finish(&mut mesh_edit),
                    Err(error) => editor.status = error,
                }
            }
            _ => {}
        }
    }
}

fn present(
    tool: Res<Tool>,
    mesh_edit: Res<MeshEditState>,
    locale: Option<Res<EditorLocale>>,
    mut sections: Query<(&Part, &mut Node)>,
    mut hint: Query<&mut Text, With<Hint>>,
    mut buttons: Query<(
        Entity,
        &Action,
        &UiInteraction,
        &mut BackgroundColor,
        &mut BorderColor,
        Has<InteractionDisabled>,
    )>,
    mut commands: Commands,
) {
    let active = tool.edit.as_ref();
    for (part, mut node) in &mut sections {
        let visible = match part {
            Part::Panel => tool.source.is_some(),
            Part::Entry => tool.source.is_some() && active.is_none(),
            Part::Form => active.is_some(),
        };
        let display = if visible {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    let selected = active.is_some() && tool.source.as_ref().is_some_and(|source| source.has_selection(&mesh_edit));
    if active.is_some() {
        let source = if selected {
            "调整局部偏移后应用"
        } else {
            "在模型上选取基础网格的点、边或面"
        };
        let message = locale
            .as_deref()
            .copied()
            .unwrap_or_default()
            .editor_label(source);
        for mut text in &mut hint {
            if text.as_str() != message {
                text.0 = message.to_owned();
            }
        }
    }
    for (entity, button, interaction, mut background, mut border, disabled) in &mut buttons {
        let blocked = matches!(button, Action::Apply)
            && !(selected && active.is_some_and(|edit| edit.offset != Vec3::ZERO))
            || matches!(button, Action::Start) && mesh_edit.moving();
        if blocked != disabled {
            if blocked {
                commands.entity(entity).insert(InteractionDisabled);
            } else {
                commands.entity(entity).remove::<InteractionDisabled>();
            }
        }
        let (fill, stroke) = property_button_visual(*interaction, false);
        background.set_if_neq(fill);
        border.set_if_neq(stroke);
    }
}
