//! 工程关闭复用地表原目录/纹理派生事务；写入和热采用完成前不得退出。

use bevy::prelude::*;
use feathrise_editor_surface_model::{SurfacePresetEditorState, components::SurfaceNumericInput};
use feathrise_editor_ui::{ActiveNumericInput, ActiveNumericInputScrub};
use feathrise_scene_content::SurfacePresetRegistry;

pub fn request_project_save(world: &mut World, tab: u64) -> Result<(), String> {
    world.resource_scope(|world, mut state: Mut<SurfacePresetEditorState>| {
        let editing_number = world.get_resource::<ActiveNumericInput>().and_then(|input| input.entity);
        let dragging_number = world.get_resource::<ActiveNumericInputScrub>().and_then(|input| input.entity);
        if state.active_field.is_some()
            || [editing_number, dragging_number].into_iter().flatten()
                .any(|entity| world.get::<SurfaceNumericInput>(entity).is_some())
        {
            return Err("请先结束或取消地表预设字段编辑，再保存全部".into());
        }
        super::persistence::save_draft(&mut state, world.get_resource::<SurfacePresetRegistry>(), tab)
    })
}
