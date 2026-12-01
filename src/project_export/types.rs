//! 工程导出的完成回执；只携带已发布目录与统计，不把大型文件清单送回作者帧。

use std::path::PathBuf;

/// 三种交付方式共用同一导出事务；PAK 的下一次发布以旧包清单为增量基线。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AssetMode {
    #[default]
    External,
    Embedded,
    Pak,
}

impl AssetMode {
    pub(crate) fn label(self) -> &'static str {
        match self { Self::External => "外置资产", Self::Embedded => "嵌入程序", Self::Pak => "PAK 增量资产包" }
    }
    pub(crate) fn help(self) -> &'static str {
        match self {
            Self::External => "资产随导出目录分发，便于直接检查和替换。",
            Self::Embedded => "通过 bevy_embedded_assets 将资产编入程序；需要 SDK 支持 embedded_assets。",
            Self::Pak => "首次生成基础包，再次导出时生成增量补丁；需要 SDK 支持 asset_pak。",
        }
    }
    pub(crate) fn feature(self) -> Option<&'static str> {
        match self { Self::External => None, Self::Embedded => Some("feathrise_runtime/embedded_assets"), Self::Pak => Some("feathrise_runtime/asset_pak") }
    }
}

#[derive(bevy::prelude::Resource, Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ExportOptions {
    pub destination: String,
    pub assets: AssetMode,
    pub profile: feathrise_editor_core::ProjectBuildProfile,
    pub backend: crate::native_play::ProjectBuildBackend,
    pub default_features: bool,
    pub features: Vec<String>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self { destination: String::new(), assets: AssetMode::External,
            profile: feathrise_editor_core::ProjectBuildProfile::Release,
            backend: crate::native_play::ProjectBuildBackend::Native,
            default_features: true, features: Vec::new() }
    }
}

impl ExportOptions {
    pub(crate) fn build_features(&self) -> crate::native_play::ProjectBuildFeatures {
        crate::native_play::ProjectBuildFeatures::new(self.default_features, self.features.clone())
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct ExportReceipt {
    pub directory: PathBuf,
    pub executable: PathBuf,
    pub files: usize,
    pub bytes: u64,
    /// 新包已经完整发布时，旧备份被占用只形成提示，不把成功误报为失败。
    pub warning: Option<String>,
}
