//! 按真实作用域与资源身份增量回显；不写草稿、运行时天气、相机或保存状态。

use bevy::prelude::*;
use feathrise_atmosphere::{
    AuthoredSkyboxPhase, AuthoredSkyboxStatus, WorldClock, WorldEnvironmentModifiers,
};
use feathrise_scene_content::{ResolvedSceneEnvironment, SceneEnvironmentDescriptor, SceneEnvironmentSource, SceneId, SceneSkyMode, resolve_scene_environment};

use super::components::{EnvironmentMapControls, EnvironmentSidebarText};
use super::helpers::current_ibl_values;
use super::types::{CurrentIblValues, EnvironmentObservation, EnvironmentTextField};
use crate::authoring::{
    EditorAuthoringSession, GlobalEnvironmentAuthoringState, GlobalEnvironmentSaveTask, sky_preview_revision,
};
use crate::components::{SceneEditorCamera, SceneEditorEnvironmentText};
use crate::resources::SceneEditorState;
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
use crate::ui::theme as colors;

/// 共享天空、日月、模拟和场景卡都读取同一份 SDK 解析结果，包括失效引用与旧工程的隐式默认。
#[derive(Resource, Default)]
pub(crate) struct SharedEnvironment(Option<(SceneId, SceneEnvironmentSource, u64, ResolvedSceneEnvironment)>);

impl SharedEnvironment {
    pub(crate) fn value(&self) -> Option<&ResolvedSceneEnvironment> { self.0.as_ref().map(|entry| &entry.3) }
}

pub(crate) fn refresh_shared_environment(
    editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>, global: Res<GlobalEnvironmentAuthoringState>,
    mut cache: ResMut<SharedEnvironment>,
) {
    let draft = super::inspector::active_draft(&editor, &session).filter(|draft| matches!(
        draft.manifest.environment.source, SceneEnvironmentSource::InheritDefault | SceneEnvironmentSource::Shared(_)));
    let Some(draft) = draft else {
        if cache.0.is_some() { cache.0 = None; }
        return;
    };
    let env = &draft.manifest.environment;
    let revision = sky_preview_revision(&session, Some(&global));
    if cache.0.as_ref().is_some_and(|(id, source, stamp, _)| *id == draft.scene_id && *source == env.source && *stamp == revision) { return; }
    cache.0 = Some((draft.scene_id.clone(), env.source.clone(), revision,
        resolve_scene_environment(env, &global.draft.celestial_lighting, &global.draft.library)));
}

fn same_ibl(before: Option<&AuthoredSkyboxStatus>, current: Option<&AuthoredSkyboxStatus>) -> bool {
    match (before, current) {
        (Some(before), Some(current)) => {
            before.phase == current.phase
                && before.asset_path == current.asset_path
                && before.revision == current.revision
                && before.detail == current.detail
                && before.visible_skybox_active == current.visible_skybox_active
        }
        (None, None) => true,
        _ => false,
    }
}

fn same_source(
    before: Option<&SceneEnvironmentDescriptor>,
    current: Option<&SceneEnvironmentDescriptor>,
) -> bool {
    match (before, current) {
        (Some(before), Some(current)) => {
            before.sky_mode == current.sky_mode
                && before.skybox_path == current.skybox_path
                && before.weather == current.weather
        }
        (None, None) => true,
        _ => false,
    }
} // 数值及天体覆盖由原字段持有；拖动它们不复制静态来源路径或重做概览。

