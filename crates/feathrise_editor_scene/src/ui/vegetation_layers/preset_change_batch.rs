//! 多画布换预设在单槽后台准备，全部通过校验后沿用跨画布植被历史和发布。

#[cfg(test)]
#[path = "preset_change_batch_tests.rs"]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready},
};
use feathrise_scene_content::{
    SceneManifestAsset, TerrainId, VegetationPresetDescriptor, VegetationPresetRegistry,
};

use super::{PresetChangeSelection, Targets, batch_canvas_locked, validate_target};
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use feathrise_editor_surface_model::vegetation::VegetationCompiler;
use feathrise_editor_scene_model::vegetation::layers::{VegetationLayerWrites, output_uses_preset};
use crate::{
    authoring::{
        AuthoringRetirement, EditorAuthoringSession, EditorCommand, VegetationBrushStroke,
        density_canvas_is_active,
        terrain_documents::{TerrainCanvas, TerrainDocumentIdentity},
        vegetation_paint_scope::{
            self, VegetationPaintChange, VegetationPaintState, VegetationValues,
        },
    },
    resources::SceneEditorState,
    ui::{
        sidebars::{EditorLeftSidebarTab, SceneEditorSidebarState},
        vegetation_layers::VegetationBlankLayerAllocation,
        vegetation_preset_editor::VegetationUsageState,
    },
};

#[derive(Resource, Default)]
pub(crate) struct PresetChangeWork(Option<Pending>);

struct Pending {
    selection: Arc<PresetChangeSelection>,
    preset: (String, u64),
    revision: u64,
    terrain_revision: u64,
    task: Task<Result<Prepared, String>>,
}

struct Prepared {
    change: VegetationPaintChange,
    cold: BTreeMap<TerrainId, Arc<TerrainCanvas>>,
    replaced: usize,
    label: String,
}

impl PresetChangeWork {
    pub(in crate::ui::vegetation_layers) fn start(
        &mut self,
        editor: &mut SceneEditorState,
        session: &EditorAuthoringSession,
        registry: Option<&VegetationPresetRegistry>,
        compiler: Option<VegetationCompiler>,
        terrain_tools: feathrise_editor_scene_queries::terrain::TerrainTools,
        writes: VegetationLayerWrites,
    ) -> Result<(), String> {
        if self.0.is_some() {
            return Err("正在完成上一批植被预设处理，请稍候".into());
        }
        let request = editor
            .vegetation_preset_change
            .as_ref()
            .ok_or("批量更换已取消")?;
        let Targets::Batch(selection) = &request.targets else {
            return Err("请选择批量更换的图层".into());
        };
        let destination = request
            .candidate(registry)
            .ok_or("请在当前植被预设库中选择新预设")?;
        let source = registry
            .and_then(|registry| registry.resolve(&selection.source))
            .ok_or("原预设已换代，请重新查看使用位置")?;
        if source.id == destination.id {
            return Err("所选图层已使用该预设，请选择其他预设".into());
        }
        let draft = session.draft.as_ref().ok_or("当前场景作者数据尚未就绪")?;
        let store = &draft.terrain_documents;
        let active = store.active.as_ref().map(|active| &active.definition.id);
        if selection.layers.contains_key(&active.cloned())
            && density_canvas_is_active(draft)
            && session.vegetation_compiled_revision != session.vegetation_revision
        {
            return Err("请等当前植被密度编译完成后再应用".into());
        }
        let mut cached = BTreeMap::new();
        for terrain in selection.layers.keys() {
            if batch_canvas_locked(editor, draft, terrain.as_ref()) {
                return Err("勾选的植被所在网格已锁定，请先解锁".into());
            }
            let parked = match terrain {
                Some(id) if Some(id) != active => store.values.get(id),
                None if active.is_some() || store.root_vegetation.is_some() => Some(
                    store
                        .root_vegetation
                        .as_ref()
                        .ok_or("场景根植被画布尚未载入")?,
                ),
                _ => {
                    cached.insert(terrain.clone(), Arc::new(draft.terrain_canvas_snapshot()));
                    continue;
                }
            };
            if let Some(parked) = parked {
                cached.insert(terrain.clone(), parked.clone());
            }
        }
        let selection = selection.clone();
        let input = selection.clone();
        let (source, destination) = (source.clone(), destination.clone());
        let (manifest, root_folder) = (draft.manifest.clone(), draft.folder.clone());
        let preset = request.candidate.clone().expect("目标预设已按目录代次复核");
        // 只读所选的冷画布，沿用笔刷的私有植被读取。像素由 Arc 共享，到 CPU 池再编译。
        let task = IoTaskPool::get().spawn(async move {
            let mut cold = BTreeMap::new();
            if let Some(objects) = &manifest.terrains {
                for object in objects.iter() {
                    let key = Some(object.id.clone());
                    if !input.layers.contains_key(&key) {
                        continue;
                    }
                    if let Some(canvas) = cached.get(&key) {
                        if !canvas.identity.as_ref().is_some_and(|identity| {
                            identity.definition.vegetation_path == object.vegetation_path
                        }) {
                            return Err(format!("网格“{}”的植被来源已变化", object.display_name));
                        }
                        continue;
                    }
                    let identity = TerrainDocumentIdentity {
                        definition: Arc::new(object.clone()),
                        manifest: object.source_manifest(&manifest),
                        folder: feathrise_editor_scene_model::terrain::author_folder(object, &manifest.id, &root_folder),
                    };
                    let canvas = Arc::new((terrain_tools.load_vegetation)(identity, None, false)?);
                    cached.insert(key, canvas.clone());
                    cold.insert(object.id.clone(), canvas);
                }
            }
            AsyncComputeTaskPool::get()
                .spawn(async move {
                    prepare(
                        &input,
                        &manifest,
                        &root_folder,
                        cached,
                        cold,
                        &source,
                        &destination,
                        compiler,
                        writes,
                    )
                })
                .await
        });
        self.0 = Some(Pending {
            selection,
            revision: session.revision,
            terrain_revision: session.terrain_revision,
            preset,
            task,
        });
        editor.vegetation_preset_change.as_mut().unwrap().applying = true;
        Ok(())
    }
}

