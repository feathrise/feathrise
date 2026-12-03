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

use crate::{user_preferences::{Location, Preferences}, workspace_ui::*};

pub(crate) fn preferences() -> Result<(Preferences, Option<String>), String> {
    // 内嵌作者沿用宿主本次已采用的文件。显式覆盖和验收也从这个入口隔离。
    let override_file = std::env::var_os("FEATHRISE_PREFERENCES_FILE");
    let home = crate::user_preferences::user_home()?;
    let select_directory = override_file.is_none();
    let default_file = match override_file {
        Some(file) => file.into(),
        None => crate::writable_paths::preferences_file(&home)?,
    };
    let location = select_directory.then(|| directory_selection(&default_file)).transpose();
    read_preferences(default_file, home, location)
}

fn directory_selection(default_file: &std::path::Path) -> Result<Location, String> {
    std::env::current_exe().map_err(|error| format!("无法定位编辑器程序：{error}"))
        .and_then(|exe| Location::load(default_file.to_path_buf(), exe.with_file_name("")))
}

#[cfg(feature = "validation")]
fn validation_preferences(plan: &SettingsDirectoryValidation) -> Result<(Preferences, Option<String>), String> {
    let file = plan.preferences_file();
    let location = directory_selection(&file)?;
    plan.verify_selection(&location)?;
    read_preferences(file, crate::user_preferences::user_home()?, Ok(Some(location)))
}

fn read_preferences(
    default_file: std::path::PathBuf,
    home: std::path::PathBuf,
    selected: Result<Option<Location>, String>,
) -> Result<(Preferences, Option<String>), String> {
    let mut notices = Vec::new();
    let mut file = default_file;
    let location = match selected {
        Ok(Some(mut selected)) => {
            if let Err(error) = selected.apply_pending(&home) {
                notices.push(format!("设置保存目录尚未切换：{error}"));
            }
            match selected.current_file() {
                Ok(current) => file = current,
                Err(error) => notices.push(error),
            }
            Some(selected)
        }
        Ok(None) => None,
        Err(error) => { notices.push(error); None }
    };
    let mut preferences = match Preferences::load_at(&file, &home) {
        Ok(value) => value,
        Err(error) => {
            notices.push(error);
            // 文件读取失败时保留当前选址和原文，不能从另一目录写入托底设置。
            Preferences::fallback_at(file, home)?
        }
    };
    preferences.location = location;
    Ok((preferences, (!notices.is_empty()).then(|| notices.join("；"))))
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
        settings_directory: preferences.location.as_ref().map(|location| SettingsDirectory {
            configured: location.configured(),
            current: preferences.file().parent().expect("已验证的个人设置文件须有父目录").to_path_buf(),
            pending: location.pending_directory(),
        }),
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
