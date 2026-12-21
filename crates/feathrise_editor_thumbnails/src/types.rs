//! 缩略图完整身份、后台文件完成值与固定节点游标。

use bevy::prelude::*;
use feathrise_scene_content::SceneAssetKind;
pub(super) use feathrise_editor_thumbnails_model::{CacheEntry, FileStamp, SourceInfo, ThumbnailResult};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowKey {
    pub folder: String,
    pub start: usize,
    pub count: usize,
    pub revision: u64,
}

#[derive(Clone)]
pub(super) struct InspectionInput {
    pub explicit_texture: bool,
    pub path: String,
    pub kind: SceneAssetKind,
    pub previous: Option<SourceInfo>,
}

pub struct InspectionResult {
    pub epoch: u64,
    pub sources: Vec<(String, Result<SourceInfo, String>)>,
}

/// 逐个推进子节点，不能一次extend整个宽树的Children。
#[derive(Clone, Copy)]
pub struct NodeCursor {
    pub entity: Entity,
    pub child: usize,
    pub entered: bool,
    pub hidden: bool,
}

impl NodeCursor {
    pub fn new(entity: Entity) -> Self {
        Self {
            entity,
            child: 0,
            entered: false,
            hidden: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum JobPhase {
    Loading,
    Scanning,
    RevealPending,
    Rendering,
}
