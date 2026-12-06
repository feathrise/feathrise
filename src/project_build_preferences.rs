//! 当前工程的本地构建偏好，沿用作者设置的单飞写槽与原文身份保护。

use super::{publish_checked, read_optional};
use crate::project::ProjectContext;
use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "build.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    format: u32,
    project_id: String,
    #[serde(default)]
    auto_compile_on_save: bool,
}

pub(super) struct ProjectStore {
    context: ProjectContext,
    original: Option<Vec<u8>>,
    pub(super) auto_compile_on_save: bool,
    load_failed: bool,
}

impl ProjectStore {
    pub(super) fn load(context: &ProjectContext) -> (Self, Option<String>) {
        let mut store = Self {
            context: context.clone(),
            original: None,
            auto_compile_on_save: false,
            load_failed: false,
        };
        let read = (|| -> Result<_, String> {
            let original = read_optional(&context.checked_data_directory()?.join(FILE_NAME))?;
            let enabled = if let Some(bytes) = &original {
                let data: Stored = serde_json::from_slice(bytes)
                    .map_err(|error| format!("工程本地构建偏好损坏：{error}"))?;
                if data.format != 1 || data.project_id != context.id {
                    return Err("工程本地构建偏好的版本或工程身份不匹配".into());
                }
                data.auto_compile_on_save
            } else {
                false
            };
            Ok((original, enabled))
        })();
        match read {
            Ok((original, enabled)) => {
                store.original = original;
                store.auto_compile_on_save = enabled;
                (store, None)
            }
            Err(error) => {
                store.load_failed = true;
                (store, Some(error))
            }
        }
    }

    pub(super) fn save(&mut self, enabled: bool) -> Result<(), String> {
        if enabled == self.auto_compile_on_save {
            return Ok(()); // 只打开工程或调整其他偏好时保留缺省及原始字节。
        }
        if self.load_failed {
            return Err("工程本地构建偏好读取失败，已保留原文件，请修复后重新打开工程".into());
        }
        let file = self.context.ensure_data_directory()?.join(FILE_NAME);
        let mut bytes = serde_json::to_vec_pretty(&Stored {
            format: 1,
            project_id: self.context.id.clone(),
            auto_compile_on_save: enabled,
        })
        .map_err(|error| format!("无法编码工程本地构建偏好：{error}"))?;
        bytes.push(b'\n');
        publish_checked(&file, &self.original, &bytes)?;
        self.original = Some(bytes);
        self.auto_compile_on_save = enabled;
        Ok(())
    }
}
