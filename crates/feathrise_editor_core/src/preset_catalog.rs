//! 预设目录写入和热采用共用的输入与完成值。各域只替换自己的正式描述符类型。

/// 编辑按稳定 ID 原位替换，新建追加到目录末尾。
#[derive(Clone, Debug)]
pub enum CatalogMutation<D> {
    Upsert { original_id: Option<String>, descriptor: D },
    Delete { id: String },
}

/// 磁盘已发布，场景仍须等新修订并按目标 ID 检查存在性后才回写标签。
#[derive(Debug)]
pub struct CatalogWriteResult {
    pub baseline_revision: u64,
    pub preset_id: String,
    pub deleted: bool,
    pub tab_id: Option<u64>,
    pub message: String,
}
