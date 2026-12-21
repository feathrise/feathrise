//! 资产试听统一管理后台解码、播放设备和原位播放器。侧栏和中央标签共享一套输出。

use bevy::{
    audio::{AddAudioSource, AudioPlugin},
    prelude::*,
};
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_scene_model::audio::{AudioHost, AudioReadout, AudioScenes, AudioSystems};

mod components;
mod control;
mod decode;
mod drive;
mod io;
mod presentation;
mod resources;
mod scene;
mod source;
mod types;

pub struct AudioPreviewPlugin;

impl Plugin for AudioPreviewPlugin {
    fn build(&self, app: &mut App) {
        if app.is_plugin_added::<AudioPlugin>() {
            app.add_audio_source::<source::PreviewAudio>();
        } else {
            // 最小无声测试仍安装完整状态机；没有设备不能被伪造为正在播放。
            app.init_resource::<Assets<source::PreviewAudio>>();
        }
        app.init_resource::<resources::AudioPreviewState>()
            .init_resource::<AudioHost>()
            .init_resource::<AudioReadout>()
            .insert_resource(scenes())
            .add_systems(
                Update,
                (
                    control::input
                        .in_set(AudioSystems::Input)
                        .in_set(SceneEditorSystemSet::Input),
                    drive::drive
                        .in_set(AudioSystems::Drive)
                        .in_set(SceneEditorSystemSet::Tasks),
                    presentation::sync
                        .in_set(AudioSystems::Presentation)
                        .in_set(SceneEditorSystemSet::Presentation),
                ),
            );
    }
}

/// 轻量工作台和布局夹具也挂载同一份面板，无需启动音频设备。
pub fn scenes() -> AudioScenes {
    AudioScenes {
        panel: || Box::new(scene::panel()),
    }
}

/// 仅场景集成测试直接检查设备、解码任务和输入实体，正式插件只公开装配入口。
#[cfg(feature = "test-support")]
pub mod test_support {
    pub use crate::{
        components::{AudioButton, AudioPanel, AudioTrack},
        control::input,
        drive::drive,
        io::load,
        resources::AudioPreviewState,
        source::PreviewAudio,
        types::{AudioAction, AudioKey, AudioLoadResult, AudioLoadSlot, SliderField},
    };
}
