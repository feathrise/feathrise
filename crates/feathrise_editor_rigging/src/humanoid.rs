//! 人形和动作表单，输出已核对当前模型与参数的创建意图。
mod parameters;
use bevy::prelude::*;
use feathrise_editor_core::{FONT_PATH, PresetWorkspaceState};
use feathrise_editor_documents_model::session::DocumentState;
use feathrise_editor_scene_model::{
    rigging::{HumanoidHost, HumanoidPanel as Panel, HumanoidStatus as Status, HumanoidSubmit},
    tree::{SceneMenuAction, TreeItemBinding},
    viewport::numeric_field_style,
};
use feathrise_editor_animation_model::{
    media::{AssetPreviewState, AssetPreviewWorkspace},
    resources::AnimationEditorState,
};
use feathrise_editor_animation_model::data::{AnimationDocument, HumanoidPose, HumanoidSpec};
use feathrise_editor_animation_model::motion::{MotionKind, MotionRequest};
use feathrise_editor_ui::{
    EditorButtonClick, NumericInputCommitOutcome, NumericInputCommitted,
    NumericInputScrubConfig, NumericInputSetValue, NumericInputSpec, NumericScrubFieldOptions,
    NumericValue, colors, dialog_compact_button_style, spawn_custom_text_button,
    spawn_numeric_scrub_field,
};
use parameters::Parameters;
use std::sync::Arc;

#[derive(Component)]
pub struct Field(pub usize);
#[derive(Component, Clone, Copy, PartialEq)]
pub enum Action {
    Pose,
    Select(MotionKind),
    All,
    Create,
    Cancel,
}

pub(super) struct Form {
    binding: TreeItemBinding,
    source: Arc<AnimationDocument>,
    path: std::path::PathBuf,
    params: Parameters,
}

fn build(parent: &mut ChildSpawnerCommands, font: Handle<Font>, params: &mut Parameters) {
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
    let buttons = |parent: &mut ChildSpawnerCommands, items: [(Action, &str); 3], primary| {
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
                for (action, text) in items {
                    spawn_custom_text_button(
                        row,
                        action,
                        font.clone(),
                        text,
                        dialog_compact_button_style(action == primary),
                    );
                }
            });
    };
    if let Parameters::Motions(_, kind) = params {
        parent.spawn(label("基础动作 · 同名自动编号"));
        buttons(
            parent,
            [
                (Action::Select(MotionKind::Idle), "待机"),
                (Action::Select(MotionKind::Walk), "行走"),
                (Action::Select(MotionKind::Run), "奔跑"),
            ],
            Action::Select(*kind),
        );
    } else {
        parent.spawn(label("基础人形 · 修改身高会等比缩放"));
    }
    for (i, (name, unit, step, value)) in params.fields().into_iter().enumerate() {
        let options = NumericScrubFieldOptions::new(
            name,
            unit,
            NumericValue::F32(*value),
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
    parent.spawn((Status, label(&params.status().unwrap_or_else(|e| e))));
    let actions = match params {
        Parameters::Shape(_) => [
            (Action::Pose, "切换 T/A"),
            (Action::Cancel, "取消"),
            (Action::Create, "创建"),
        ],
        Parameters::Motions(..) => [
            (Action::Cancel, "取消"),
            (Action::Create, "生成当前"),
            (Action::All, "全部生成"),
        ],
    };
    buttons(parent, actions, Action::Create);
}

// 数值暂存在面板内。身高缩放沿用当前比例，单项输入不重置其他已经修改的尺寸。
fn update_fields(
    s: &mut Parameters,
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
        if commit.value.as_f32().is_some_and(|v| s.set(field.0, v)) {
            changed = true;
        } else {
            rejected = true;
        }
    }
    if changed || rejected {
        let values = s.fields();
        for (entity, field) in fields {
            values_out.write(NumericInputSetValue {
                entity,
                value: NumericValue::F32(*values[field.0].3),
                cancel_edit: false,
            });
        }
    }
    if rejected {
        Err("请输入有效数值，尺寸须大于零，动作参数不能为负".into())
    } else {
        Ok(changed)
    }
}

