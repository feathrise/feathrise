//! 独立编辑器的启动与工程工作台；Cargo可在场景库的元数据就绪后编译本库。

mod blender_path_picker;
mod branding;
mod build_process;
#[cfg(windows)]
mod editor_frame_pacing;
mod build_artifacts; // 所有开发启动共用独立版本副本，不占用下一轮Cargo输出。
mod compiler_diagnostics;
use feathrise_scene_content::unique_json;
mod code_iteration;
mod project_export;
mod cinematic_movie;
mod environment_diagnostics;
mod folder_picker;
#[cfg(any(test, feature = "validation"))]
mod native_authoring_validation;
mod native_editor;
mod native_plugins; // 工程安装的DLL/SO工具，不把任何RPG作者实现链接到宿主。
mod native_play;
mod embedded_viewport;
mod viewport_mode;
#[cfg(feature = "validation")]
mod native_play_recovery_validation;
mod native_process;
mod portable_author;
mod project_log;
mod native_project_close;
mod native_project_lease;
mod native_project_menu;
#[cfg(feature = "validation")]
mod native_validation;
#[cfg(feature = "validation")]
mod locale_validation;
#[cfg(all(feature = "validation", windows))]
mod scene_format_validation;
#[cfg(feature = "validation")]
mod project_browser_validation;
#[cfg(feature = "validation")]
mod file_manager_validation;
mod project;
mod project_settings;
mod project_template;
#[cfg(test)]
mod template_camera_tests;
mod resource_paths;
mod user_preferences;
mod writable_paths;
mod workspace;
mod workspace_transport;
mod workspace_ui;
mod workspace_window;
mod window_chrome;
mod project_creation;
mod project_identity;
mod startup_document;
mod startup_store;

// 库的测试目标也会生成独立程序，使用与日常宿主一致的 Bevy 动态库。
#[cfg(all(test, feature = "bevy_dynamic_linking", not(target_family = "wasm")))]
extern crate bevy_dylib as _;

use std::path::PathBuf;

