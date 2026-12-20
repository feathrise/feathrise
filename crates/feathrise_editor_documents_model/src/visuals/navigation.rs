//! 实际可见行的行号、命中纹理和小地图标记缓存。
use super::minimap::DocumentMinimapState;
use crate::{
    components::{DocumentMinimapRail, DocumentSource},
    navigation::{components::*, types::IndexKey},
};
use bevy::{
    ecs::system::SystemParam,
    prelude::*,
    text::{EditableText, TextLayoutInfo},
};

#[derive(Clone, Debug, PartialEq)]
pub struct PaintKey {
    pub source: Entity,
    pub index: IndexKey,
    pub extent: Vec2,
    pub width: f32,
    pub scale: f32,
    pub lines: usize,
}

/// 一行只保存固定1024个横向像素；分帧续算用原生run/cluster索引，不反复扫描行首。
pub struct RowPaint {
    pub line: usize,
    pub run: usize,
    pub cluster: usize,
    pub x: f32,
    pub ready: bool,
    pub pixels: Vec<u8>,
}

pub struct RowSlot {
    pub number: Entity,
    pub highlight: Entity,
    pub paint: Option<RowPaint>,
}

#[derive(Resource, Default)]
pub struct NavigationPaint {
    pub key: Option<PaintKey>,
    pub rows: Vec<RowSlot>,
    pub atlas: Handle<Image>,
    pub overview: Handle<Image>,
    pub overview_cursor: usize,
    pub overview_pixels: Vec<u8>,
    pub overview_ready: bool,
}

#[derive(SystemParam)]
pub struct NavigationPanel<'w, 's> {
    pub minimap: Res<'w, DocumentMinimapState>,
    pub state: ResMut<'w, NavigationPaint>,
    pub commands: Commands<'w, 's>,
    pub images: ResMut<'w, Assets<Image>>,
    pub sources: Query<
        'w,
        's,
        (
            Entity,
            &'static DocumentSource,
            &'static EditableText,
            &'static ComputedNode,
            &'static TextLayoutInfo,
            &'static TextFont,
        ),
    >,
    pub hosts: Query<
        'w,
        's,
        (Entity, Has<NavigationGutter>),
        Or<(With<NavigationGutter>, With<NavigationMatchLayer>)>,
    >,
    pub rails: Query<'w, 's, &'static ComputedNode, With<DocumentMinimapRail>>,
    pub numbers: Query<
        'w,
        's,
        (&'static NavigationRow, &'static mut Node, &'static mut Text),
        Without<NavigationHighlight>,
    >,
    pub highlights: Query<
        'w,
        's,
        (
            &'static NavigationHighlight,
            &'static mut Node,
            &'static mut ImageNode,
        ),
        Without<NavigationRow>,
    >,
    pub overviews: Query<
        'w,
        's,
        (&'static mut Node, &'static mut ImageNode),
        (
            With<NavigationOverview>,
            Without<NavigationRow>,
            Without<NavigationHighlight>,
        ),
    >,
}