fn prepare(
    selection: &PresetChangeSelection,
    manifest: &SceneManifestAsset,
    root_folder: &str,
    mut canvases: BTreeMap<Option<TerrainId>, Arc<TerrainCanvas>>,
    cold: BTreeMap<TerrainId, Arc<TerrainCanvas>>,
    source: &VegetationPresetDescriptor,
    destination: &VegetationPresetDescriptor,
    compiler: Option<VegetationCompiler>,
    writes: VegetationLayerWrites,
) -> Result<Prepared, String> {
    let mut change = VegetationPaintChange {
        before_groups: manifest.vegetation_paint_groups.clone(),
        after_groups: manifest.vegetation_paint_groups.clone(),
        canvases: BTreeMap::new(),
    };
    let mut replaced = 0;
    for (terrain, ids) in &selection.layers {
        let canvas = canvases.remove(terrain).ok_or("勾选的植被画布已失效")?;
        let before = VegetationValues::capture(&canvas);
        let mut after = before.clone();
        let definition = after
            .definition
            .as_mut()
            .filter(|asset| asset.scene_id == selection.scene)
            .ok_or("勾选的植被画布未找到当前场景的作者数据")?;
        let authoring = definition
            .authoring
            .as_mut()
            .ok_or("勾选的植被尚未载入为可编辑作者层")?;
        let source_outputs: BTreeSet<_> = definition
            .layers
            .iter()
            .filter(|output| output_uses_preset(output, source))
            .map(|output| output.id.as_str())
            .collect();
        let mut indices = Vec::with_capacity(ids.len());
        for (index, layer) in authoring
            .layers
            .iter()
            .enumerate()
            .filter(|(_, layer)| ids.contains(&layer.id))
        {
            validate_target(
                &manifest.vegetation_paint_groups,
                terrain.as_ref(),
                &layer.id,
                &layer.label,
                layer.locked,
            )?;
            if !source_outputs.contains(layer.output_layer_id.as_str()) {
                return Err(format!("图层“{}”使用的预设已变化", layer.label));
            }
            indices.push(index);
        }
        if indices.len() != ids.len() {
            return Err("勾选的植被图层已变化，请重新查看使用位置".into());
        }
        let folder = canvas
            .identity
            .as_ref()
            .map_or(root_folder, |identity| identity.folder.as_str());
        replaced += (writes.replace)(
            destination,
            folder,
            &mut definition.layers,
            authoring,
            &indices,
        )?;
        authoring.validate(&definition.layers)?;
        if terrain.is_some() || manifest.terrains.is_none() {
            let bounds = canvas
                .identity
                .as_ref()
                .map_or(manifest, |identity| &identity.manifest);
            let compiler = compiler.ok_or("缺少地形植被编译插件")?;
            let compiled = (compiler.compile)(
                definition,
                &after.authors,
                bounds.world_min,
                bounds.world_max,
            )?;
            after.outputs = compiled.outputs;
            after.nonzero = compiled.nonzero_output_ids;
            after.stats = compiled.output_stats;
            after.conflicts = compiled.conflicts;
        }
        change.canvases.insert(terrain.clone(), (before, after));
    }
    Ok(Prepared {
        change,
        cold,
        replaced,
        label: destination.label.clone(),
    })
}

