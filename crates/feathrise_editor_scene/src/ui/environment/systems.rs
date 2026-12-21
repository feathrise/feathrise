//! 把选中场景和保存门投影成环境插件的输入。草稿正文和撤销栈始终由场景会话持有。

use bevy::prelude::*;
use feathrise_scene_content::{SceneEnvironmentSource, resolve_scene_environment};
use feathrise_editor_scene_model::environment::panel::{EnvironmentDraft, SharedEnvironment};
use crate::authoring::{EditorAuthoringSession, GlobalEnvironmentAuthoringState, GlobalEnvironmentSaveTask, sky_preview_revision};
use crate::resources::SceneEditorState;
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};

pub(crate) fn refresh_shared_environment(
    editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>, global: Res<GlobalEnvironmentAuthoringState>,
    sidebar: Res<SceneEditorSidebarState>, save: Res<GlobalEnvironmentSaveTask>,
    mut cache: ResMut<SharedEnvironment>,
) {
    let draft = session.draft.as_ref().filter(|draft| !editor.scene_transition_in_progress
        && editor.selected_scene_id.as_ref() == Some(&draft.scene_id));
    let open = editor.open && sidebar.right == EditorRightSidebarTab::Environment;
    let revision = sky_preview_revision(&session, Some(&global));
    let global_saving = save.task.is_some() || (session.saving && global.dirty);
    let authored = draft.filter(|d| d.manifest.is_data_driven()).map(|d| &d.manifest.environment);
    // 拖动期间作者修订尚未推进，需要比较实际字段；稳定帧只读，不分配字符串或复制方案库。
    if cache.open == open && cache.loading == editor.scene_transition_in_progress
        && cache.selected_scene_id == editor.selected_scene_id && cache.revision == revision
        && cache.saving == session.saving && cache.global_saving == global_saving
        && match (cache.draft.as_ref(), draft) {
            (None, None) => true,
            (Some(old), Some(current)) => old.scene_id == current.scene_id
                && old.display_name == current.manifest.display_name && old.runtime_scene == current.manifest.runtime_scene
                && old.environment.as_ref() == authored && old.dirty == current.environment_dirty,
            _ => false,
        }
    { return; }
    let resolved = authored.filter(|env| matches!(env.source,
        SceneEnvironmentSource::InheritDefault | SceneEnvironmentSource::Shared(_)))
        .map(|env| resolve_scene_environment(env, &global.draft.celestial_lighting, &global.draft.library));
    *cache = SharedEnvironment {
        open, loading: editor.scene_transition_in_progress, selected_scene_id: editor.selected_scene_id.clone(),
        saving: session.saving, global_saving, revision, resolved,
        draft: draft.map(|d| EnvironmentDraft {
            scene_id: d.scene_id.clone(), display_name: d.manifest.display_name.clone(),
            runtime_scene: d.manifest.runtime_scene.clone(), environment: authored.cloned(), dirty: d.environment_dirty,
        }),
    };
}
