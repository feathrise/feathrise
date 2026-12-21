//! 仅显式验收借用当前作者状态。只读引用跟随 World 生命周期，不能持有或替换演出草稿。
use super::{Kind, Lane};
use bevy::prelude::*;
use feathrise_cinematic::Cinematic;
use std::sync::Arc;

#[derive(Resource)]
pub struct ReadStudio(pub fn(&World) -> Option<StudioView<'_>>);

#[derive(Clone, Copy)]
pub struct StudioView<'a> {
    pub film: Option<&'a Cinematic>,
    pub bytes: Option<&'a Arc<Vec<u8>>>,
    pub current: bool,
    pub busy: bool,
    pub notice: &'a str,
    pub lane: Lane,
    pub kind: Kind,
    pub camera: Option<usize>,
    pub name: &'a str,
    pub at: &'a str,
    pub smooth: bool,
    pub edited: bool,
    pub playing: bool,
    pub previewing: bool,
    pub cursor: f32,
}