pub(in crate::ui) fn poll_batch_change(
    mut work: ResMut<PresetChangeWork>,
    usage: Res<VegetationUsageState>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut paint: ResMut<VegetationPaintState>,
    mut retire: ResMut<AuthoringRetirement>,
    registry: Option<Res<VegetationPresetRegistry>>,
    workspace: Res<PresetWorkspaceState>,
    sidebar: Res<SceneEditorSidebarState>,
    stroke: Res<VegetationBrushStroke>,
    allocation: Res<VegetationBlankLayerAllocation>,
) {
    if editor.vegetation_preset_change.as_ref().is_some_and(|request| {
        matches!(&request.targets, Targets::Batch(selection) if selection.disk_revision != usage.disk_revision())
    }) {
        editor.vegetation_preset_change = None;
        editor.status = "植被文件已变化，请重新查看使用位置".into();
    }
    let Some(pending) = work.0.as_mut() else {
        return;
    };
    let Some(result) = check_ready(&mut pending.task) else {
        return;
    };
    let pending = work.0.take().expect("只消费已结束的任务");
    let Some(request) = editor.vegetation_preset_change.as_ref().filter(|request|
        matches!(&request.targets, Targets::Batch(selection) if Arc::ptr_eq(&pending.selection, selection)))
    else { retire.push(result); return; };
    let current = request.matches(&editor, &session)
        && workspace.active_tab == PresetWorkspaceTab::Scene
        && sidebar.tool_page_visible(EditorLeftSidebarTab::Vegetation)
        && request.candidate.as_ref() == Some(&pending.preset)
        && request.candidate(registry.as_deref()).is_some()
        && session.vegetation_preset_delete.as_ref() != Some(&pending.preset.0)
        && session.revision == pending.revision
        && session.terrain_revision == pending.terrain_revision
        && !session.saving
        && !session.vegetation_cross_busy
        && !stroke.active
        && !allocation.busy()
        && session.draft.as_ref().is_some_and(|draft| {
            !pending
                .selection
                .layers
                .keys()
                .any(|terrain| batch_canvas_locked(&editor, draft, terrain.as_ref()))
        });
    if !current {
        retire.push(result);
        editor.vegetation_preset_change = None;
        editor.status = "场景或植被预设已变化，请重新勾选要更换的图层".into();
        return;
    }
    match result.and_then(|prepared| install(prepared, &mut session, &mut editor, &mut paint)) {
        Ok(()) => editor.vegetation_preset_change = None,
        Err(error) => {
            editor.vegetation_preset_change.as_mut().unwrap().applying = false;
            editor.status = format!("批量更换未应用：{error}");
        }
    }
}

fn install(
    prepared: Prepared,
    session: &mut EditorAuthoringSession,
    editor: &mut SceneEditorState,
    paint: &mut VegetationPaintState,
) -> Result<(), String> {
    let draft = session.draft.as_mut().ok_or("当前场景草稿已失效")?;
    if prepared
        .cold
        .keys()
        .any(|id| draft.terrain_documents.values.contains_key(id))
    {
        return Err("待更换的网格作者画布已重新载入，请重试".into());
    }
    let active = draft
        .terrain_documents
        .active
        .as_ref()
        .map(|active| active.definition.id.clone());
    let compiled = session.vegetation_compiled_revision == session.vegetation_revision
        || prepared.change.canvases.contains_key(&active);
    let cold_ids: Vec<_> = prepared.cold.keys().cloned().collect();
    draft.terrain_documents.values.extend(prepared.cold);
    if let Err(error) = vegetation_paint_scope::apply_history(draft, &prepared.change, false) {
        for id in cold_ids {
            draft.terrain_documents.values.remove(&id);
        }
        return Err(error);
    }
    // 发布和撤销均走同一跨画布完成值入口，顶栏继续保存当前场景的完整作者事务。
    paint.refresh(&prepared.change);
    session.vegetation_cross_busy = paint.busy();
    session.push_bounded_water_history(EditorCommand::VegetationPaintChanged(Box::new(
        prepared.change,
    )));
    session.mark_vegetation_structure_changed(editor);
    if compiled {
        session.vegetation_compiled_revision = session.vegetation_revision;
        session.vegetation_compiled_structure_revision = session.vegetation_structure_revision;
    }
    editor.status = format!(
        "已将 {} 个植被图层更换为“{}”",
        prepared.replaced, prepared.label
    );
    Ok(())
}
