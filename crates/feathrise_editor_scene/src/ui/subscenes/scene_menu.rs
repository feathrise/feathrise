//! 子场景菜单冻结引用行；名称集合在唯一CPU槽准备后进入原子图引用历史。

use crate::ui::scene_context_menu::SceneObjectAccess;
use super::{
    components::Row,
    resources::{RenamePending, SubsceneEditorState},
    systems,
};
use crate::{
    authoring::EditorAuthoringSession,
    resources::SceneEditorState,
    ui::scene_context_menu::{
        SceneContextMenuState, SceneMenuAction, SceneObjectKey, SceneObjectRow, SceneObjectTarget,
    },
};
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, futures::check_ready},
};

pub(super) fn bind_rows(
    mut commands: Commands,
    session: Res<EditorAuthoringSession>,
    state: Res<SubsceneEditorState>,
    rows: Query<(Entity, &Row, Option<&SceneObjectRow>)>,
) {
    for (entity, row, previous) in &rows {
        let target = session.draft.as_ref().and_then(|draft| {
            let index = state.list_start + row.0;
            let record = draft.manifest.subscenes.get(index)?;
            Some(SceneObjectTarget {
                scene_id: draft.scene_id.clone(),
                revision: session.revision,
                key: SceneObjectKey::Subscene {
                    index,
                    id: record.id.clone(),
                },
                name: record.label.clone(),
                hidden: false,
                locked: false,
                copyable: true,
            })
        });
        if previous.is_none_or(|previous| previous.0 != target) {
            commands.entity(entity).insert(SceneObjectRow(target));
        }
    }
}

pub(super) fn rename(
    menu: Option<Res<SceneContextMenuState>>,
    mut editor: ResMut<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    mut state: ResMut<SubsceneEditorState>,
) {
    let Some(request) = menu
        .as_ref()
        .and_then(|menu| menu.ready.as_ref())
        .filter(|request| request.action == SceneMenuAction::Rename)
    else {
        return;
    };
    let SceneObjectKey::Subscene { index, .. } = &request.target.key else {
        return;
    };
    if !request.target.current(&editor, &session)
        || !systems::enabled(&editor, &session, &state)
        || state.busy()
        || request.name.is_empty()
        || request.name == request.target.name
    {
        return;
    }
    if let Err(error) = request.target.validate_name(&request.name) {
        editor.status = error.into();
        return;
    }
    let references = session.draft.as_ref().unwrap().manifest.subscenes.clone();
    let index = *index;
    let name = request.name.clone();
    let map = request.target.scene_id.clone();
    // 只在输入帧共享Arc；完整引用集合及字符串复制在后台，不为名称编辑增加帧规模工作。
    state.rename = Some(RenamePending {
        scene_id: request.target.scene_id.clone(),
        revision: session.revision,
        task: AsyncComputeTaskPool::get().spawn(async move {
            let mut references = references.to_vec();
            references[index].label = name;
            feathrise_scene_content::validate_scene_instances(&map, &references)?;
            Ok(references.into())
        }),
    });
    editor.status = "正在准备子场景名称修改…".into();
}

