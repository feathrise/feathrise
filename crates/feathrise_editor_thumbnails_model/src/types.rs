//! 缩略图显示端只读取可见文件、已采用的图和错误。源身份与结果共用一个缓存条目。

use bevy::prelude::*;
use feathrise_scene_content::SceneAssetKind;
use std::{sync::Arc, time::SystemTime};

pub struct VisibleEntry {
    pub asset_path: String,
    pub is_directory: bool,
    pub kind: SceneAssetKind,
    pub selected: bool,
}

/// 装配器每步交出一个完整部件，最后一项同时携带整档世界范围。
pub struct LodPart {
    pub entity: Entity,
    pub mesh: Handle<Mesh>,
    pub material: Handle<StandardMaterial>,
    pub bounds: Option<(Vec3, Vec3)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FileStamp {
    pub length: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceInfo {
    pub primary: FileStamp,
    pub stamp: u64,
    // GLTF外部缓冲与纹理也参与失效检查；Arc使主线程只冻结浅快照。
    pub dependencies: Arc<[String]>,
}

#[derive(Clone)]
pub enum ThumbnailResult {
    Queued,
    Ready(Handle<Image>),
    Failed(String),
}

pub struct CacheEntry {
    pub source: Result<SourceInfo, String>,
    pub result: ThumbnailResult,
    pub used: u64,
}
