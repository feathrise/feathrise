//! 场景只提供各作者的标签内容和活动表单工厂。挂载、显隐和输入保护由预设工作台统一处理。
use super::{
    building_presets::{
        BuildingPresetEditorState, spawn_active_building_editor, spawn_building_tabs,
    },
    surface_preset_editor::{
        SurfacePresetEditorState, spawn_active_surface_editor, spawn_surface_tabs,
    },
    vegetation_preset_editor::{
        VegetationPresetEditorState, spawn_active_vegetation_editor, spawn_vegetation_tabs,
    },
    water_preset_editor::{WaterPresetEditorState, spawn_active_water_editor, spawn_water_tabs},
};
use bevy::prelude::*;
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_editor_preset_workspace::PresetWorkspace;
use feathrise_editor_core::save_report::SaveFile;
use std::sync::Arc;

/// 四个单槽可以并行。按本次请求的领域读取原槽，不用当前活动标签替代冻结的请求身份。
pub(crate) fn files_for<'a>(world: &'a World, kind: &str) -> Option<&'a Arc<[SaveFile]>> {
    match kind {
        "surface" => world.get_resource::<SurfacePresetEditorState>()?.catalog_save.files(),
        "water" => world.get_resource::<WaterPresetEditorState>()?.catalog_save.files(),
        "vegetation" => world.get_resource::<VegetationPresetEditorState>()?.catalog_save.files(),
        "building" => world.get_resource::<BuildingPresetEditorState>()?.catalog_save.files(),
        _ => None,
    }
}

pub(super) fn sync_workspace(
    mut commands: Commands,
    mut workspace: PresetWorkspace,
    gltfs: Res<Assets<bevy::gltf::Gltf>>,
    gltf_meshes: Res<Assets<bevy::gltf::GltfMesh>>,
    vegetation: Res<VegetationPresetEditorState>,
    surface: Res<SurfacePresetEditorState>,
    water: Res<WaterPresetEditorState>,
    building: Res<BuildingPresetEditorState>,
    extension: Option<Res<feathrise_editor_surface_model::SurfaceEditorExtension>>,
    world: crate::resources::SceneEditorWorldSession,
    documents: Option<Res<super::scene_documents::SceneDocuments>>,
    editor: Option<Res<crate::resources::SceneEditorState>>,
    media: Option<Res<super::asset_preview::AssetPreviewWorkspace>>,
    preview: super::asset_preview::AssetPreviewMounts,
) {
    let Some((active, host, font)) = workspace.sync(
        &mut commands,
        world.ready(),
        media.as_ref().is_some_and(|m| m.editing_model()),
        water.tab_revision(),
        |tabs, active| {
            if let Some(documents) = documents.as_deref() {
                let selected = editor
                    .as_ref()
                    .and_then(|editor| editor.selected_scene_id.as_ref());
                super::scene_documents::spawn_scene_tabs(tabs, documents, selected, active);
            }
            spawn_vegetation_tabs(tabs, &vegetation, active);
            spawn_surface_tabs(tabs, &surface, active);
            spawn_water_tabs(tabs, &water, active);
            spawn_building_tabs(tabs, &building, active);
        },
        |commands| preview.park_embedded_panel(commands),
    ) else {
        return;
    };
    match active {
        PresetWorkspaceTab::Vegetation(tab) => {
            spawn_active_vegetation_editor(
                &mut commands,
                host,
                &font,
                tab,
                &vegetation,
                &gltfs,
                &gltf_meshes,
            );
        }
        PresetWorkspaceTab::Surface(_) => {
            spawn_active_surface_editor(
                &mut commands,
                host,
                &font,
                &surface,
                active,
                extension.as_deref(),
            );
        }
        PresetWorkspaceTab::Water(_) => {
            spawn_active_water_editor(&mut commands, host, &font, &water, active);
        }
        PresetWorkspaceTab::Building(_) => {
            spawn_active_building_editor(&mut commands, host, &font, &building, active);
        }
        // 其余宿主沿用原有工作区，应用作者读取同一个已呈现修订。
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::{IntoSystem, System};
    use bevy::prelude::World;

    use super::sync_workspace;

    #[test]
    fn workspace_sync_initializes_with_disjoint_page_queries() {
        let mut world = World::new();
        let mut system = IntoSystem::into_system(sync_workspace);
        system.initialize(&mut world); // 页面和挂载点查询若可能重叠，此处会以Bevy B0001失败。
    }
}
