//! 场景集成测试直接观察文档插件缓存与原生字形，生产构建只安装一份分词驱动。
use feathrise_editor_document_session::testing::syntax::{index, resources, paint};
mod tests;
mod types;

pub(super) use tests::{gpu_assert_input, gpu_assert_syntax};
