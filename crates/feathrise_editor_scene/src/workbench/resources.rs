//! 独立宿主提供的轻量UI快照与真实布局回报，不保存作者数据或World指针。
use super::{WorkbenchScene, types::CatalogResult};
use bevy::{prelude::*, tasks::Task};
use std::{collections::HashMap, sync::Arc};

pub use feathrise_editor_scene_model::workbench::{BlenderPathPicker, WorkbenchModel, WorkbenchProbe, WorkbenchProjectOpenProgress, WorkbenchSettingsAccess};

/// 一份构建、一份退役：旧投影和索引的析构也留在后台，禁止在UI帧释放整张目录。
#[derive(Resource, Default)]
pub(super) struct CatalogJob {
    pub task: Option<Task<CatalogResult>>,
    pub retirement: Option<Task<()>>,
    pub adopted: Option<(u64, Arc<Vec<WorkbenchScene>>)>,
    pub indices: HashMap<String, usize>,
}
