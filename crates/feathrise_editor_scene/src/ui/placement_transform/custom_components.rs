//! 工程自定义组件使用完整摆放历史和作者保存事务。面板只持有这一选区的临时输入。
mod form;
#[cfg(test)]
mod tests;

use super::{PlacementTransformTarget, selected_target};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand},
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::gltf_browser::EditorGltfBrowserState,
};
use bevy::{
    input_focus::{FocusCause, InputFocus},
    prelude::*,
    text::EditableText,
};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_scene_content::editor_components::{ComponentCatalog, ComponentValues, Kind};
use serde_json::Value;
use std::sync::Arc;

#[derive(Component, Default, Clone, Copy)]
pub(crate) struct Panel;

#[derive(Default)]
pub(crate) struct Mounted(Option<(Entity, PlacementTransformTarget, bool)>);

#[derive(Clone, PartialEq)]
struct Address {
    id: String,
    pointer: String,
}

impl Address {
    fn get_mut<'a>(&self, data: &'a mut ComponentValues) -> Result<&'a mut Value, String> {
        data.get_mut(&self.id)
            .and_then(|v| v.pointer_mut(&self.pointer))
            .ok_or_else(|| format!("{}{} 已变化，请重新选择", self.id, self.pointer))
    }
}

#[derive(Component)]
pub(crate) struct Input {
    address: Address,
    kind: Kind,
    initial: String,
}

#[derive(Component, Clone)]
pub(crate) struct Button(Action);

#[derive(Clone)]
enum Action {
    Focus(Entity),
    Add(String),
    Remove(String),
    Set(Address, Value),
    UseAsset(Address),
    Append(Address, Value),
    DeleteItem(Address, usize),
    Apply,
}

impl Action {
    fn apply(&self, data: &mut ComponentValues, catalog: Option<&ComponentCatalog>) -> Result<(), String> {
        match self {
            Self::Add(id) => {
                let schema = catalog.and_then(|c| c.0.get(id)).ok_or("工程组件已失效")?;
                data.entry(id.clone()).or_insert_with(|| schema.default.clone());
            }
            Self::Remove(id) => {
                data.remove(id);
            }
            Self::Set(a, value) => *a.get_mut(data)? = value.clone(),
            Self::Append(a, value) => a
                .get_mut(data)?
                .as_array_mut()
                .ok_or("列表无效")?
                .push(value.clone()),
            Self::DeleteItem(a, i) => {
                let items = a.get_mut(data)?.as_array_mut().ok_or("列表无效")?;
                if *i >= items.len() {
                    return Err("列表已更改".into());
                }
                items.remove(*i);
            }
            Self::Apply | Self::UseAsset(_) => {}
            Self::Focus(_) => unreachable!(),
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn edit(
    mut commands: Commands,
    panel: Query<(Entity, &Node), With<Panel>>,
    buttons: Query<(&Button, &EditorButtonClick), Changed<EditorButtonClick>>,
    inputs: Query<(Entity, &Input, &EditableText)>,
    mut focus: ResMut<InputFocus>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    browser: Res<EditorGltfBrowserState>,
    catalog: Option<Res<ComponentCatalog>>,
    files: Option<Res<crate::ui::file_manager::FileWriteReservations>>,
    guard: Option<Res<SceneEditorNumericScrubMouseGuard>>,
    batch: Option<Res<crate::authoring::placement_batch::PlacementBatchState>>,
    selection: Option<Res<crate::viewport::multi_select::PlacementSelectionSet>>,
    mesh: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    mut mounted: Local<Mounted>,
) {
    let Ok((panel, node)) = panel.single() else {
        return;
    };
    let target = selected_target(&browser, &session).filter(|_| {
        editor.open
            && !editor.close_requested
            && !editor.new_scene_dialog_open
            && node.display != Display::None
            && !selection.as_ref().is_some_and(|s| s.members.len() > 1)
            && !mesh.as_ref().is_some_and(|s| s.active())
    });
    let next = target.map(|t| (panel, t, catalog.is_some()));
    if mounted.0 != next || catalog.as_ref().is_some_and(|c| c.is_changed()) {
        if focus.get().is_some_and(|entity| inputs.contains(entity)) {
            focus.clear();
        }
        commands.entity(panel).despawn_children();
        if let Some((_, target, _)) = &next {
            let record = &session.draft.as_ref().unwrap().placements.placements[target.record_index];
            form::show(
                &mut commands,
                panel,
                &record.id,
                &record.editor.components,
                catalog.as_deref(),
            );
        }
        mounted.0 = next;
        return; // 丢弃旧字段的释放边沿，切场景、切物体、撤销或工程换代都不能串写。
    }
    let Some((_, target, _)) = &mounted.0 else {
        return;
    };
    let Some((Button(action), _)) = buttons.iter().find(|(_, click)| click.is_clicked()) else {
        return;
    };
    if let Action::Focus(entity) = action {
        if inputs.contains(*entity) {
            focus.set(*entity, FocusCause::Navigated);
        }
        return;
    }
    if session.saving
        || guard.as_ref().is_some_and(|g| g.blocked())
        || batch.as_ref().is_some_and(|b| b.busy())
        || inputs.iter().any(|(_, _, text)| text.is_composing())
    {
        return;
    }
    if files.as_ref().is_some_and(|f| session.placement_file_locked(f)) {
        editor.status = crate::ui::file_manager::BLENDER_FILE_BLOCKER.into();
        return;
    }
    let index = target.record_index;
    let record = &session.draft.as_ref().unwrap().placements.placements[index];
    let mut after = record.clone();
    let data = &mut Arc::make_mut(&mut after.editor).components;
    // 同一次按钮操作带上所有已输入的值，列表删项前先按原下标收口。任一字段失败不改草稿。
    let result = (|| -> Result<(), String> {
        if let Some(catalog) = catalog.as_deref() {
            for (id, value) in data.iter_mut() {
                if let Some(schema) = catalog.0.get(id) {
                    let mut completed = value.clone();
                    if schema.complete(&mut completed).is_ok() {
                        *value = completed;
                    }
                }
            }
        }
        for (_, input, text) in &inputs {
            if matches!(action, Action::Remove(id) if *id == input.address.id) {
                continue;
            }
            let raw = if matches!(action, Action::UseAsset(a) if a == &input.address) {
                editor
                    .selected_asset
                    .clone()
                    .ok_or("请先在工程文件列表选中资源")?
            } else {
                text.value().to_string()
            };
            if raw == input.initial {
                continue;
            }
            if matches!(input.kind, Kind::PlacementId)
                && !raw.is_empty()
                && browser
                    .placement_record_index(&raw, target.structure_revision)
                    .is_none()
            {
                return Err(format!("当前场景找不到摆放 ID {raw}"));
            }
            *input.address.get_mut(data)? = input
                .kind
                .parse(&raw)
                .map_err(|e| format!("{}{} · {e}", input.address.id, input.address.pointer))?;
        }
        action.apply(data, catalog.as_deref())
    })();
    if let Err(e) = result {
        editor.status = e;
        return;
    }
    if *record == after {
        return;
    }
    let record = &mut session.draft.as_mut().unwrap().placements.placements[index];
    let before = std::mem::replace(record, after.clone());
    session.push_bounded_water_history(EditorCommand::PlacementChanged {
        record_index: index,
        before,
        after,
    });
    session.mark_changed(&mut editor);
    editor.status = "自定义组件已修改，请保存场景".into();
}
