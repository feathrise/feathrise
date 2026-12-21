//! 虚拟树行只冻结当前行、文件与模型代次。
use bevy::prelude::*;
use feathrise_editor_ui::localization::EditorLocale;

/// 公共行池上的 GLB 数据身份，换绑时废弃上一行的点击。
#[derive(Component, Clone, Default)]
pub struct Slot {
    pub bound: Option<(u64, usize, usize, EditorLocale)>,
}

impl Slot {
    pub fn identity(&self) -> Option<(u64, usize)> {
        self.bound.map(|(revision, raw, ..)| (revision, raw))
    }
}

#[derive(Component, Clone, Copy, Default)]
pub struct GltfRowCaption;

#[derive(Component)]
pub struct GltfRowGuide;

/// 左侧场景树正文的统一滚动视区。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorGltfBrowserList;

/// 按扁平树长度占位，固定行池只挂在这一层。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorGltfBrowserListContent;

/// 场景树行的唯一文本子节点。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorGltfBrowserRowText;

#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorGltfBrowserRowGlyph;

/// 行池只在分配槽位时通知会话绑定分支、开关和行身份，滚动复用不重新装配。
#[derive(Resource)]
pub struct TreeRowBindings(pub fn(&mut Commands, TreeRowEntities));

pub struct TreeRowEntities {
    pub slot: usize,
    pub row: Entity,
    pub branch: Entity,
    pub toggles: [(crate::browser::TreeRowToggle, Entity); crate::browser::TreeRowToggle::ALL.len()],
}
