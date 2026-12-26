//! 手动关节编辑器的表单和选区说明。
use bevy::{prelude::*, text::EditableText};
use feathrise_editor_scene_model::{rigging::{Context, ManualSubmit}, sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}};
use feathrise_editor_glb_model::rigging::resources::RiggingState;
use feathrise_editor_weights_model::WeightEditor;
use feathrise_editor_animation_model::resources::AnimationEditorState;
use feathrise_editor_ui::{EditorButtonClick, NumericInputCommitOutcome, NumericInputCommitted, NumericInputSetValue};
use std::sync::Arc;
use feathrise_editor_core::FONT_PATH;
use feathrise_editor_glb_model::rigging::{types::*, manual::Tool};
use feathrise_editor_scene_model::viewport::numeric_field_style;
use feathrise_editor_ui::{NumericInputScrubConfig, NumericInputSpec, NumericScrubFieldOptions,
    NumericValue, localization::EditorLocale, spawn_numeric_scrub_field};

pub(super) fn caption(tool: &Tool, locale: EditorLocale) -> String {
    let Some(doc) = tool.source.upgrade() else { return tool.path.clone() };
    let joints = doc.skin_preview_topology();
    let Some(joint) = joints.get(tool.slot) else { return locale.text("rig.manual.empty").to_owned() };
    if tool.selected_nodes().is_empty() { return locale.text("rig.manual.select_joint").to_owned(); }
    let length = if joint.parent.is_some() { format!("{:.3}", tool.translation().length()) } else { "—".into() };
    let mut label = locale.format("rig.manual.selected", &[("slot", (tool.slot + 1).to_string()),
        ("total", joints.len().to_string()), ("name", doc.nodes[joint.node].name.clone()), ("length", length)]);
    // 多个集合可包含同一关节，当前集合的开关不一定等于关节最终状态。
    if !doc.bone_visible(joint.node) { label.push_str(locale.text("rig.collection.is_hidden")); }
    if doc.bone_locked(joint.node) { label.push_str(locale.text("rig.collection.is_locked")); }
    label
}

