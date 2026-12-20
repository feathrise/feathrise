//! 文档私有画面只借用当帧文件身份与已核验的内容。宿主保留输入权限、任务和保存会话。
pub mod minimap;
pub mod navigation;
pub mod preview;
pub mod syntax;

use crate::{navigation::types::TextIndex, types::SourceKey};
use bevy::prelude::Resource;

/// 稳定帧只借用路径，创建预览实体和字形快照时才复制文件身份。
#[derive(Clone, Copy)]
pub struct Revision<'a> {
    pub path: &'a str,
    pub generation: u64,
    pub revision: u64,
}

impl Revision<'_> {
    pub fn source_key(self) -> SourceKey {
        SourceKey {
            path: self.path.to_owned(),
            generation: self.generation,
        }
    }
}

/// 按原有输入、正文构造、布局后导航、原生字形着色的顺序分派。一次传入完整系统参数。
#[derive(Resource)]
pub struct DocumentViews {
    pub preview: fn(Option<preview::PreviewFrame<'_>>, preview::PreviewPanel),
    pub navigation: fn(Option<&TextIndex>, bool, navigation::NavigationPanel),
    pub syntax: fn(Option<(&syntax::SyntaxResult, syntax::ViewMode)>, syntax::SyntaxPanel),
    pub outline: fn(Option<Revision<'_>>, minimap::MinimapOutline),
    pub viewport: fn(Option<Revision<'_>>, minimap::MinimapViewport),
    pub pointer:
        fn(Option<Revision<'_>>, f32, Option<minimap::MinimapTrack<'_>>, minimap::MinimapPointer),
}
