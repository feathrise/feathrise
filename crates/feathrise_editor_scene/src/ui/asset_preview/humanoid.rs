//! 独立 GLB 根行的基础人形创建器。只在确认时提交一次结构编辑，关闭或换文档直接丢弃表单。
use super::{
    AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, DocumentState,
    gltf_tree::TreeItemBinding, structure_edits,
};
use crate::{
    SceneEditorSystemSet,
    authoring::EditorAuthoringSession,
    resources::SceneEditorState,
    ui::{
        placement_transform::numeric_field_style,
        scene::FONT_PATH,
        scene_context_menu::{SceneContextMenuState, SceneMenuAction, SceneMenuDispatch},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
};
use bevy::{prelude::*, ui::RelativeCursorPosition};
use feathrise_editor_animation_model::data::{AnimationDocument, HumanoidPose, HumanoidSpec};
use feathrise_editor_ui::{
    EditorButtonClick, EditorScrollArea, NumericInputCommitOutcome, NumericInputCommitted,
    NumericInputScrubConfig, NumericInputSetValue, NumericInputSpec, NumericScrubFieldOptions,
    NumericValue, colors, dialog_compact_button_style, spawn_custom_text_button,
    spawn_numeric_scrub_field,
};
use std::sync::Arc;

#[derive(Component, Clone, Default)]
struct Panel;
#[derive(Component)]
pub(super) struct Field(pub(super) usize);
#[derive(Component)]
struct Status;
#[derive(Component, Clone, Copy, PartialEq)]
pub(super) enum Action {
    Pose,
    Create,
    Cancel,
}

struct Form {
    binding: TreeItemBinding,
    source: Arc<AnimationDocument>,
    path: std::path::PathBuf,
    spec: HumanoidSpec,
}

fn values(s: HumanoidSpec) -> [f32; 6] {
    [s.height, s.shoulders, s.waist, s.heads, s.arm, s.leg]
}

pub(super) fn install(app: &mut App) {
    app.add_systems(
        Update,
        input
            .after(SceneMenuDispatch)
            .in_set(SceneEditorSystemSet::Input),
    );
}

/// 放在文件根行下，和树共用侧栏，矮窗口可滚动表单，仍能从视口检查模型。
pub(in crate::ui) fn panel() -> impl Scene {
    bsn! {
        Panel RelativeCursorPosition::default() ScrollPosition::default() EditorScrollArea
        Node { display: Display::None, width: percent(100), min_width: px(0),
            max_height: percent(80), flex_direction: FlexDirection::Column, row_gap: px(4),
            padding: UiRect::all(px(5)), overflow: Overflow::scroll_y() }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
    }
}

fn build(parent: &mut ChildSpawnerCommands, font: Handle<Font>, spec: HumanoidSpec) {
    let label = |s: &str| {
        (
            Text::new(s),
            TextFont {
                font: font.clone().into(),
                font_size: px(12).into(),
                ..default()
            },
            TextColor(colors::TEXT_PRIMARY),
            TextLayout::linebreak(LineBreak::AnyCharacter),
        )
    };
    parent.spawn(label("基础人形 · 修改身高会等比缩放"));
    let fields = [
        "身高",
        "肩宽",
        "腰围",
        "头身比",
        "臂长（含手）",
        "腿长（内侧）",
    ];
    for (i, name) in fields.into_iter().enumerate() {
        let step = if i == 3 { 0.1 } else { 0.01 };
        let options = NumericScrubFieldOptions::new(
            name,
            if i == 3 { "头" } else { "m" },
            NumericValue::F32(values(spec)[i]),
            NumericInputSpec::f32(3)
                .with_step_buttons(false)
                .with_live_update(false)
                .with_replace_on_first_key(true),
            NumericInputScrubConfig::linear(step, step / 10., 0., f32::MAX, 1.),
        )
        .with_style(numeric_field_style(false));
        let field = spawn_numeric_scrub_field(parent, Field(i), font.clone(), options);
        parent
            .commands()
            .entity(field)
            .entry::<Node>()
            .and_modify(|mut n| {
                n.width = percent(100);
                n.flex_shrink = 0.;
            });
    }
    parent.spawn((Status, label("T 姿势 · 双臂平举")));
    parent
        .spawn(Node {
            width: percent(100),
            flex_wrap: FlexWrap::Wrap,
            flex_shrink: 0.,
            column_gap: px(4),
            row_gap: px(4),
            ..default()
        })
        .with_children(|row| {
            for (action, text) in [
                (Action::Pose, "切换 T/A"),
                (Action::Cancel, "取消"),
                (Action::Create, "创建"),
            ] {
                spawn_custom_text_button(
                    row,
                    action,
                    font.clone(),
                    text,
                    dialog_compact_button_style(action == Action::Create),
                );
            }
        });
}

// 数值暂存在面板内。身高缩放沿用当前比例，单项输入不重置其他已经修改的尺寸。
fn update_fields(
    s: &mut HumanoidSpec,
    fields: &Query<(Entity, &Field)>,
    commits: &mut MessageReader<NumericInputCommitted>,
    values_out: &mut MessageWriter<NumericInputSetValue>,
) -> Result<bool, String> {
    let mut changed = false;
    let mut rejected = false;
    for commit in commits.read() {
        let Ok((_, field)) = fields.get(commit.entity) else {
            continue;
        };
        if commit.outcome != NumericInputCommitOutcome::Accepted {
            rejected |= commit.outcome == NumericInputCommitOutcome::Rejected;
            continue;
        }
        let Some(v) = commit.value.as_f32().filter(|v| v.is_finite() && *v > 0.) else {
            rejected = true;
            continue;
        };
        match field.0 {
            0 => *s = s.with_height(v),
            1 => s.shoulders = v,
            2 => s.waist = v,
            3 => s.heads = v,
            4 => s.arm = v,
            _ => s.leg = v,
        }
        changed = true;
    }
    if changed || rejected {
        for (entity, field) in fields {
            values_out.write(NumericInputSetValue {
                entity,
                value: NumericValue::F32(values(*s)[field.0]),
                cancel_edit: false,
            });
        }
    }
    if rejected {
        Err("请输入大于零的数值".into())
    } else {
        Ok(changed)
    }
}

fn input(
    mut commands: Commands,
    mut form: Local<Option<Form>>,
    menu: Option<Res<SceneContextMenuState>>,
    documents: Res<DocumentState>,
    workspaces: Res<VegetationPresetEditorState>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    session: Res<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    mut animation: ResMut<AnimationEditorState>,
    assets: Option<Res<AssetServer>>,
    mut panels: Query<(Entity, &mut Node, &mut ScrollPosition), With<Panel>>,
    clicks: Query<(&Action, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut fields: (
        Query<(Entity, &Field)>,
        MessageReader<NumericInputCommitted>,
        MessageWriter<NumericInputSetValue>,
    ),
    mut status: Query<&mut Text, With<Status>>,
) {
    let open = menu
        .as_ref()
        .and_then(|menu| menu.asset_ready.as_ref())
        .filter(|(_, action)| *action == SceneMenuAction::NewHumanoid);
    if open.is_none() && form.is_none() {
        return;
    }
    let Ok((panel, mut node, mut scroll)) = panels.single_mut() else {
        return;
    };
    let active = |key: &TreeItemBinding| {
        editor.open
            && !editor.close_requested
            && !editor.scene_transition_in_progress
            && key.matches(
                documents.asset_root(),
                &media,
                workspaces.active_tab,
                &preview,
            )
    };
    if let Some((binding, _)) = open {
        if !active(binding) {
            return;
        }
        let path = binding.asset_root.join(&binding.path);
        let Some(source) = animation
            .sessions
            .get(&path)
            .filter(|s| !s.document.read_only)
            .map(|s| s.document.clone())
        else {
            editor.status = "请先打开可写的 GLB 文档".into();
            return;
        };
        let Some(assets) = assets else {
            return;
        };
        let spec = HumanoidSpec::default();
        commands
            .entity(panel)
            .despawn_children()
            .with_children(|p| {
                build(
                    p,
                    feathrise_editor_core::editor_font(&assets, FONT_PATH),
                    spec,
                )
            });
        *scroll = default();
        node.display = Display::Flex;
        *form = Some(Form {
            binding: binding.clone(),
            source,
            path,
            spec,
        });
        fields.1.clear();
        return;
    }
    let Some(current) = form.as_mut() else {
        return;
    };
    let action = clicks
        .iter()
        .find_map(|(a, click)| click.is_clicked().then_some(*a));
    let key = &current.binding;
    let same = active(key)
        && animation
            .sessions
            .get(&current.path)
            .is_some_and(|s| Arc::ptr_eq(&s.document, &current.source));
    if same && action != Some(Action::Cancel) {
        let s = &mut current.spec;
        let edits = update_fields(s, &fields.0, &mut fields.1, &mut fields.2);
        if edits == Ok(false) && action.is_none() {
            return;
        }
        if action == Some(Action::Pose) {
            s.pose = if s.pose == HumanoidPose::T {
                HumanoidPose::A
            } else {
                HumanoidPose::T
            };
        }
        let mut result = edits.and_then(|_| s.validate());
        if result.is_ok() && action == Some(Action::Create) {
            let spec = *s;
            result = structure_edits::queue_from_if_changed(
                &mut animation,
                key,
                &session,
                &documents,
                &current.source,
                None,
                move |doc| {
                    let parent = doc.ensure_scene_zero()?;
                    doc.append_humanoid(parent, spec)?;
                    Ok(true)
                },
            );
        }
        if result.is_err() || action != Some(Action::Create) {
            if let Ok(mut line) = status.single_mut() {
                line.0 = result.err().unwrap_or_else(|| match s.pose {
                    HumanoidPose::T => "T 姿势 · 双臂平举".into(),
                    HumanoidPose::A => "A 姿势 · 双臂下斜 38°".into(),
                });
            }
            return;
        }
    }
    *form = None;
    node.display = Display::None;
    commands.entity(panel).despawn_children();
}
