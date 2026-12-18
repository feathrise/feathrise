//! 水域预览候选、已采用资产与被隐藏正式水面的统一清理辅助逻辑。

use bevy::prelude::*;
use feathrise_scene::{DynamicWaterMaterial, WaterGpuUploadQueue};

use super::super::resources::WaterPreviewState;

/// 只交还预览持有的句柄。实际释放由公共水面退役队列执行。
pub(super) fn remove_preview_assets(commands: &mut Commands, preview: &mut WaterPreviewState) {
    preview.replacement_source = None;
    preview.replacement_target = None;
    for spawn in preview.spawns.drain(..) {
        spawn.retire(commands);
    }
}

pub(super) fn discard_pending_preview(
    commands: &mut Commands,
    // 没有登记水面或上传票据时，清理不能把空批次标记为全局资产写入。
    meshes: &mut ResMut<Assets<Mesh>>,
    materials: &mut ResMut<Assets<DynamicWaterMaterial>>,
    uploads: &mut ResMut<WaterGpuUploadQueue>,
    preview: &mut WaterPreviewState,
) {
    let Some(mut pending) = preview.pending.take() else {
        return;
    };
    if let Some(ticket) = pending.ticket.take() {
        uploads.retire(ticket);
    }
    for entity in pending.warmup_entities.drain(..) {
        commands.entity(entity).try_despawn();
    }
    for staged in pending.staged.drain(..) {
        staged.discard(commands, meshes, materials);
    }
    feathrise_scene::retire_water_cpu(commands, pending);
}

pub(super) fn restore_hidden_runtime(commands: &mut Commands, preview: &mut WaterPreviewState) {
    for (entity, visibility) in preview.hidden_runtime_entities.drain(..) {
        commands.entity(entity).try_insert(visibility);
    }
}