/// 读取宿主参数并启动工作台，显式验收参数沿用原入口。
pub fn run() -> Result<(), String> {
    // Unix系统选择器在独占短生命周期进程中运行；取消只结束本次对话框，不阻塞作者帧。
    #[cfg(unix)]
    if folder_picker::run_helper()? { return Ok(()); }
    let raw: Vec<_> = std::env::args_os().skip(1).collect();
    let mut args = raw.into_iter();
    let mut root = None;
    let mut target = None;
    let mut native_report = None;
    let mut embedded_report = None;
    let mut embedded_build_cancel_report = None;
    let mut plugin_report = None;
    let mut code_iteration_report = None;
    let mut export_report = None;
    let mut scene_format_report = None;
    let mut project_browser_report = None;
    let mut project_settings_report = None;
    let mut file_manager_report = None;
    let mut project_rules_report = None;
    let mut cinematic_author_report = None;
    let mut ui_bsn_report = None;
    let mut animation_controller_report = None;
    let mut plugin_package = None;
    let mut native = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--project") => {
                root = Some(PathBuf::from(args.next().ok_or("--project缺少目录")?))
            }
            Some("--target-dir") => {
                target = Some(PathBuf::from(args.next().ok_or("--target-dir缺少目录")?))
            }
            Some("--native-report") => {
                native_report = Some(PathBuf::from(
                    args.next().ok_or("--native-report缺少报告路径")?,
                ))
            }
            Some("--native-editor") => native = true,
            Some("--embedded-report") => {
                embedded_report = Some(PathBuf::from(args.next().ok_or("--embedded-report缺少报告路径")?));
            }
            Some("--embedded-build-cancel-report") => embedded_build_cancel_report = Some(PathBuf::from(args.next().ok_or("--embedded-build-cancel-report缺少报告路径")?)),
            Some("--plugin-report") => plugin_report = Some(PathBuf::from(args.next().ok_or("--plugin-report缺少路径")?)),
            Some("--code-iteration-report") => code_iteration_report = Some(PathBuf::from(args.next().ok_or("--code-iteration-report缺少路径")?)),
            Some("--export-report") => export_report = Some(PathBuf::from(args.next().ok_or("--export-report缺少路径")?)),
            Some("--scene-format-report") => scene_format_report = Some(PathBuf::from(args.next().ok_or("--scene-format-report缺少路径")?)),
            Some("--project-browser-report") => project_browser_report = Some(PathBuf::from(args.next().ok_or("--project-browser-report缺少路径")?)),
            Some("--project-settings-report") => project_settings_report = Some(PathBuf::from(args.next().ok_or("--project-settings-report缺少路径")?)),
            Some("--ui-bsn-report") => ui_bsn_report = Some(PathBuf::from(args.next().ok_or("--ui-bsn-report 缺少报告路径")?)),
            Some("--file-manager-report") => file_manager_report = Some(PathBuf::from(args.next().ok_or("--file-manager-report缺少路径")?)),
            Some("--project-rules-report") => project_rules_report = Some(PathBuf::from(args.next().ok_or("--project-rules-report缺少路径")?)),
            Some("--cinematic-author-report") => cinematic_author_report = Some(PathBuf::from(args.next().ok_or("--cinematic-author-report缺少路径")?)),
            Some("--animation-controller-report") => animation_controller_report = Some(PathBuf::from(args.next().ok_or("--animation-controller-report缺少路径")?)),
            Some("--plugin-package") => plugin_package = Some(PathBuf::from(args.next().ok_or("--plugin-package缺少插件文件或发布目录")?)),
            _ => {
                return Err(
                    "用法：cargo run [-- --project <工程目录>]；无参数进入工作台开始页。验收：--native-report、--embedded-report、--embedded-build-cancel-report、--code-iteration-report、--export-report、--scene-format-report、--project-browser-report、--project-settings-report、--file-manager-report、--project-rules-report、--cinematic-author-report 或 --plugin-report <报告路径>（插件另需 --plugin-package <插件文件或发布目录>）；详见 docs/开发与验收.md"
                        .into(),
                );
            }
        }
    }
    // 窗口、AssetServer 和后台工程任务共用启动时确定的唯一资源根；不依赖工程 cwd。
    let resource_mode = resource_paths::initialize()?;
    // 仅显式覆盖可跨实例传递；工程默认使用自己的target，不能继承宿主的默认缓存。
    let target_override = writable_paths::build_target_override(target)?;
    // 默认启动也保留原缓存路径校验；返回值只由显式validation夹具使用。
    let _validation_target = writable_paths::build_target(resource_mode, target_override.clone())?;
    // 每类验收各自创建独占夹具，不能同时选择而静默忽略另一个入口。
    let reports = [native_report.is_some(), embedded_report.is_some(), embedded_build_cancel_report.is_some(), plugin_report.is_some(), code_iteration_report.is_some(), export_report.is_some(), scene_format_report.is_some(), project_browser_report.is_some(), project_settings_report.is_some(), file_manager_report.is_some(), project_rules_report.is_some(), cinematic_author_report.is_some(), ui_bsn_report.is_some(), animation_controller_report.is_some()];
    if reports.into_iter().filter(|selected| *selected).count() > 1 {
        return Err("一轮只选择一种窗口验收入口".into());
    }
    if let Some(report) = embedded_build_cancel_report {
        #[cfg(all(feature = "validation", windows))]
        return embedded_viewport::validation::build_cancel::run(_validation_target, report);
        #[cfg(not(all(feature = "validation", windows)))]
        { let _ = report; return Err("工程3D停止编译验收需要Windows及显式validation".into()); }
    }
    if let Some(report) = export_report {
        #[cfg(all(feature = "validation", windows))]
        return project_export::validation::run(_validation_target, report);
        #[cfg(not(all(feature = "validation", windows)))]
        { let _ = report; return Err("工程导出窗口验收需要Windows及显式validation".into()); }
    }
    if let Some(report) = scene_format_report {
        #[cfg(all(feature = "validation", windows))]
        return scene_format_validation::run(_validation_target, report);
        #[cfg(not(all(feature = "validation", windows)))]
        { let _ = report; return Err("场景格式窗口验收需要Windows及显式validation".into()); }
    }
    if let Some(report) = project_browser_report {
        #[cfg(feature = "validation")]
        return project_browser_validation::run(_validation_target, report);
        #[cfg(not(feature = "validation"))]
        { let _ = report; return Err("工程目录窗口验收需要显式启用validation".into()); }
    }
    if let Some(report) = file_manager_report {
        #[cfg(feature = "validation")]
        return file_manager_validation::run(_validation_target, report);
        #[cfg(not(feature = "validation"))]
        { let _ = report; return Err("文件窗口验收需要显式启用validation".into()); }
    }
    if let Some(report) = project_rules_report {
        #[cfg(feature = "validation")]
        return file_manager_validation::run_rules(_validation_target, report);
        #[cfg(not(feature = "validation"))]
        { let _ = report; return Err("工程规则窗口验收需要显式启用 validation".into()); }
    }
    if let Some(report) = ui_bsn_report {
        #[cfg(feature = "validation")]
        return file_manager_validation::run_ui_bsn(_validation_target, report);
        #[cfg(not(feature = "validation"))]
        { let _ = report; return Err("界面布局实窗验收需要显式启用 validation".into()); }
    }
    if let Some(report) = cinematic_author_report {
        #[cfg(feature = "validation")]
        return file_manager_validation::run_cinematic(_validation_target, report);
        #[cfg(not(feature = "validation"))]
        { let _ = report; return Err("剧情演出窗口验收需要显式启用 validation".into()); }
    }
    if let Some(report) = animation_controller_report {
        #[cfg(feature = "validation")]
        return file_manager_validation::run_animation_controller(_validation_target, report);
        #[cfg(not(feature = "validation"))]
        { let _ = report; return Err("动画控制器窗口验收需要显式启用 validation".into()); }
    }
    if let Some(report) = project_settings_report {
        #[cfg(all(feature = "validation", windows))]
        return project_settings::validation::run(_validation_target, report);
        #[cfg(not(all(feature = "validation", windows)))]
        { let _ = report; return Err("工程设置窗口验收需要 Windows 及显式 validation".into()); }
    }
    if let Some(report) = code_iteration_report {
        #[cfg(all(feature = "validation", windows))]
        return code_iteration::validation::run(_validation_target, report);
        #[cfg(not(all(feature = "validation", windows)))]
        { let _ = report; return Err("此代码迭代窗口专项需要Windows及显式validation".into()); }
    }
    if let Some(report) = embedded_report {
        #[cfg(all(feature = "validation", windows))]
        return embedded_viewport::validation::run(_validation_target, report);
        #[cfg(not(all(feature = "validation", windows)))]
        {
            let _ = report;
            return Err("此原生工程视口专项需要Windows及显式validation".into());
        }
    }
    if let Some(report) = plugin_report {
        #[cfg(feature = "validation")]
        return native_plugins::validation::run(_validation_target, report, plugin_package.ok_or("插件验收需要--plugin-package")?);
        #[cfg(not(feature = "validation"))]
        { let _ = (report, plugin_package); return Err("插件验收需要显式启用validation".into()); }
    }
    if let Some(report) = native_report {
        #[cfg(all(feature = "validation", windows))]
        return native_validation::run(_validation_target, report);
        #[cfg(not(all(feature = "validation", windows)))]
        {
            let _ = report;
            return Err("窗口验收需要 cargo run --features validation -- --native-report <路径>".into());
        }
    }
    if native {
        return (|| {
            let project = project::open_for_editor(&root.ok_or("--native-editor需要--project")?)?;
            let target = writable_paths::project_target(&project.root, target_override.as_deref())?;
            native_editor::run(project, target, resource_mode)
        })()
        .inspect_err(|error| workspace::send_author_startup_failure(error));
    }
    workspace::run(root, target_override, resource_mode)
}
pub(crate) fn project_template_root() -> PathBuf {
    feathrise_editor_core::editor_resource_root()
}
