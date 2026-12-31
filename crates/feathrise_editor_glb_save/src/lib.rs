//! GLB 的文件版本与保存事务。编辑层负责解析和编码，这里只借用磁盘基线和冻结的外链。

mod external;
mod transaction;
mod types;

pub use external::{
    check_external, decode_buffer_uri, file_matches_bytes, frozen_resource, same_external, snapshot_digest,
};
pub use types::{DiskVersion, ExternalCapture, ExternalInput, FrozenExternal, GlbWrite};

#[cfg(test)]
mod tests;