pub(super) fn input(
    mut commands: Commands,
    mut form: Local<Option<Form>>,
    mut host: ResMut<HumanoidHost>,
    mut submit: MessageWriter<HumanoidSubmit>,
    documents: Res<DocumentState>,
    workspaces: Res<PresetWorkspaceState>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    animation: Res<AnimationEditorState>,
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
    let open = host.open.take();
    if open.is_none() && form.is_none() {
        return;
    }
    let Ok((panel, mut node, mut scroll)) = panels.single_mut() else {
        return;
    };
    let enabled = host.enabled;
    let active = |key: &TreeItemBinding| {
        enabled
            && key.matches(
                documents.asset_root(),
                &media,
                workspaces.active_tab,
                &preview,
            )
    };
    if let Some((binding, action)) = open.as_ref() {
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
            submit.write(HumanoidSubmit::Status("请先打开可写的 GLB 文档".into()));
            return;
        };
        let params = if *action == SceneMenuAction::NewMotions {
            if source.skin_preview_topology().is_empty() {
                submit.write(HumanoidSubmit::Status("请先对人形模型自动绑骨，再打开已绑骨的 GLB".into()));
                return;
            }
            Parameters::Motions(Default::default(), MotionKind::Idle)
        } else {
            Parameters::Shape(Default::default())
        };
        *form = Some(Form {
            binding: binding.clone(),
            source,
            path,
            params,
        });
        // 只有有效的新表单接管输入时才重置等待，迟到的旧菜单不打断正在生成的动作。
        host.waiting = false;
        fields.1.clear();
    }
    let Some(current) = form.as_mut() else {
        return;
    };
    let action = clicks
        .iter()
        .find_map(|(a, click)| click.is_clicked().then_some(*a));
    let same = active(&current.binding)
        && animation
            .sessions
            .get(&current.path)
            .is_some_and(|s| Arc::ptr_eq(&s.document, &current.source));
    if !same || action == Some(Action::Cancel) {
        *form = None;
        node.display = Display::None;
        commands.entity(panel).despawn_children();
        return;
    }
    let mut report = |message| {
        if let Ok(mut line) = status.single_mut() {
            line.0 = message;
        }
    };
    // 成功会换入新文档并由上面的身份检查关闭表单；失败保留数值，便于调整过大的步幅等参数。
    if host.waiting {
        if !animation.busy() {
            host.waiting = false;
            report(animation.status.clone());
        }
        return;
    }
    let params = &mut current.params;
    let edits = update_fields(params, &fields.0, &mut fields.1, &mut fields.2);
    if let (Some(Action::Select(kind)), Parameters::Motions(_, selected)) = (action, &mut *params) {
        *selected = kind;
    }
    if open.is_some() || matches!(action, Some(Action::Select(_))) {
        let Some(assets) = assets else {
            return;
        };
        let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
        commands
            .entity(panel)
            .despawn_children()
            .with_children(|p| build(p, font, params));
        *scroll = default();
        node.display = Display::Flex;
        return;
    }
    if edits == Ok(false) && action.is_none() {
        return;
    }
    if let (Some(Action::Pose), Parameters::Shape(s)) = (action, &mut *params) {
        s.pose = if s.pose == HumanoidPose::T {
            HumanoidPose::A
        } else {
            HumanoidPose::T
        };
    }
    let result = edits.and_then(|_| params.status()).and_then(|caption| {
        if !matches!(action, Some(Action::Create | Action::All)) {
            return Ok(caption);
        }
        match *params {
            Parameters::Shape(spec) => {
                submit.write(HumanoidSubmit::Shape { binding: current.binding.clone(), source: current.source.clone(), spec });
            }
            Parameters::Motions(settings, selected) => {
                let only = (action == Some(Action::Create)).then_some(selected);
                submit.write(HumanoidSubmit::Motions { binding: current.binding.clone(), request: MotionRequest { settings, only } });
            }
        }
        Ok("正在生成…".into())
    });
    report(result.unwrap_or_else(|e| e));
}
