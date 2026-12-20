//! 小地图的单飞轮廓、滚动输入和原生排版身份，所有实例共用一套画面控件。
use crate::{components::*, types::SourceKey};
use bevy::{
    ecs::system::SystemParam,
    prelude::*,
    tasks::Task,
    text::{EditableText, TextLayoutInfo},
    ui::RelativeCursorPosition,
};

/// 轮廓固定真实输入实体、文件代次、内容修订和物理排版范围；光标闪烁不换代。
#[derive(Clone, Debug, PartialEq)]
pub struct MinimapKey {
    pub source: Entity,
    pub document: SourceKey,
    pub revision: u64,
    pub extent: Vec2,
    pub view_width: f32,
    pub glyphs: usize,
}

/// 栅格化前已量化到固定纹理的字形轮廓；每项8字节，不拷贝字串或字体图集。
#[derive(Clone, Copy, Debug)]
pub struct MinimapMark {
    pub min: [u16; 2],
    pub max: [u16; 2],
}

pub struct MinimapCollection {
    pub key: MinimapKey,
    pub cursor: usize,
    pub marks: Vec<MinimapMark>,
}

pub struct MinimapResult {
    pub key: MinimapKey,
    pub pixels: Vec<u8>,
}

pub struct MinimapPicture {
    pub key: MinimapKey,
    pub image: Handle<Image>,
}

#[derive(Clone, Debug)]
pub struct MinimapDrag {
    pub document: SourceKey,
    pub source: Entity,
    pub revision: u64,
    pub grab_ratio: f32,
}

/// 唯一代码小场景：一个有界快照/后台槽和当前纹理；失效任务完成前仍占槽。
#[derive(Resource, Default)]
pub struct DocumentMinimapState {
    pub picture: Option<MinimapPicture>,
    pub collecting: Option<MinimapCollection>,
    pub task: Option<Task<MinimapResult>>,
    pub rejected: Option<MinimapKey>,
    pub shown: bool,
    pub drag: Option<MinimapDrag>,
    pub mouse_owned: bool,
    pub wheel_owned: bool,
}

impl DocumentMinimapState {
    pub fn owns_mouse(&self) -> bool {
        self.mouse_owned || self.drag.is_some()
    }
    pub fn owns_wheel(&self) -> bool {
        self.wheel_owned
    }
}

#[derive(SystemParam)]
pub struct MinimapOutline<'w, 's> {
    pub state: ResMut<'w, DocumentMinimapState>,
    pub sources: Query<
        'w,
        's,
        (
            Entity,
            &'static DocumentSource,
            &'static ComputedNode,
            &'static TextLayoutInfo,
        ),
    >,
    pub images: ResMut<'w, Assets<Image>>,
}

#[derive(SystemParam)]
pub struct MinimapViewport<'w, 's> {
    pub state: Res<'w, DocumentMinimapState>,
    pub sources: Query<
        'w,
        's,
        (
            Entity,
            &'static ComputedNode,
            &'static TextLayoutInfo,
            &'static EditableText,
        ),
        With<DocumentSource>,
    >,
    pub rails: Query<'w, 's, &'static ComputedNode, With<DocumentMinimapRail>>,
    pub pictures: Query<
        'w,
        's,
        (&'static mut ImageNode, &'static mut Node),
        (With<DocumentMinimapImage>, Without<DocumentMinimapThumb>),
    >,
    pub thumbs: Query<
        'w,
        's,
        &'static mut Node,
        (With<DocumentMinimapThumb>, Without<DocumentMinimapImage>),
    >,
    pub labels: Query<'w, 's, &'static mut Text, With<DocumentMinimapLabel>>,
}

#[derive(SystemParam)]
pub struct MinimapPointer<'w, 's> {
    pub mouse: Res<'w, ButtonInput<MouseButton>>,
    pub state: ResMut<'w, DocumentMinimapState>,
    pub sources: Query<
        'w,
        's,
        (
            Entity,
            &'static DocumentSource,
            &'static ComputedNode,
            &'static TextLayoutInfo,
            &'static mut EditableText,
        ),
    >,
}

/// 宿主从同一个缩略轨道读取节点和交互，不跨查询拼接不同实体的指针状态。
pub struct MinimapTrack<'a> {
    pub rail: &'a ComputedNode,
    pub cursor: &'a RelativeCursorPosition,
    pub interacted: bool,
}
