//! 环境方案起始时间、月份、天气和背景风控件生成。

use bevy::prelude::*;
use bevy::ui::RelativeCursorPosition;
use feathrise_atmosphere::WorldClock;
use feathrise_editor_core::EditorSettings;
use crate::ui::theme as colors;
use feathrise_editor_ui::{
    NumericInputDisabled, NumericScrubFieldOptions, NumericScrubFieldStyle, NumericValue, SliderTick, SliderVisual,
    TextButtonStyle, menu_button_style, spawn_custom_text_button_with_text_marker,
    spawn_localized_numeric_scrub_field, spawn_slider_with_visual,
};
use feathrise_editor_ui::localization::{LocalizedText, editor_label};

use super::components::*;
use super::helpers::{
    DEFAULT_WEATHER_WIND_GRADE, WORLD_SLIDER_THUMB_WIDTH, WORLD_SLIDER_TRACK_WIDTH,
    WORLD_SLIDER_TRAVEL, format_hour, hour_thumb_left, month_thumb_left, weather_mode_thumb_left,
    weather_preview_thumb_left, wind_grade_input_spec, wind_grade_scrub,
};
use crate::ui::scene::FONT_PATH;

const TIME_TICKS: [SliderTick; 5] = [
    SliderTick {
        px: 0.0,
        label: "0",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 0.25,
        label: "6",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 0.5,
        label: "12",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 0.75,
        label: "18",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL,
        label: "24",
    },
];

const MONTH_TICKS: [SliderTick; 12] = [
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 0.0 / 11.0,
        label: "1",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 1.0 / 11.0,
        label: "2",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 2.0 / 11.0,
        label: "3",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 3.0 / 11.0,
        label: "4",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 4.0 / 11.0,
        label: "5",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 5.0 / 11.0,
        label: "6",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 6.0 / 11.0,
        label: "7",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 7.0 / 11.0,
        label: "8",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 8.0 / 11.0,
        label: "9",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 9.0 / 11.0,
        label: "10",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 10.0 / 11.0,
        label: "11",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL,
        label: "12",
    },
];

const WEATHER_MODE_TICKS: [SliderTick; 6] = [
    SliderTick {
        px: 0.0,
        label: "自动",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 0.2,
        label: "晴",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 0.4,
        label: "阴",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 0.6,
        label: "小雨",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 0.8,
        label: "大雨",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL,
        label: "薄雾",
    },
];

const WEATHER_PREVIEW_TICKS: [SliderTick; 5] = [
    SliderTick {
        px: 0.0,
        label: "0",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 0.25,
        label: "25",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 0.5,
        label: "50",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL * 0.75,
        label: "75",
    },
    SliderTick {
        px: WORLD_SLIDER_TRAVEL,
        label: "100",
    },
];

fn slider_visual() -> SliderVisual {
    SliderVisual {
        track_width: WORLD_SLIDER_TRACK_WIDTH,
        thumb_width: WORLD_SLIDER_THUMB_WIDTH,
        tick_width: 20.0,
        tick_font_size: 8.0,
        ..default()
    }
}

/// 暂停填满整行，天气动作沿用公共按钮外壳，统一提交方案配置。
fn world_button_style(full_width: bool) -> TextButtonStyle {
    let mut style = menu_button_style(126.0, 26.0, 10.5);
    style.node.width = if full_width { percent(100) } else { Val::Auto };
    style.node.min_width = px(0);
    style.node.flex_shrink = 0.0;
    style.node.flex_grow = if full_width { 0.0 } else { 1.0 };
    style.node.flex_basis = if full_width { Val::Auto } else { px(0) };
    style.node.border_radius = BorderRadius::all(px(3));
    style
}

fn spawn_value_row<M: Component>(
    parent: &mut ChildSpawnerCommands,
    marker: M,
    font: Handle<Font>,
    title: &'static str,
    value: String,
) -> Entity {
    parent
        .spawn(Node {
            width: percent(100),
            min_width: px(0),
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            column_gap: px(4),
            margin: UiRect::bottom(px(3)),
            ..default()
        })
        .with_children(|row| {
            row.spawn((
                editor_label(title),
                TextFont {
                    font: font.clone().into(),
                    font_size: feathrise_editor_ui::metrics::FONT_CONTROL.into(),
                    ..default()
                },
                TextColor(colors::TEXT_MUTED),
                Node {
                    flex_shrink: 0.0,
                    ..default()
                },
            ));
            row.spawn((
                marker,
                Text::new(value),
                TextFont {
                    font: font.into(),
                    font_size: feathrise_editor_ui::metrics::FONT_CONTROL.into(),
                    ..default()
                },
                TextColor(colors::TEXT_VALUE),
                TextLayout {
                    linebreak: bevy::text::LineBreak::WordOrCharacter,
                    ..default()
                },
                Node {
                    min_width: px(0),
                    max_width: percent(72),
                    flex_grow: 1.0,
                    ..default()
                },
            ));
        }).id()
}

