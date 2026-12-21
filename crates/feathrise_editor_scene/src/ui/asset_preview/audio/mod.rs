//! 场景只采集输入和播放权限。试听插件按原顺序使用同一份预览状态和媒体标签。

use crate::SceneEditorSystemSet;
use bevy::prelude::*;
use feathrise_editor_scene_model::audio::{AudioHost, AudioSystems};

mod context;
#[cfg(test)]
mod gpu_tests;
#[cfg(test)]
mod tests;

pub(super) fn install(app: &mut App) {
    // 选择和输入可能在同帧改变文件、焦点或模态。进入任务阶段后重新采样，再决定是否播放。
    app.init_resource::<AudioHost>()
        .add_systems(Update, (
            context::publish
                .after(super::workspace::actions)
                .after(super::interaction::handle_asset_preview_actions)
                .before(AudioSystems::Input)
                .in_set(SceneEditorSystemSet::Input),
            context::publish
                .after(super::loading::sync_asset_preview_selection)
                .before(AudioSystems::Drive)
                .in_set(SceneEditorSystemSet::Tasks),
        ))
        .configure_sets(Update, (
            AudioSystems::Input
                .before(super::navigation::control_asset_preview)
                .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard),
            AudioSystems::Drive.before(crate::game_authoring::ExternalPreviewAnimate),
            AudioSystems::Presentation
                .after(super::presentation::sync_asset_preview_controls)
                .before(super::subasset_presentation::sync_asset_preview_subassets),
        ));
}
