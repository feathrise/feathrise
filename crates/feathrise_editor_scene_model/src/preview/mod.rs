//! 同一文件会话的挂载和范围扫描也供草稿替换、植被组合预览及子资产操作使用。
pub mod model;
pub mod subassets;
use bevy::prelude::*;

/// 跨库仅约定同帧采用顺序，动画、绑骨等工具不持有加载器。
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PreviewStage {
    Input, ImageGesture, Activity, Restore, Source, Invalidate, Catalog, Embedded, Poll, Primitive, View,
    Reveal, Position,
}

#[derive(Resource, Default, PartialEq)]
pub struct ImageInput {
    pub enabled: bool,
    pub blocked: bool,
    pub window: Option<Entity>,
}

pub fn file_preview_path(state: &feathrise_editor_animation_model::media::AssetPreviewState) -> Option<&str> {
    // 作者视口可能借用同一个文件，只有浏览会话能保存和恢复普通媒体标签的观察状态。
    if state.external_preview.is_some() || state.is_embedded() {
        return None;
    }
    state.selected_path.as_deref()
}

/// 原位组装由预设创建根，其他预览按文件标签或委托实例挂载。宿主调用后本帧就能决定相机显隐。
#[derive(Resource)]
pub struct StartPreview(pub fn(&mut Commands, &AssetServer,
    &mut feathrise_editor_animation_model::media::AssetPreviewState, Option<Entity>, Option<Entity>));