/// 缓存用户实际看到的整数计算值，时钟亚秒变化不反复重排文本或复制静态来源。
fn displayed_values(values: CurrentIblValues) -> CurrentIblValues {
    CurrentIblValues {
        day_night_factor: (values.day_night_factor * 100.0).round() / 100.0,
        diffuse: values.diffuse.round(),
        specular: values.specular.round(),
        skybox: values.skybox.round(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_editor_environment_text(
    editor: Res<SceneEditorState>,
    locale: Option<Res<feathrise_editor_ui::localization::EditorLocale>>,
    session: Res<EditorAuthoringSession>,
    global: Res<GlobalEnvironmentAuthoringState>,
    global_save: Res<GlobalEnvironmentSaveTask>,
    sidebar: Res<SceneEditorSidebarState>,
    clock: Res<WorldClock>,
    modifiers: Res<WorldEnvironmentModifiers>,
    ibl: Query<Option<&AuthoredSkyboxStatus>, With<SceneEditorCamera>>,
    added: Query<(), Added<SceneEditorEnvironmentText>>,
    mut previous: Local<Option<EnvironmentObservation>>,
    shared: Res<SharedEnvironment>,
    mut texts: Query<
        (
            &EnvironmentSidebarText,
            &mut Text,
            &mut Node,
            &mut TextColor,
        ),
        Without<EnvironmentMapControls>,
    >,
    mut scene_controls: Query<
        &mut Node,
        (
            With<EnvironmentMapControls>,
            Without<EnvironmentSidebarText>,
        ),
    >,
) {
    if !editor.open || sidebar.right != EditorRightSidebarTab::Environment {
        return;
    }
    let draft = session.draft.as_ref().filter(|draft| {
        editor.selected_scene_id.as_ref() == Some(&draft.scene_id) && !editor.scene_transition_in_progress
    }); // 同名场景不构成身份；切换场景空窗不能呈现旧草稿参数。
    let dynamic = draft.filter(|draft| draft.manifest.is_data_driven());
    let authored = dynamic.map(|draft| &draft.manifest.environment);
    let revision = sky_preview_revision(&session, Some(&global));
    let resolved = shared.value();
    let environment = resolved.map(|value| &value.environment).or(authored);
    let source = authored.map(|environment| &environment.source);
    let current = environment
        .map(|environment| displayed_values(current_ibl_values(environment, &clock, &modifiers)));
    let simulation = environment.filter(|_| matches!(source,
        Some(SceneEnvironmentSource::InheritDefault | SceneEnvironmentSource::Shared(_))))
        .and_then(|environment| environment.simulation);
    let draft_scene_id = session.draft.as_ref().map(|draft| &draft.scene_id);
    let scene_name = draft.map(|draft| &draft.manifest.display_name);
    let runtime_scene = draft.map(|draft| &draft.manifest.runtime_scene);
    let ibl_status = ibl.single().ok().flatten();
    let dirty = dynamic.is_some_and(|draft| draft.environment_dirty);
    let global_saving = global_save.task.is_some() || (session.saving && global.dirty);
    let locale = locale.as_deref().copied().unwrap_or_default();
    let first = previous.as_ref().is_none_or(|old| old.locale != locale) || !added.is_empty();
    let old = previous.get_or_insert_with(EnvironmentObservation::default);
    old.locale = locale;
    let scene_changed = first
        || old.scene_id.as_ref() != editor.selected_scene_id.as_ref()
        || old.draft_scene_id.as_ref() != draft_scene_id
        || old.scene_name.as_ref() != scene_name
        || old.runtime_scene.as_ref() != runtime_scene
        || old.environment_source.as_ref() != source
        || old.library_listing_revision != global.library_listing_revision
        || !same_source(old.environment.as_ref(), environment)
        || old.loading != editor.scene_transition_in_progress;
    let values_changed = scene_changed || old.current_values != current || old.simulation != simulation;
    let feedback_changed = scene_changed
        || old.environment_revision != revision
        || old.environment_dirty != dirty
        || old.saving != session.saving
        || !same_ibl(old.ibl.as_ref(), ibl_status);
    let global_changed = first
        || old.global_initialized != global.initialized
        || old.global_dirty != global.dirty
        || old.global_saving != global_saving
        || old.global_error != global.load_error;
    if !scene_changed && !values_changed && !feedback_changed && !global_changed {
        return;
    }

    for mut node in &mut scene_controls {
        let display = if matches!(source, Some(SceneEnvironmentSource::Legacy | SceneEnvironmentSource::Local)) {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }

    let scene_text = scene_changed.then(|| {
        if editor.scene_transition_in_progress {
            return (
                locale.editor_label("场景加载中").into(),
                String::new(),
                locale.text("environment.scene.switching_hint").into(),
            );
        }
        let Some(draft) = draft else {
            return if editor.selected_scene_id.is_some() {
                (
                    locale.text("environment.scene.loading").into(),
                    String::new(),
                    locale.text("environment.scene.loading_hint").into(),
                )
            } else {
                (
                    locale.text("environment.scene.none").into(),
                    String::new(),
                    locale.text("environment.scene.none_hint").into(),
                )
            };
        };
        let name = draft.manifest.display_name.clone();
        let Some(environment) = environment else {
            return (
                name,
                format!("固定场景  {}", draft.manifest.runtime_scene),
                "固定场景沿用原环境系统，不提供动态场景参数或天体覆盖。".into(),
            );
        };
        let visible = match environment.sky_mode {
            SceneSkyMode::Dynamic => "动态大气与云；天空盒亮度仅为切换保留",
            SceneSkyMode::Skybox => "主Cube背景；关闭动态大气与云",
        };
        let profile_name = resolved.and_then(|value| value.profile_id.as_deref()).and_then(|id| {
            global.draft.library.profiles.get(id).map(|profile| profile.name.as_str())
        }).unwrap_or("安全默认");
        let missing = resolved.and_then(|value| value.missing_profile.as_deref());
        let source_text = if let Some(id) = missing {
            format!("全局方案 {id} 缺失 · 使用场景已有外观")
        } else {
            match source {
                Some(SceneEnvironmentSource::InheritDefault) => format!("继承工程默认 · {profile_name}"),
                Some(SceneEnvironmentSource::Shared(_)) => format!("共享方案 · {profile_name}"),
                Some(SceneEnvironmentSource::Local) => "场景独立副本".to_owned(),
                _ => "场景原有配置".to_owned(),
            }
        };
        (
            name,
            format!(
                "环境来源  {source_text}\n天空模式  {}\n可见来源  {visible}\n天空资源  {}\n场景气候（只读）  {} · {}",
                environment.sky_mode.display_name(),
                environment.skybox_path.as_deref().unwrap_or("未设置"),
                environment.weather.region.display_name(),
                environment.weather.climate.display_name()
            ),
            match source {
                Some(SceneEnvironmentSource::Local) => "此场景独立保存环境外观。",
                Some(SceneEnvironmentSource::InheritDefault | SceneEnvironmentSource::Shared(_)) =>
                    "共享外观在全局环境库编辑。创建场景独立副本后可在此修改。",
                _ => "当前场景保留已有环境配置。旧天体字段仍按各自的继承方式生效。",
            }.into(),
        )
    });
    let values_text = values_changed.then(|| current.map_or_else(String::new, |values| {
        let skybox = if environment.is_some_and(|environment| environment.sky_mode == SceneSkyMode::Skybox) {
            format!("\n天空盒 {:.0} cd/m²", values.skybox)
        } else {
            String::new()
        };
        // 共享来源没有可编辑轨道，仍须能核对继承到的整套持久配置。
        let simulation = simulation.map_or_else(String::new, |simulation| {
            let weather = simulation.weather_mode_index.checked_sub(1)
                .and_then(|index| feathrise_atmosphere::WeatherKind::ALL.get(index as usize))
                .map_or(locale.text("label.auto"), |kind| locale.editor_label(kind.display_name()));
            let wind = simulation.wind_grade.map_or_else(
                || locale.text("world.wind.follow").to_owned(),
                |grade| locale.format("world.wind.custom_grade", &[("grade", format!("{grade:.2}"))]),
            );
            let wind = locale.format("world.wind.summary", &[("wind", wind)]);
            format!("\n方案起始时间 {} · {}月{}日\n时间暂停 {} · 天气 {weather} · 过渡 {:.0}%\n{wind}",
                crate::world_environment_controls::format_hour(simulation.hour), simulation.month, simulation.day,
                if simulation.paused { "开" } else { "关" }, simulation.weather_transition * 100.0)
        });
        format!("昼夜与天气计算值\n补光 {:.0} · 反射 {:.0} cd/m²{skybox}\n环境昼夜系数 {:.0}%（不含天气）{simulation}",
            values.diffuse, values.specular, values.day_night_factor * 100.0)
    })); // 日间基础值保留在原四个字段，避免在摘要重复；计算值不声明资源已采用。

    let current_status = environment.and_then(|environment| {
        let path = environment
            .skybox_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty());
        ibl_status.filter(|status| {
            status.revision == revision && status.asset_path.as_deref() == path
        })
    }); // 路径与作者修订同时匹配，旧Ready/Failed不能冒充当前请求结果。
    let scene_feedback = feedback_changed.then(|| {
        let Some(environment) = environment else {
            return String::new();
        };
        let save = if session.saving {
            "正在保存场景参数"
        } else if dirty {
            "场景环境未保存 · 使用顶部保存"
        } else {
            "场景环境无未保存修改"
        };
        let phase = if let Some(status) = current_status {
            format!(
                "环境IBL  {}\n{}",
                status.phase.display_name(),
                status.detail
            )
        } else if environment
            .skybox_path
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
        {
            "环境IBL  未设置天空资源".into()
        } else {
            "环境IBL  等待当前请求状态".into()
        };
        format!("{save}\n{phase}")
    });
    let global_feedback = global_changed.then(|| {
        let save = if global_saving {
            "正在保存全局环境库"
        } else if global.dirty {
            "全局环境库未保存 · 使用顶部保存"
        } else {
            "全局环境库无未保存修改"
        };
        let source = global.load_error.as_deref().unwrap_or_else(|| {
            locale.text(if global.initialized { "environment.global.synced" } else { "environment.global.pending" })
        });
        // 文件名和具体加载错误是数据载荷，只翻译外层状态与说明。
        locale.format("environment.global.source", &[
            ("path", "assets/config/world_environment.world_environment.json".into()),
            ("save", locale.editor_label(save).to_owned()),
            ("source", source.to_owned()),
        ])
    });

    for (marker, mut text, mut node, mut color) in &mut texts {
        let value = match marker.0 {
            EnvironmentTextField::SceneContext => scene_text.as_ref().map(|value| &value.0),
            EnvironmentTextField::SceneSource => scene_text.as_ref().map(|value| &value.1),
            EnvironmentTextField::SceneHint => scene_text.as_ref().map(|value| &value.2),
            EnvironmentTextField::CurrentValues => values_text.as_ref(),
            EnvironmentTextField::SceneFeedback => scene_feedback.as_ref(),
            EnvironmentTextField::GlobalFeedback => global_feedback.as_ref(),
        };
        let Some(value) = value else { continue };
        if text.as_str() != value {
            **text = value.clone();
        }
        let display = if value.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != display {
            node.display = display;
        }
        let desired = match marker.0 {
            EnvironmentTextField::SceneContext => colors::TEXT_VALUE,
            EnvironmentTextField::SceneFeedback
                if current_status
                    .is_some_and(|status| status.phase == AuthoredSkyboxPhase::Failed) =>
            {
                colors::DANGER_TEXT
            }
            EnvironmentTextField::GlobalFeedback if global.load_error.is_some() => {
                colors::DANGER_TEXT
            }
            _ => colors::TEXT_HINT,
        };
        if color.0 != desired {
            color.0 = desired;
        }
    }
    if scene_changed {
        old.scene_id = editor.selected_scene_id.clone();
        old.draft_scene_id = draft_scene_id.cloned();
        old.scene_name = scene_name.cloned();
        old.runtime_scene = runtime_scene.cloned();
        old.environment = environment.cloned();
        old.environment_source = source.cloned();
        old.library_listing_revision = global.library_listing_revision;
        old.loading = editor.scene_transition_in_progress;
    }
    if values_changed {
        old.current_values = current;
        old.simulation = simulation;
    }
    if feedback_changed {
        old.environment_revision = revision;
        old.environment_dirty = dirty;
        old.saving = session.saving;
        old.ibl = ibl_status.cloned();
    }
    if global_changed {
        old.global_initialized = global.initialized;
        old.global_dirty = global.dirty;
        old.global_saving = global_saving;
        old.global_error = global.load_error.clone();
    }
}
