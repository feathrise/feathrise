//! Markdown 与源码连续预览共用同一份构造、采用和退役状态。
use super::Revision;
use crate::{
    components::{DocumentPreviewBody, DocumentPreviewScroll},
    types::{DocumentFormat, PreviewPage},
};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::sync::Arc;

pub struct PreviewFrame<'a> {
    pub identity: Revision<'a>,
    pub format: DocumentFormat,
    pub preview: &'a Arc<Vec<PreviewPage>>,
    pub preview_scroll: Vec2,
    pub ready: bool,
}

/// 排版分块仅用于后台快照和固定预算构造；正文没有页码或换页身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewIdentity {
    pub path: String,
    pub generation: u64,
    pub revision: u64,
}

pub struct RenderedPreview {
    pub identity: PreviewIdentity,
    pub root: Entity,
}

pub struct PreviewBuild {
    pub identity: PreviewIdentity,
    pub root: Entity,
    pub literal: Option<Entity>,
    pub pages: Arc<Vec<PreviewPage>>,
    pub page: usize,
    pub block: usize,
}

/// 完整预览只有一个采用树、一个构造树与一个退役树，快速切文件不会无限排队。
#[derive(Resource, Default)]
pub struct PreviewRenderState {
    pub active: Option<RenderedPreview>,
    pub building: Option<PreviewBuild>,
    pub retiring: Option<Entity>,
}

#[derive(SystemParam)]
pub struct PreviewPanel<'w, 's> {
    pub commands: Commands<'w, 's>,
    pub server: Res<'w, AssetServer>,
    pub bodies: Query<'w, 's, Entity, With<DocumentPreviewBody>>,
    pub children: Query<'w, 's, &'static Children>,
    pub visibility: Query<'w, 's, &'static Visibility>,
    pub scrolls: Query<'w, 's, &'static mut ScrollPosition, With<DocumentPreviewScroll>>,
    pub rendering: ResMut<'w, PreviewRenderState>,
}