fn spawn_slider_block<Label: Component, Track: Component, Thumb: Component>(
    parent: &mut ChildSpawnerCommands,
    label_marker: Label,
    track_marker: Track,
    thumb_marker: Thumb,
    font: Handle<Font>,
    title: &'static str,
    value: String,
    thumb_left: f32,
    ticks: &[SliderTick],
) {
    parent
        .spawn(Node {
            width: percent(100),
            min_width: px(0),
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            margin: UiRect::bottom(px(19)),
            ..default()
        })
        .with_children(|block| {
            spawn_value_row(block, label_marker, font.clone(), title, value);
            spawn_slider_with_visual(
                block,
                track_marker,
                thumb_marker,
                font,
                thumb_left,
                ticks,
                slider_visual(),
            );
        });
}

/// 环境页固定槽位出现时一次生成完整方案模拟参数组。
pub(crate) fn setup_world_environment_controls(
    mut commands: Commands,
    slots: Query<Entity, Added<WorldEnvironmentControlsSlot>>,
    wind_slots: Query<Entity, Added<BackgroundWindSlot>>,
    asset_server: Res<AssetServer>,
    clock: Res<WorldClock>,
    settings: Res<EditorSettings>,
) {
    for slot in &slots {
        let font: Handle<Font> = feathrise_editor_core::editor_font(&asset_server, FONT_PATH);
        commands.entity(slot).with_children(|parent| {
            let pause_label = if settings.environment.world_time_paused {
                "时间暂停：开"
            } else {
                "时间暂停：关"
            };
            spawn_custom_text_button_with_text_marker(
                parent,
                WorldTimePauseToggle,
                WorldTimePauseLabel,
                font.clone(),
                pause_label,
                world_button_style(true),
            );
            spawn_slider_block(
                parent,
                WorldTimeSliderLabel,
                WorldTimeSlider,
                WorldTimeSliderThumb,
                font.clone(),
                "起始时间",
                format_hour(clock.hour_for_display()),
                hour_thumb_left(clock.hour_for_display()),
                &TIME_TICKS,
            );
            spawn_slider_block(
                parent,
                WorldMonthSliderLabel,
                WorldMonthSlider,
                WorldMonthSliderThumb,
                font.clone(),
                "起始月份",
                format!(
                    "{}月{}日 · {}",
                    clock.month(),
                    clock.day(),
                    clock.season_name()
                ),
                month_thumb_left(clock.month()),
                &MONTH_TICKS,
            );
            spawn_value_row(
                parent,
                WeatherRegionLabel,
                font.clone(),
                "方案天气",
                "方案天气 · 同步中".to_owned(),
            );
            spawn_slider_block(
                parent,
                WeatherModeSliderLabel,
                WeatherModeSlider,
                WeatherModeSliderThumb,
                font.clone(),
                "天气模式",
                "自动".to_owned(),
                weather_mode_thumb_left(0),
                &WEATHER_MODE_TICKS,
            );
            spawn_slider_block(
                parent,
                WeatherPreviewSliderLabel,
                WeatherPreviewSlider,
                WeatherPreviewSliderThumb,
                font.clone(),
                "过渡进度",
                "同步中".to_owned(),
                weather_preview_thumb_left(1.0),
                &WEATHER_PREVIEW_TICKS,
            );
            parent
                .spawn(Node {
                    width: percent(100),
                    min_width: px(0),
                    flex_shrink: 0.0,
                    justify_content: JustifyContent::Center,
                    column_gap: px(4),
                    margin: UiRect::bottom(px(4)),
                    ..default()
                })
                .with_children(|row| {
                    spawn_custom_text_button_with_text_marker(
                        row,
                        WeatherApplyImmediateButton,
                        LocalizedText::label("立即应用"),
                        font.clone(),
                        "立即应用",
                        world_button_style(false),
                    );
                });
        });
    }
    for slot in &wind_slots {
        let font = feathrise_editor_core::editor_font(&asset_server, FONT_PATH);
        commands.entity(slot).with_children(|parent| spawn_background_wind_controls(parent, font));
    }
}

