//! 记忆只跟随实际采用的场景身份，既支持保留画布切换，又支持销毁后重建。
use super::SceneEditorViewportState;
use bevy::prelude::*;
use feathrise_editor_core::viewport::{EditorView,ViewportShading,orbit_angles_from_view};
use feathrise_scene_content::SceneId;
use std::collections::BTreeMap;

/// 单个场景离开时的观察状态；只记会话视角，不包含世界实体、纹理或作者草稿。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneEditorViewSnapshot {
    pub shading: ViewportShading,
    pub view: EditorView,
    pub orthographic: bool,
    pub center: Vec3,
    pub extent: f32,
    pub yaw: f32,
    pub pitch: f32,
}

/// 按场景记忆上次离开时的相机；加载阶段销毁RTT时仍保留，不写入场景或settings。
#[derive(Resource, Debug, Default)]
pub struct SceneEditorViewMemory {
    pub scenes: BTreeMap<SceneId, SceneEditorViewSnapshot>,
}

impl SceneEditorViewMemory {
    pub fn remember(&mut self, viewport: &SceneEditorViewportState, view: EditorView, orthographic: bool, shading: ViewportShading) {
        let Some(id) = viewport.framed_scene_id.as_ref() else { return; };
        self.scenes.insert(id.clone(), SceneEditorViewSnapshot {
            shading, view, orthographic, center: viewport.center,
            extent: viewport.extent, yaw: viewport.yaw, pitch: viewport.pitch,
        });
    }

    /// 切换后投影深度必须按新内容更新。读取旧观察快照时不复用旧相机、网格或裁剪范围。
    pub fn enter(&self, viewport: &mut SceneEditorViewportState, scene: SceneId) -> Option<SceneEditorViewSnapshot> {
        let previous = self.scenes.get(&scene).copied();
        viewport.framed_scene_id = Some(scene);
        viewport.scene_center = Vec3::ZERO;
        viewport.scene_half_extents = Vec3::new(16.0, 0.0, 16.0);
        if let Some(saved) = previous {
            viewport.center = saved.center;
            viewport.extent = saved.extent;
            viewport.yaw = saved.yaw;
            viewport.pitch = saved.pitch;
        } else {
            viewport.center = Vec3::ZERO;
            viewport.extent = 48.0;
            (viewport.yaw, viewport.pitch) = orbit_angles_from_view(EditorView::Perspective);
        }
        previous
    }
}
