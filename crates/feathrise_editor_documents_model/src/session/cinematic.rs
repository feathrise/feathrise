//! 时间轴固定所属场景和文件身份，共享文档在表单确认之前不允许写盘。
use feathrise_scene_content::SceneId;

pub fn is_path(path: &str) -> bool {
    path.len()
        .checked_sub(".cinematic.json".len())
        .and_then(|i| path.get(i..))
        .is_some_and(|s| s.eq_ignore_ascii_case(".cinematic.json"))
}

pub const FORM_NOTICE: &str = "演出表单有未应用的输入，请先新增、更新选中、应用设置或放弃输入";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub path: String,
    pub generation: u64,
    pub revision: u64,
}
impl Identity {
    pub fn matches(&self, doc: &super::types::Document) -> bool {
        self.path == doc.path && self.generation == doc.generation && self.revision == doc.revision
    }
}

/// 打开的演出跟随进入时的场景，文件会话仍由文档缓存按路径持有。
pub struct SceneCinematic {
    pub scene: SceneId,
    pub path: String,
}