fn spawn_background_wind_controls(parent: &mut ChildSpawnerCommands, font: Handle<Font>) {
    const ROW_HEIGHT: f32 = 24.0;
    // 两种模式使用同一行位置。随天气时显示实际风级，自定义时才开放同单位精确编辑。
    parent.spawn(Node {
        width: percent(100), min_width: px(0), column_gap: px(4.0),
        margin: UiRect::bottom(px(4.0)), ..default()
    }).with_children(|row| {
        for (mode, label) in [(BackgroundWindMode::Weather, "随天气"), (BackgroundWindMode::Custom, "自定义")] {
            spawn_custom_text_button_with_text_marker(
                row, mode, LocalizedText::label(label), font.clone(), label, world_button_style(false),
            );
        }
    });
    let weather = spawn_value_row(
        parent, BackgroundWeatherWindLabel, font.clone(), "背景风级", "—".to_owned(),
    );
    parent.commands().entity(weather).insert(BackgroundWeatherWindRow).entry::<Node>().and_modify(|mut node| {
        node.height = px(ROW_HEIGHT);
        node.margin = UiRect::ZERO;
    });
    let custom = spawn_localized_numeric_scrub_field(
        parent, BackgroundWindGradeInput, font,
        NumericScrubFieldOptions::new(
            "背景风级", "", NumericValue::F32(DEFAULT_WEATHER_WIND_GRADE),
            wind_grade_input_spec(), wind_grade_scrub(1.0),
        ).with_style(NumericScrubFieldStyle { height: ROW_HEIGHT, ..default() }),
    );
    parent.commands().entity(custom).insert(NumericInputDisabled).entry::<Node>().and_modify(|mut node| {
        node.width = percent(100);
        node.min_width = px(0);
        node.max_width = percent(100);
        node.display = Display::None;
    });
}

type WorldSliderTrackFilter = Or<(
    With<WorldTimeSlider>,
    With<WorldMonthSlider>,
    With<WeatherModeSlider>,
    With<WeatherPreviewSlider>,
)>;

/// 时间和天气轨道与固定刻度只在创建帧同比例转为百分比。
pub(crate) fn setup_world_environment_slider_layout(
    mut commands: Commands,
    tracks: Query<
        (Entity, &Node, &Children, Has<WeatherModeSlider>),
        (Added<RelativeCursorPosition>, WorldSliderTrackFilter),
    >,
    nodes: Query<&Node>,
    tick_children: Query<&Children>,
    tick_texts: Query<&Text>,
) {
    for (entity, node, children, weather) in &tracks {
        let mut fitted = node.clone();
        fitted.width = percent(100);
        fitted.min_width = px(0);
        fitted.max_width = percent(100);
        fitted.flex_shrink = 0.0;
        commands.entity(entity).insert(fitted);
        for child in children.iter() {
            let Ok(node) = nodes.get(child) else { continue };
            let mut fitted = node.clone();
            if let Val::Px(left) = fitted.left {
                fitted.left = percent(left / WORLD_SLIDER_TRACK_WIDTH * 100.0);
            }
            if weather && let Ok(texts) = tick_children.get(child) {
                // 天气刻度要容纳英文词组，保持原滑块轨道、手柄和指针映射。
                let tick_width = 36.0;
                if let Val::Percent(left) = fitted.left {
                    let centered = left * WORLD_SLIDER_TRACK_WIDTH / 100.0 + 10.0 - tick_width / 2.0;
                    fitted.left = percent(centered.clamp(0.0, WORLD_SLIDER_TRACK_WIDTH - tick_width) / WORLD_SLIDER_TRACK_WIDTH * 100.0);
                }
                fitted.width = percent(tick_width / WORLD_SLIDER_TRACK_WIDTH * 100.0);
                for text_entity in texts.iter() {
                    if let Ok(text) = tick_texts.get(text_entity) {
                        commands.entity(text_entity).insert((LocalizedText::label(text.as_str()), TextLayout::no_wrap()));
                    }
                }
            } else if let Val::Px(width) = fitted.width {
                fitted.width = percent(width / WORLD_SLIDER_TRACK_WIDTH * 100.0);
            }
            commands.entity(child).insert(fitted);
        }
    }
}
