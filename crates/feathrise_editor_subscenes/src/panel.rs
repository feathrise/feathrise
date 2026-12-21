//! 固定行池、菜单身份和数值属性共用同一帧的子场景引用。
use bevy::prelude::*;
use feathrise_editor_scene_model::{
    subscenes::{SubscenePanel, components::*},
    tree::{SceneObjectKey, SceneObjectTarget, menu::SceneObjectRow,
        style::{SCENE_OBJECT_DEFAULT_VIEWPORT_HEIGHT, SCENE_OBJECT_ROW_PITCH, fit_scene_object_list_in_height}},
};
use feathrise_scene_content::{SceneId, SceneInstanceId};
use feathrise_editor_ui::{ActiveNumericInput, ActiveNumericInputScrub, EditorButtonClick,
    NumericInputDisabled, NumericInputSetValue, NumericInputValue, NumericValue};

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn sync(
    mut commands: Commands, state: Res<SubscenePanel>,
    active: Res<ActiveNumericInput>, scrub: Res<ActiveNumericInputScrub>,
    mut values: MessageWriter<NumericInputSetValue>,
    runtime: Option<Res<feathrise_scene::SubsceneRuntimeStatus>>,
    mut summaries: Query<&mut Text, (With<Summary>, Without<RowText>)>,
    mut row_texts: Query<(&RowText, &mut Text), Without<Summary>>,
    mut rows: Query<(Entity, &Row, &mut Node, Option<&mut EditorButtonClick>, Option<&SceneObjectRow>), (Without<ListViewport>, Without<ListContent>)>,
    fields: Query<(Entity, &Field, &NumericInputValue, Has<NumericInputDisabled>)>,
    mut lists: (Query<(&mut Node, &mut ScrollPosition), (With<ListViewport>, Without<ListContent>)>,
        Query<&mut Node, (With<ListContent>, Without<ListViewport>)>),
    mut branches: Query<&mut Node, (With<SceneBranch>, Without<Row>, Without<ListViewport>, Without<ListContent>)>,
    mut presented_scope: Local<Option<(Option<SceneId>, u64, usize)>>,
    mut list_identity: Local<Option<(Option<SceneId>, Option<SceneInstanceId>, usize)>>,
    mut start: Local<usize>,
) {
    let references = &state.references;
    let identity = (state.scene_id.clone(), state.selected.clone(), references.len());
    let reset = list_identity.as_ref().is_none_or(|old| old.0 != identity.0);
    // 只有正式选择变化才定位；滚动查看其他行不会被旧选中项拉回。
    let requested = state.reveal;
    if reset { *start = 0; }
    let reveal = requested.or_else(|| (list_identity.as_ref() != Some(&identity)).then(|| state.selected.as_ref()
        .and_then(|id| references.iter().position(|record| &record.id == id))).flatten());
    if let (Ok((mut viewport, mut scroll)), Ok(mut content)) = (lists.0.single_mut(), lists.1.single_mut()) {
        if requested.is_some() || list_identity.as_ref() != Some(&identity) || scroll.is_changed() {
            // 稳定帧不重写布局，滚动与结构变化只更新固定可见窗口。
            *start = fit_scene_object_list_in_height(
                references.len(), SCENE_OBJECT_DEFAULT_VIEWPORT_HEIGHT, reset, reveal, &mut viewport, &mut content, &mut scroll);
            *list_identity = Some(identity);
        }
    }
    let selected = state.selected.as_ref().and_then(|id| references.iter().find(|record| &record.id == id));
    // 热更新失败也须在工作台可见；初次进图加载页之外不能只把错误留在后台资源。
    let loading = if state.checking { " · 检查引用中".to_owned() }
        else if let Some(runtime) = runtime.as_deref().filter(|runtime| runtime.root_scene_id == state.scene_id) {
            if let Some(error) = &runtime.last_error { format!(" · {error}") }
            else if !references.is_empty() && (!runtime.ready || runtime.prepared < runtime.total || runtime.total < references.len()) {
                format!(" · 加载 {}/{}{}", runtime.prepared, runtime.total.max(references.len()),
                    runtime.loading_detail.as_deref().map(|detail| format!(" · {detail}")).unwrap_or_default())
            } else { String::new() }
        } else { String::new() };
    for mut node in &mut branches {
        let display = if !references.is_empty() || !loading.is_empty() { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    for mut text in &mut summaries {
        let value = format!("{} 个子场景{}", references.len(), loading); if text.0 != value { text.0 = value; }
    }
    let scope = (state.scene_id.clone(), state.revision, *start);
    let scope_changed = presented_scope.as_ref() != Some(&scope);
    *presented_scope = Some(scope);
    for (entity, row, mut node, click, previous) in &mut rows {
        // 右键目标必须和本帧文字、滚动窗口共用相同下标，不能读取上一帧绑定。
        let index = *start + row.0;
        let target = state.scene_id.as_ref().and_then(|scene| {
            let record = references.get(index)?;
            Some(SceneObjectTarget {
                scene_id: scene.clone(),
                revision: state.revision,
                key: SceneObjectKey::Subscene { index, id: record.id.clone() },
                name: record.label.clone(),
                hidden: false,
                locked: false,
                copyable: true,
            })
        });
        if previous.is_none_or(|previous| previous.0 != target) {
            commands.entity(entity).insert(SceneObjectRow(target));
        }
        if scope_changed && let Some(mut click) = click { click.invalidate(); }
        let top = px(index as f32 * SCENE_OBJECT_ROW_PITCH);
        if node.top != top { node.top = top; }
        let display = if references.get(index).is_some() { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    for (row, mut text) in &mut row_texts {
        let value = references.get(*start + row.0).map(|record| record.label.clone()).unwrap_or_default(); // 图标说明类型，完整源图身份保留在所选属性中。
        if text.0 != value { text.0 = value; }
    }
    let usable = state.enabled && selected.is_some();
    for (entity, field, current, disabled) in &fields {
        if usable && disabled { commands.entity(entity).remove::<NumericInputDisabled>(); }
        if !usable && !disabled { commands.entity(entity).insert(NumericInputDisabled); }
        if active.entity == Some(entity) || scrub.entity == Some(entity) { continue; }
        let value = selected.map_or(0.0, |record| if field.0 < 3 { record.transform.translation[field.0] } else { record.transform.yaw_degrees });
        if current.0.as_f32() != Some(value) { values.write(NumericInputSetValue { entity, value: NumericValue::F32(value), cancel_edit: true }); }
    }
}

#[cfg(test)]
mod continuous_list_tests {
    use super::*;
    use feathrise_scene_content::SceneInstancePlacement;
    use feathrise_editor_scene_model::tree::style::SCENE_OBJECT_LIST_ROWS;
    use std::sync::Arc;

    #[test]
    fn subscene_list_reuses_rows_for_later_references_and_clamps_after_removal() {
        let mut app = App::new();
        let references = (0..40).map(|index| SceneInstancePlacement {
            id: SceneInstanceId::parse(format!("instance-{index}")).unwrap(),
            source_scene_id: feathrise_scene_content::SceneId::parse("source").unwrap(),
            label: format!("子场景{index}"), transform: default(),
        }).collect::<Vec<_>>().into();
        app.insert_resource(SubscenePanel { scene_id: Some(SceneId::parse("parent").unwrap()), references, enabled: true, ..default() })
            .init_resource::<ActiveNumericInput>()
            .init_resource::<ActiveNumericInputScrub>()
            .add_message::<NumericInputSetValue>()
            .add_systems(Update, sync);
        let viewport = app.world_mut().spawn((ListViewport, Node::default(), ScrollPosition::default())).id();
        app.world_mut().spawn((ListContent, Node::default()));
        let summary = app.world_mut().spawn((Summary, Text::default())).id();
        for slot in 0..SCENE_OBJECT_LIST_ROWS {
            app.world_mut().spawn((Row(slot), Node::default()));
            app.world_mut().spawn((RowText(slot), Text::default()));
        }
        app.update();
        app.world_mut().get_mut::<ScrollPosition>(viewport).unwrap().y = 27.0 * 24.0;
        app.update();
        let world = app.world_mut();
        let row = world.query::<(&Row,&SceneObjectRow)>().iter(world).find(|(row, _)| row.0 == 0).unwrap().1;
        assert!(matches!(row.0.as_ref().unwrap().key, SceneObjectKey::Subscene { index: 23, .. }));
        assert!(!app.world().get::<Text>(summary).unwrap().contains("页"));
        let world = app.world_mut();
        assert!(world.query::<(&RowText, &Text)>().iter(world)
            .any(|(row, text)| row.0 == 2 && text.contains("子场景25")));
        // 视口选中最后一个引用会定位；普通滚动不改变引用或产生作者历史。
        world.resource_mut::<SubscenePanel>().selected = Some(SceneInstanceId::parse("instance-39").unwrap());
        app.update();
        let world = app.world_mut();
        assert!(world.query::<(&RowText, &Text)>().iter(world).any(|(_, text)| text.contains("子场景39")));
        app.world_mut().resource_mut::<SubscenePanel>().references = Arc::from([]);
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(viewport).unwrap().y, 0.0);
        assert_eq!(app.world().get::<Node>(viewport).unwrap().display, Display::None);
        let world = app.world_mut();
        assert!(world.query::<&SceneObjectRow>().iter(world).all(|row| row.0.is_none()));
    }
}
