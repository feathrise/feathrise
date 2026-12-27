//! 场景与控制器回归共用真实的输入和任务系统。只有测试能构造按钮脉冲，文档仍由正式编辑入口修改。

use super::*;
use bevy::{asset::AssetApp, input::mouse::AccumulatedMouseScroll, input_focus::InputFocus, text::EditableText};
use feathrise_editor_documents_model::session::types::{Document, ViewMode};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_editor_scene_model::sidebars::SceneEditorSidebarState;
use std::path::PathBuf;

pub fn install(app: &mut App, root: PathBuf, mut document: Document) {
    document.mode = ViewMode::Preview;
    let assets = AssetPlugin { file_path: root.display().to_string(), ..default() };
    let path = document.path.clone();
    let mut documents = DocumentState {
        root, active: Some(path.clone()), central_active: true, visible: true,
        load_ticket: document.generation, documents: vec![document], ..default()
    };
    documents.expand(path, &mut default()).unwrap();
    // 独立宿主只提供文档、资产目录和输入资源。控制器资产和播放器由正式工作台安装。
    app.add_plugins((MinimalPlugins, assets, AnimationControllerPlugin))
        .insert_resource(documents)
        .init_asset::<Font>()
        .init_resource::<SceneEditorSidebarState>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<InputFocus>()
        .init_resource::<AccumulatedMouseScroll>()
        .insert_resource(DocumentContext { open: true, ..default() })
        .configure_sets(Update, (SceneEditorSystemSet::Input, SceneEditorSystemSet::Tasks).chain());
}

pub fn wait(app: &mut App, ready: impl Fn(&World) -> bool) {
    for _ in 0..1000 {
        app.update();
        if ready(app.world()) { return; }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("状态机的正式后台操作尚未结清");
}

pub fn settled(world: &World) -> bool {
    let studio = world.resource::<Studio>();
    let documents = world.resource::<DocumentState>();
    // 撤销和重做会同时触发控制器解析与 JSON 校验。两项回执到齐才能请求下一条全局命令。
    studio.definition.is_some() && studio.job.is_none()
        && studio.key == active(documents) && !documents.json.exit_pending()
}

pub(super) fn click(app: &mut App, action: view::Action) {
    let button = app.world_mut().spawn((action, EditorButtonClick::triggered())).id();
    app.update();
    app.world_mut().despawn(button);
}

/// 夹具提供已完成的官方文本值，仍由生产确认按钮读取并提交，不能直接写草稿或成功状态。
pub(super) fn fields(app: &mut App, values: &[(view::Field, &str)], action: view::Action) {
    let mut entities: Vec<_> = values.iter().map(|(field, value)| {
        let mut text = EditableText { allow_newlines: false, ..default() };
        text.editor.set_text(value);
        app.world_mut().spawn((field.clone(), text)).id()
    }).collect();
    if let Some(Dialog::Group(draft)) = app.world().resource::<Studio>().dialog.clone() {
        let name = draft.graph.active().map(|g| (view::Field::GraphName, g.name.clone()));
        let factor = draft.graph.selected_node().and_then(|node| match node.op {
            feathrise_character::character_animation::BlendOp::Mix { factor, .. } => Some((view::Field::GraphFactor, factor.to_string())),
            _ => None,
        });
        let defaults = [(view::Field::Name, draft.name), (view::Field::UpperBodyRoot, draft.upper_body_root),
            (view::Field::AxisParameter, draft.parameter), (view::Field::DirectionParameter, draft.direction_parameter),
            (view::Field::SyncGroup, draft.sync_group)].into_iter().chain(name).chain(factor)
            .chain(draft.members.into_iter().enumerate().flat_map(|(index, member)|
                [(view::Field::MemberWeight(index), member.weight), (view::Field::MemberBones(index), member.bones),
                    (view::Field::AxisThreshold(index), member.threshold), (view::Field::AxisDegrees(index), member.degrees),
                    (view::Field::LeftFoot(index), member.left_foot), (view::Field::RightFoot(index), member.right_foot)]));
        for (field, value) in defaults.filter(|(field, _)| !values.iter().any(|(given, _)| given == field)) {
            let mut text = EditableText { allow_newlines: false, ..default() };
            text.editor.set_text(&value);
            entities.push(app.world_mut().spawn((field, text)).id());
        }
    }
    if !values.iter().any(|(field, _)| *field == view::Field::ActionWeight)
        && let Some(Dialog::State(draft)) = app.world().resource::<Studio>().dialog.as_ref()
    {
        let mut text = EditableText { allow_newlines: false, ..default() };
        text.editor.set_text(&draft.action_weight);
        entities.push(app.world_mut().spawn((view::Field::ActionWeight, text)).id());
    }
    if !values.iter().any(|(field, _)| *field == view::Field::UpperBodyRoot)
        && let Some(Dialog::State(draft)) = app.world().resource::<Studio>().dialog.as_ref()
    {
        let mut text = EditableText { allow_newlines: false, ..default() };
        text.editor.set_text(&draft.upper_body_root);
        entities.push(app.world_mut().spawn((view::Field::UpperBodyRoot, text)).id());
    }
    click(app, action);
    for entity in entities { app.world_mut().despawn(entity); }
}

pub fn create_state(app: &mut App, name: &str) -> String {
    click(app, view::Action::NewState);
    assert!(app.world().resource::<ControllerActivity>().modal_open);
    let id = match app.world().resource::<Studio>().dialog.as_ref().unwrap() {
        Dialog::State(draft) => draft.id.clone(), _ => panic!("状态新建没有打开原弹框"),
    };
    fields(app, &[(view::Field::Name, name)], view::Action::Confirm);
    wait(app, settled);
    assert!(app.world().resource::<Studio>().dialog.is_none());
    assert!(!app.world().resource::<ControllerActivity>().modal_open);
    id
}
