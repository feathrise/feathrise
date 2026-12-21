//! 工作台目录记录与后台产物；大型投影只通过Arc交接。
use crate::types::SceneBrowserEntry;
use std::{collections::HashMap, sync::Arc};

pub use feathrise_editor_scene_model::workbench::{AssetBrowserProbe, WorkbenchScene};

pub(super) struct CatalogResult {
    pub context: u64,
    pub source: Arc<Vec<WorkbenchScene>>,
    pub entries: Arc<Vec<SceneBrowserEntry>>,
    pub indices: HashMap<String, usize>,
}
