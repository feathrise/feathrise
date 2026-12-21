//! 只解析工作台当前来源。相机和灯光始终由公共视口更新。
use bevy::prelude::*;
use feathrise_editor_scene_model::viewport::shading::ShadingInputs;
use feathrise_editor_animation_model::media::AssetPreviewState;
use feathrise_editor_core::PresetWorkspaceState;
#[cfg(test)]
pub(super) use feathrise_editor_viewport_session::testing::sync;

pub(super) fn capture(
    mut commands: Commands, editor: Res<crate::resources::SceneEditorState>,
    preview: Option<Res<AssetPreviewState>>, workspace: Option<Res<PresetWorkspaceState>>,
    vegetation: Option<Res<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>,
    current: Option<ResMut<ShadingInputs>>,
) {
    let embedded_wire = preview.as_ref().and_then(|p| p.embedded_model).and_then(|key| {
        let source = vegetation.as_ref()?.mesh_preview(workspace.as_ref()?.active_tab)?;
        (source.key == key).then_some(source.wire)
    });
    let inputs = ShadingInputs { scene: editor.shading, embedded_wire };
    if let Some(mut current) = current { current.set_if_neq(inputs); }
    else { commands.insert_resource(inputs); }
}
