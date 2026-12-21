//! F4动态场景各数据域报告的统一分派入口。

mod common; // 场景身份、计数格式与植被R8统计口径只维护一份。
mod scene_content; // 总览、地形和地表读取作者草稿中的常数大小元数据。
mod scene; // 摆放、传送、边界和环境读取已加载作者文档。
mod vegetation; // 六种正式植被输出共享密度、候选和预览报告。
mod water; // 静水、河流、瀑布读取水域缓存。


use feathrise_editor_monitor_model::ReportInput;
use crate::resources::EditorSceneMonitorPage; // 当前叶子页决定唯一报告分支。

/// 只构建当前可见页报告，避免每次刷新为全部页面分配字符串。
pub(super) fn build_editor_scene_report(
    page: EditorSceneMonitorPage,                  // 当前互斥F4叶子页。
    input: &ReportInput<'_>,
) -> String {
    let editor = &input.editor;
    let session = &input.session;
    match page {
        EditorSceneMonitorPage::Overview => {
            scene_content::build_overview_report(editor, session)
        }
        EditorSceneMonitorPage::Terrain => scene_content::build_terrain_report(editor, session),
        EditorSceneMonitorPage::Surface => scene_content::build_surface_report(editor, session),
        EditorSceneMonitorPage::OrdinaryGrass
        | EditorSceneMonitorPage::Wheat
        | EditorSceneMonitorPage::MixedGrain
        | EditorSceneMonitorPage::Trees
        | EditorSceneMonitorPage::Shrubs
        | EditorSceneMonitorPage::Rocks => {
            vegetation::build_vegetation_report(page, input.bindings, editor, session)
        }
        EditorSceneMonitorPage::StillWater => {
            water::build_still_water_report(editor, session)
        }
        EditorSceneMonitorPage::Rivers => water::build_river_report(editor, session),
        EditorSceneMonitorPage::Waterfalls => {
            water::build_waterfall_report(editor, session)
        }
        EditorSceneMonitorPage::Placements => scene::build_placements_report(editor, session),
        EditorSceneMonitorPage::Portals => scene::build_portals_report(editor, session),
        EditorSceneMonitorPage::Boundaries => scene::build_boundaries_report(editor, session),
        EditorSceneMonitorPage::Environment => {
            scene::build_environment_report(editor, session, input.environment, input.weather, input.weather_override)
        } // 环境页与F12天气滑块必须显示同一有效预览比例。
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_fps_display::LodControlPresetBindings;
    use feathrise_atmosphere::{WeatherState, WeatherDebugOverride};

    #[test]
    fn all_pages_are_covered_by_the_full_scene_dispatch() {
        let weather_state = WeatherState::default(); // 自动天气默认值足以覆盖环境页分派。
        let weather_override = WeatherDebugOverride::default(); // 默认无强制或手动预览覆盖。
        let mut project_bindings = LodControlPresetBindings::default();
        for content in feathrise_fps_display::LodControlContent::ALL {
            project_bindings.bind(content, format!("test_{content:?}"));
        }
        // 普通工程与显式分类工程各走全部分支；不因隐藏分类页而缩小分派覆盖。
        for bindings in [None, Some(&project_bindings)] {
            for page in EditorSceneMonitorPage::ALL {
                let report = build_editor_scene_report(page, &ReportInput {
                    editor: Default::default(),
                    session: Default::default(),
                    bindings,
                    environment: None,
                    weather: &weather_state,
                    weather_override: &weather_override,
                });
                let expected = match (bindings.is_none(), page) {
                    (true, EditorSceneMonitorPage::OrdinaryGrass) => "叶片植被",
                    (true, EditorSceneMonitorPage::Trees) => "网格植被",
                    _ => page.label(),
                };
                assert!(report.starts_with(expected), "{page:?}应显示{expected}，实际为{report}");
                assert!(!report.contains("尚未接入")); // 完整监控不再保留旧树木首版占位文案。
            }
        }
    }
}
