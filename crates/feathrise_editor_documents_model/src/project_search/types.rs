//! 缺失引用的只读原始位置。原路径和字段不随文件栏的短摘要截断。

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MissingAssetStatus {
    #[default]
    Idle,
    Checking,
    Complete,
    Incomplete,
    Failed,
    Cancelled,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissingSourceVersion {
    Draft { generation: u64, revision: u64 },
    Disk([u8; 32]),
    /// 只检查场景 JSON 首块中的摆放引用，不声称检查了 BIN 和其他块。
    SceneGlb([u8; 32]),
}

impl MissingSourceVersion {
    pub fn scene_json(bytes: &[u8]) -> Self {
        use sha2::{Digest, Sha256};
        Self::SceneGlb(Sha256::digest(bytes).into())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneReference {
    pub scene_id: Option<String>,
    pub node: usize,
    pub placement_id: Option<String>,
}

impl SceneReference {
    /// 无效或重复的场景标记不能用于切场景，仍保留文件、节点和字段以供人工核对。
    pub fn scene_marker(value: &str) -> Option<String> {
        feathrise_scene_content::SceneId::parse(value).ok().map(|id| id.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingAssetIssue {
    pub source: String,
    pub version: MissingSourceVersion,
    pub path: String,
    pub reason: &'static str,
    pub field: String,
    pub line: usize,
    pub column: usize,
    pub scene: Option<SceneReference>,
    /// 本次未能完整复核的旧行只可查阅，不可用其位置选中新版对象。
    pub stale: bool,
}

impl MissingAssetIssue {
    pub fn physical_path(&self) -> &str {
        feathrise_editor_assets::json_fields::asset_path_label(&self.path).0
    }
}