pub(super) fn poll(
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut state: ResMut<SubsceneEditorState>,
) {
    if state
        .retirement
        .as_mut()
        .is_some_and(|task| check_ready(task).is_some())
    {
        state.retirement = None;
    }
    let Some(result) = state
        .rename
        .as_mut()
        .and_then(|pending| check_ready(&mut pending.task))
    else {
        return;
    };
    let pending = state.rename.take().unwrap();
    if !editor.open
        || editor.close_requested
        || editor.scene_transition_in_progress
        || session.saving
        || editor.save_requested
        || editor.pending_scene_transition.is_some()
        || session.revision != pending.revision
        || editor.selected_scene_id.as_ref() != Some(&pending.scene_id)
        || session
            .draft
            .as_ref()
            .is_none_or(|draft| draft.scene_id != pending.scene_id)
    {
        editor.status = "子场景名称编辑已失效，旧结果未应用".into();
        state.retirement = Some(AsyncComputeTaskPool::get().spawn(async move {
            drop(result);
        }));
        return;
    }
    match result {
        Ok(references) => {
            let retired = std::mem::take(&mut session.redo);
            systems::apply(&mut session, &mut editor, references);
            if !retired.is_empty() {
                state.retirement = Some(AsyncComputeTaskPool::get().spawn(async move {
                    drop(retired);
                }));
            }
            editor.status = "已修改子场景名称，可撤销".into();
        }
        Err(error) => {
            editor.status = error;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::scene_context_menu::SceneObjectRequest;
    use bevy::ecs::system::RunSystemOnce;
    use feathrise_scene_content::{SceneId, SceneInstanceId, SceneInstancePlacement};

    fn app() -> App {
        let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
        draft.manifest.subscenes = (0..3)
            .map(|index| SceneInstancePlacement {
                id: SceneInstanceId(format!("sub-{index}")),
                source_scene_id: SceneId("source-map".into()),
                label: format!("原引用{index}"),
                transform: default(),
            })
            .collect::<Vec<_>>()
            .into();
        let map = draft.scene_id.clone();
        let mut menu = SceneContextMenuState::default();
        menu.ready = Some(SceneObjectRequest {
            target: SceneObjectTarget {
                scene_id: map.clone(),
                revision: 0,
                key: SceneObjectKey::Subscene {
                    index: 2,
                    id: SceneInstanceId("sub-2".into()),
                },
                name: "原引用2".into(),
                hidden: false,
                locked: false,
                copyable: true,
            },
            action: SceneMenuAction::Rename,
            name: "山门里的村庄".into(),
        });
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(EditorAuthoringSession {
                draft: Some(draft),
                ..default()
            })
            .insert_resource(SceneEditorState {
                open: true,
                selected_scene_id: Some(map),
                ..default()
            })
            .insert_resource(menu)
            .init_resource::<SubsceneEditorState>()
            .add_systems(Update, poll);
        app.world_mut().run_system_once(rename).unwrap();
        app.world_mut()
            .resource_mut::<SceneContextMenuState>()
            .ready = None;
        assert!(app.world().resource::<SubsceneEditorState>().busy());
        app
    }

    fn complete(app: &mut App) {
        let start = std::time::Instant::now();
        while app.world().resource::<SubsceneEditorState>().busy() {
            app.update();
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn scene_context_menu_subscene_renames_only_reference_label_with_original_history() {
        let mut app = app();
        complete(&mut app);
        let session = app.world().resource::<EditorAuthoringSession>();
        let references = &session.draft.as_ref().unwrap().manifest.subscenes;
        assert_eq!(references[0].label, "原引用0");
        assert_eq!(references[1].label, "原引用1");
        assert_eq!(references[2].label, "山门里的村庄");
        assert_eq!(references[2].source_scene_id.as_str(), "source-map");
        assert_eq!(session.undo.len(), 1);
        let crate::authoring::EditorCommand::SubscenesChanged { before, after } = &session.undo[0]
        else {
            panic!("应复用引用历史");
        };
        assert_eq!(before[2].label, "原引用2");
        assert_eq!(after[2].label, "山门里的村庄");
    }

    #[test]
    fn scene_context_menu_subscene_rejects_old_background_name_after_revision_or_scene_change() {
        for change_scene in [false, true] {
            let mut app = app();
            if change_scene {
                app.world_mut()
                    .resource_mut::<SceneEditorState>()
                    .selected_scene_id = None;
            } else {
                app.world_mut()
                    .resource_mut::<EditorAuthoringSession>()
                    .revision += 1;
            }
            complete(&mut app);
            let session = app.world().resource::<EditorAuthoringSession>();
            assert_eq!(
                session.draft.as_ref().unwrap().manifest.subscenes[2].label,
                "原引用2"
            );
            assert!(session.undo.is_empty());
        }
    }

    #[test]
    fn scene_context_menu_subscene_background_failure_preserves_original_reference_and_history() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<SubsceneEditorState>()
            .rename
            .as_mut()
            .unwrap()
            .task =
            AsyncComputeTaskPool::get().spawn(async { Err("引用名称校验失败".into()) });
        complete(&mut app);
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!(
            session.draft.as_ref().unwrap().manifest.subscenes[2].label,
            "原引用2"
        );
        assert!(session.undo.is_empty());
        assert_eq!(
            app.world().resource::<SceneEditorState>().status,
            "引用名称校验失败"
        );
    }
}
