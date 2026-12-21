//! 仅后台发现和启动过程使用真实的可执行文件路径和固定参数。

/// 检测只返回已存在的可执行入口与固定前置参数，不缓存可执行的字符串命令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EditorLauncher {
    pub executable: std::path::PathBuf,
    pub prefix_args: Vec<std::ffi::OsString>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DetectedEditors {
    pub launchers: [Option<EditorLauncher>; 3],
}

pub(super) enum ExternalTaskReply {
    Detected(DetectedEditors),
    Opened { result: Result<String, String>, detected: DetectedEditors }, // 自动恢复入口后同一回执更新菜单缓存。
}