pub(super) fn pages(state: Res<RiggingState>, mut pages: Query<(&ManualPage, &mut Node), Without<ManualFields>>) {
    let current = match state.manual.as_ref() {
        Some(tool) if tool.collections_open => ManualPage::Collections,
        Some(tool) if tool.structure => ManualPage::Structure,
        _ => ManualPage::Rest,
    };
    for (page, mut node) in &mut pages {
        let display = if *page == current { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
}

pub(super) fn mount(mut commands: Commands, assets: Option<Res<AssetServer>>,
    rows: Query<(Entity, &ManualPage), Added<ManualFields>>) {
    let Some(assets) = assets else { return; };
    for (row, page) in &rows {
        let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
        commands.entity(row).with_children(|parent| {
            for (index, label) in ["X", "Y", "Z", "RX", "RY", "RZ", "P", "%", "°"].into_iter().enumerate() {
                if (index >= 7) != (*page == ManualPage::Structure) { continue; }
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
    mut context: ParamSet<(Context, ResMut<SceneEditorSidebarState>)>,
    mut animation: ResMut<AnimationEditorState>,
    mut state: ResMut<RiggingState>,
    weights: Option<Res<WeightEditor>>,
    mut submit: MessageWriter<ManualSubmit>,
    clicks: Query<(&RigAction, &EditorButtonClick), Changed<EditorButtonClick>>,
    collection_clicks: Query<(&CollectionAction, &EditorButtonClick), Changed<EditorButtonClick>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    fields: Query<(Entity, &ManualField)>,
    mut names: Query<(&ManualText, &mut EditableText)>,
    mut commits: MessageReader<NumericInputCommitted>,
    mut values: MessageWriter<NumericInputSetValue>,
) {
    use ManualAction::*;
    let mut intent = clicks.iter().find_map(|(action, click)| match action {
        RigAction::Manual(action) if click.is_clicked() => Some(*action),
        _ => None,
    });
    if state.manual.is_none() && intent.is_none() { return; }
    let collection = collection_clicks.iter().find_map(|(&action, click)| click.is_clicked().then_some(action));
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
    let mut sidebar = context.p1();
    if intent == Some(Close) {
        state.manual = None;
        state.drag = None;
        sidebar.reveal_asset_properties();
        return;
    }
    if weights.as_deref().is_some_and(|weights| weights.dirty()) {
        if intent.is_some() || collection.is_some() { submit.write(ManualSubmit::Status("请先保存或丢弃调权草稿".into())); }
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
    let RiggingState { manual, drag, .. } = &mut *state;
    let Some(tool) = manual.as_mut() else { return; };
    // 采用工作台会话键。磁盘快照经过 canonicalize，Windows 可能为其增加扩展路径前缀。
    let Some(doc) = animation.document_snapshot().filter(|doc| animation.author_path() == Some(source.as_path()) && !doc.read_only) else {
        if intent.is_some() || collection.is_some() { submit.write(ManualSubmit::Status("请先打开可写模型并结束外部动作预览".into())); }
        return;
    };
    let joints = doc.skin_preview_topology();
    let changed = !std::ptr::eq(tool.source.as_ptr(), Arc::as_ptr(&doc));
    if changed {
        // 插骨可能落在另一个 skin 的旧槽之前。按 GLB 节点重新定位，不能假定新关节总在末尾。
        *drag = None;
        tool.dragged = false;
        tool.follow_document(&doc);
        if !opening { intent = None; }
    } else if !animation.busy() {
        // 空操作或后台校验拒绝后，不能把原选区带入下一次无关的结构更改。
        tool.pending_collection = None;
    }
    for commit in commits.read() {
        if !changed && !tool.refresh_names && commit.outcome == NumericInputCommitOutcome::Accepted
            && let Ok((_, axis)) = fields.get(commit.entity)
            && let Some(value) = commit.value.as_f32().filter(|value| value.is_finite()) {
            match tool.editable_joint(&joints) {
                Ok(_) => tool.values[axis.0] = value,
                Err(reason) => {
                    tool.refresh = true;
                    submit.write(ManualSubmit::Status(reason));
                }
            }
        }
    }
    let read = |key| {
        let (_, field) = names.iter().find(|(kind, _)| **kind == key).ok_or("骨骼名称框未就绪")?;
        if field.is_composing() { return Err("请先确认输入法中的骨骼名称".into()); }
        Ok(field.value().to_string())
    };
    if let Some(action) = intent && !opening {
        tool.dragged = false;
        if matches!(action, RestPanel | Structure | Collections) {
            *drag = None;
            tool.structure = action == Structure;
            tool.collections_open = action == Collections;
            tool.refresh_collection = tool.collections_open;
        } else if matches!(action, Previous | Next) && !joints.is_empty() {
            let step = if action == Previous { joints.len() - 1 } else { 1 };
            let extend = tool.collections_open && keys.as_ref().is_some_and(|keys|
                keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]));
            tool.select_slot((tool.slot + step) % joints.len(), extend, &doc);
        } else {
            let pending = match action {
                Root | Extrude | Insert => Some(doc.nodes.len()),
                Delete | Dissolve | MergeParent => joints.get(tool.slot).and_then(|joint| joint.parent)
                    .and_then(|index| joints.get(index)).map(|joint| joint.node),
                _ => None,
            };
            let request = match (action != Bind).then(|| tool.command(action, &joints, read)).transpose() {
                Ok(edit) => ManualSubmit::Edit { source: doc.clone(), edit, pending },
                Err(error) => ManualSubmit::Status(error),
            };
            submit.write(request);
        }
    } else if !changed && tool.collections_open && let Some(action) = collection {
        match super::collections::command(tool, &doc, action, read) {
            Ok(Some(edit)) => { submit.write(ManualSubmit::Collection { source: doc.clone(), edit }); }
            Ok(None) => {}
            Err(error) => { submit.write(ManualSubmit::Status(error)); }
        }
    }
    // 换选或采用新文档才重置名称，视口拖动只更新数字，保留输入法的组合文字。
    let reset_joint = std::mem::take(&mut tool.refresh_names);
    let reset_group = std::mem::take(&mut tool.refresh_collection);
    if reset_joint || reset_group {
        let name = tool.name().unwrap_or_default();
        for (kind, mut field) in &mut names {
            let text = match kind {
                ManualText::Collection if !reset_group => continue,
                ManualText::Collection => doc.bone_collections().get(tool.collection).map_or("", |g| g.name.as_str()),
                _ if !reset_joint => continue,
                ManualText::Name => name.as_str(),
                _ => "",
            };
            feathrise_editor_ui::replace_single_line_value(&mut field, text, None);
        }
    }
    if std::mem::take(&mut tool.refresh) {
        for (entity, field) in &fields {
            values.write(NumericInputSetValue { entity, value: NumericValue::F32(tool.values[field.0]), cancel_edit: true });
        }
    }
}
