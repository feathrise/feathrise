//! 把场景资料表单冻结为目录请求，只将匹配的结果交回已打开的场景。
#[cfg(test)]
mod tests;
use bevy::{prelude::*, tasks::futures::check_ready};
use crate::{authoring::{EditorAuthoringSession, workspace_asset_root},
    resources::{NewSceneForm, SceneEditorState, SceneFolderPersistence}};
use feathrise_editor_scene_model::browser::{folders::normalize_scene_name,
    types::{SceneEditTarget, EditedScene, SceneEditTask, SceneEditRequest}};
use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SceneCatalogAsset, SceneManifestAsset};

pub(crate) fn begin_scene_edit(
    target: &SceneEditTarget,
    name: &str,
    notes: &str,
    session: &EditorAuthoringSession,
    persistence: &mut SceneFolderPersistence,
    catalog: Option<&SceneCatalogAsset>,
) -> Result<(), String> {
    if session.saving || persistence.busy() {
        return Err("场景正在保存，请等待完成后编辑".into());
    }
    let name = normalize_scene_name(name)?;
    let entry = catalog
        .and_then(|catalog| catalog.scenes.iter().find(|entry| entry.id == target.id))
        .ok_or("目标场景尚未加载或已不存在")?
        .clone();
    if entry.display_name != target.original_name {
        return Err("场景名称已变化，请重新打开资料".into());
    }
    // 主网格草稿仍以改名前的 GLB 为来源，不能先替换其磁盘版本再让旧草稿覆盖。
    if name != entry.display_name && entry.placements_glb
        && session.draft.as_ref().is_some_and(|draft| draft.scene_id == entry.id
            && draft.source_glb_edits.scene_version(&entry.placements_path()).is_some())
    {
        return Err("主场景网格还有未保存的修改，请先保存网格再改场景名".into());
    }
    persistence.rename_task = Some(SceneEditTask::Queued(Box::new(SceneEditRequest {
        root: workspace_asset_root(), entry, target: target.clone(), name, notes: notes.to_owned(),
    })));
    Ok(())
}

pub(crate) fn poll_scene_edit(
    mut persistence: ResMut<SceneFolderPersistence>,
    mut session: ResMut<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    mut form: ResMut<NewSceneForm>,
    registry: Option<Res<feathrise_scene_content::SceneContentRegistry>>,
    mut catalogs: ResMut<Assets<SceneCatalogAsset>>,
    mut manifests: ResMut<Assets<SceneManifestAsset>>,
    asset_server: Res<AssetServer>,
    numeric: Option<Res<feathrise_editor_ui::ActiveNumericInput>>,
    mut windows: Query<&mut Window, With<bevy::window::PrimaryWindow>>,
) {
    let Some(SceneEditTask::Running(task)) = persistence.rename_task.as_mut() else {
        return;
    };
    let Some((manifest_path, result)) = check_ready(task) else {
        return;
    };
    persistence.rename_task = None;
    match result {
        Ok(result) => {
            let closed = finish_edit_dialog(
                &mut editor,
                &mut form,
                &result,
                numeric.as_ref().is_some_and(|input| input.entity.is_some()),
            );
            if closed && let Ok(mut window) = windows.single_mut() {
                window.ime_enabled = false;
            }
            if let Some(draft) = session
                .draft
                .as_mut()
                .filter(|draft| draft.scene_id == result.id)
            {
                draft.manifest.display_name.clone_from(&result.name);
                if let Some(index) = draft.scene_index_name.as_mut() {
                    index.clone_from(&result.name);
                }
                draft.manifest.notes.clone_from(&result.notes);
                if let Some((before, after)) = &result.glb_hashes
                    && draft.placement_glb_hash.as_ref() == Some(before) {
                    let path = draft.placements_path();
                    draft.source_glb_edits.accept_scene_rename(&path, before, after);
                    draft.placement_glb_hash = Some(after.clone());
                    asset_server.reload(std::path::PathBuf::from(path));
                }
            }
            if let Some(registry) = registry.as_deref() {
                if result.name_changed
                    && let Some(mut catalog) = catalogs.get_mut(&registry.catalog)
                    && let Some(entry) = catalog.scenes.iter_mut().find(|entry| entry.id == result.id)
                {
                    entry.display_name.clone_from(&result.name);
                }
                if let Some(handles) = registry.handles(&result.id)
                    && let Some(mut manifest) = manifests.get_mut(&handles.manifest)
                {
                    manifest.display_name.clone_from(&result.name);
                    manifest.notes.clone_from(&result.notes);
                }
            }
            if result.name_changed {
                asset_server.reload(SCENE_CATALOG_ASSET_PATH);
            }
            asset_server.reload(std::path::PathBuf::from(result.manifest_path));
            editor.status = format!("场景“{}”名称和备注已保存", result.name);
            if editor.new_scene_dialog_open
                && form.edit_target
                    .as_ref()
                    .is_some_and(|target| target.id == result.id)
            {
                editor.status.push_str("；表单中后续修改尚未保存");
            }
        }
        Err(error) => {
            asset_server.reload(std::path::PathBuf::from(manifest_path));
            asset_server.reload(SCENE_CATALOG_ASSET_PATH);
            report_edit_failure(&mut editor, &error);
        }
    }
}

fn finish_edit_dialog(
    editor: &mut SceneEditorState,
    form: &mut NewSceneForm,
    saved: &EditedScene,
    numeric_editing: bool,
) -> bool {
    if !editor.new_scene_dialog_open { return false; }
    let unchanged = !numeric_editing
        && form.name.trim() == saved.name
        && form.notes == saved.notes;
    let Some(target) = form.edit_target
        .as_mut()
        .filter(|target| target.id == saved.id)
    else {
        return false;
    };
    if unchanged {
        form.close(editor);
        return true;
    }
    target.original_name.clone_from(&saved.name);
    target.original_notes.clone_from(&saved.notes);
    false
}

fn report_edit_failure(editor: &mut SceneEditorState, error: &str) {
    editor.status = format!("场景资料编辑失败：{error}");
}
