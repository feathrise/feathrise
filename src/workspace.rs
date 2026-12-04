//! 同一主窗口的工程生命周期；原作者App按工程隔离，作为主窗口内的完整工作台呈现。
//!
//! 工程命令与状态使用有界低频通道；草稿、历史、视口和F12仍由原作者实例本地处理。
mod author;
mod host;
mod process;
mod resources;
mod types;
#[cfg(all(feature = "validation", windows))]
mod validation;

pub(crate) use author::{install as install_author, send_startup_failure as send_author_startup_failure};
pub(crate) use host::run;

use crate::{resource_paths::ResourceMode, user_preferences::Preferences, workspace_ui::*};

pub(crate) fn preferences(mode: ResourceMode) -> Result<(Preferences, Option<String>), String> {
    // 内嵌作者与隔离验收通过显式文件使用同一入口，作者切换工程目录前就固定路径。
    let home = crate::user_preferences::user_home()?;
    let file = match std::env::var_os("FEATHRISE_PREFERENCES_FILE") {
        Some(file) => file.into(),
        None => crate::writable_paths::default_preferences_file(mode, &home)?,
    };
    match Preferences::load_at(&file, &home) {
        Ok(preferences) => Ok((preferences, None)),
        // 读取失败时仍绑定原文件，复用只读托底以保护损坏配置。
        Err(error) => Ok((Preferences::fallback_at(file, home)?, Some(error))),
    }
}

fn model(preferences: &Preferences, project: Option<&crate::project::Project>) -> WorkspaceModel {
    WorkspaceModel {
        project: project.map(|project| WorkspaceProject {
            name: project.name.clone(),
            root: project.root.clone(),
        }),
        default_directory: preferences
            .default_project_directory
            .to_string_lossy()
            .into_owned(),
        recent: preferences
            .recent_projects
            .iter()
            .map(|entry| RecentEntry {
                name: entry.name.clone(),
                path: entry.path.clone(),
                last_opened: recent_time(entry.last_opened_unix_seconds),
                pinned: entry.pinned,
            })
            .collect(),
        busy: false,
        cancellable: false,
        opening: None,
        status: if project.is_some() {
            "工程已打开"
        } else {
            "未打开工程"
        }
        .into(),
        revision: 1,
    }
}

fn recent_time(timestamp: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(timestamp);
    match now.saturating_sub(timestamp) {
        0..60 => "刚刚".into(),
        seconds @ 60..3600 => format!("{} 分钟前", seconds / 60),
        seconds @ 3600..86400 => format!("{} 小时前", seconds / 3600),
        seconds => format!("{} 天前", seconds / 86400),
    }
}
