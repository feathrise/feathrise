//! 唯一音频输出和有界加载槽；后台标签只在媒体工作区保留位置。

use super::{
    source::{PcmData, PlaybackCursor, PreviewAudio},
    types::*,
};
use bevy::prelude::*;
use feathrise_editor_scene_model::audio::AudioClock;
use std::{sync::Arc, time::Instant};

#[derive(Resource)]
pub struct AudioPreviewState {
    pub key: Option<AudioKey>,
    pub bookmark_root: Option<std::path::PathBuf>, // F12关闭后仍保留根身份，防止同名新根借用旧标签位置。
    pub generation: u64,
    pub pending: Option<AudioKey>,
    pub task: Option<AudioLoadSlot>,
    pub retired: Vec<Arc<PcmData>>, // 至多旧活动值和唯一迟到值，归还在同一IO槽。
    pub data: Option<Arc<PcmData>>,
    pub cursor: Option<Arc<PlaybackCursor>>,
    pub handle: Option<Handle<PreviewAudio>>,
    pub output: Option<Entity>,
    pub waiting: Option<Instant>,
    pub playing: bool,
    pub position: f64,
    pub volume: f32,
    pub applied_volume: f32,
    pub rebuild: bool,
    pub retry: bool,
    pub(super) bound_tab: Option<u64>, // 同路径媒体标签的身份，失焦或模态只改变播放权限。
    pub owner: Option<Option<u64>>, // Some(None)侧栏，Some(Some(id))中央，None隐藏。
    pub next_feedback: Instant,
    pub drag: Option<SliderDrag>,
}

impl Default for AudioPreviewState {
    fn default() -> Self {
        Self {
            key: None,
            bookmark_root: None,
            generation: 0,
            pending: None,
            task: None,
            retired: Vec::new(),
            data: None,
            cursor: None,
            handle: None,
            output: None,
            waiting: None,
            playing: false,
            position: 0.0,
            volume: 0.75,
            applied_volume: -1.0,
            rebuild: false,
            retry: false,
            bound_tab: None,
            owner: None,
            next_feedback: Instant::now(),
            drag: None,
        }
    }
}

impl AudioPreviewState {
    pub(super) fn playback_position(&self) -> f64 {
        self.cursor
            .as_ref()
            .map_or(self.position, |cursor| cursor.position())
    }

    pub fn seek(&mut self, position: f64) {
        let Some(data) = &self.data else { return };
        if !position.is_finite() {
            return;
        }
        self.position = position.clamp(0.0, data.duration());
        if let Some(cursor) = &self.cursor {
            self.rebuild |= cursor.finished(); // EOF后的Source不再被音频线程轮询，显式重建轻量光标。
            cursor.seek(data, self.position);
        }
    }
}
