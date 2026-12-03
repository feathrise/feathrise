//! 地表预设的只读基础色平铺示意。使用作者源图的共享句柄和一个 UI 材质。

use std::path::Path;

use bevy::{
    asset::{AssetEvent, AssetPath, LoadState, embedded_asset, embedded_path},
    prelude::*,
    render::render_resource::{AsBindGroup, ShaderType},
    shader::ShaderRef,
    ui::UiSystems,
    ui_render::prelude::{MaterialNode, UiMaterial, UiMaterialPlugin},
};
use feathrise_editor_ui::{NumericInputScrubConfig, NumericInputValue, colors, image_preview::sample_compatible};

use super::{
    components::{SurfaceButtonKind, SurfaceNumericInput},
    fields::TileSensitivityText,
    helpers::safe_asset_path,
    types::{SurfacePresetAction, SurfacePresetEditorState, SurfacePresetField, SurfaceTab},
    widgets::{action_button, row, text_font},
};

const PREVIEW_METERS: f32 = 8.0;

/// 预设工作台右栏的验收定位点。换页和关闭随原文档树一起销毁。
#[derive(Component)]
pub struct SurfaceTexturePreview;

#[derive(Component)]
struct PreviewCanvas {
    tab_id: u64,
    revision: Option<u64>,
    source: Option<String>,
    requested_image: Option<Handle<Image>>,
    grid: bool,
    tile_meters: f32,
    tint: LinearRgba,
}

#[derive(Component, Default)]
struct PreviewCaption(Option<(f32, &'static str)>);

#[derive(ShaderType, Copy, Clone, Debug, PartialEq)]
struct PreviewUniform {
    tint: LinearRgba,
    repeats: f32,
    grid: u32,
}

#[derive(Asset, TypePath, AsBindGroup, Clone, Debug, PartialEq)]
struct SurfacePreviewMaterial {
    #[uniform(0)]
    options: PreviewUniform,
    #[texture(1)]
    #[sampler(2)]
    image: Option<Handle<Image>>,
}

impl UiMaterial for SurfacePreviewMaterial {
    fn fragment_shader() -> ShaderRef {
        AssetPath::from(embedded_path!("surface_texture_preview.wesl"))
            .with_source("embedded")
            .into()
    }
}

pub(crate) fn register(app: &mut App) {
    // 真实编辑器已安装资产与渲染，纯 ECS 夹具可仅核对参数和布局。
    if app.world().contains_resource::<AssetServer>() {
        embedded_asset!(app, "surface_texture_preview.wesl");
        app.add_plugins(UiMaterialPlugin::<SurfacePreviewMaterial>::default());
    }
    app.add_systems(PostUpdate, sync_preview.before(UiSystems::Content));
}

pub(crate) fn spawn(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, tab: &SurfaceTab) {
    parent
        .spawn((
            SurfaceTexturePreview,
            Node {
                flex_basis: Val::Px(270.0),
                flex_grow: 1.0,
                min_width: Val::Px(0.0),
                max_width: Val::Percent(100.0),
                align_self: AlignSelf::FlexStart,
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(7.0),
                ..default()
            },
        ))
        .with_children(|panel| {
            row(panel, |header| {
                header.spawn((
                    Text::new("平铺示意"),
                    text_font(font, 13.0),
                    TextColor(colors::TEXT_PRIMARY),
                    Node {
                        flex_grow: 1.0,
                        ..default()
                    },
                ));
                action_button(
                    header,
                    font,
                    "平铺边界",
                    SurfacePresetAction::TogglePreviewGrid,
                    SurfaceButtonKind::Ordinary,
                    tab.preview_grid_visible,
                );
            });
            panel.spawn((
                PreviewCanvas {
                    tab_id: tab.id,
                    revision: None,
                    source: None,
                    requested_image: None,
                    grid: tab.preview_grid_visible,
                    tile_meters: tab.draft.descriptor.tile_meters,
                    tint: LinearRgba::WHITE,
                },
                MaterialNode::<SurfacePreviewMaterial>::default(),
                Node {
                    width: Val::Percent(100.0),
                    aspect_ratio: Some(1.0),
                    ..default()
                },
                BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL),
                Pickable::IGNORE,
            ));
            spawn_ruler(panel, font);
            panel.spawn((
                PreviewCaption::default(),
                Text::new("8 m × 8 m"),
                text_font(font, 11.0),
                TextColor(colors::TEXT_MUTED),
                TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
                Node {
                    min_width: Val::Px(0.0),
                    ..default()
                },
            ));
        });
}

fn spawn_ruler(panel: &mut ChildSpawnerCommands, font: &Handle<Font>) {
    // 两端半格、中间整格，让刻线对齐实际米数，文字宽度不会改变刻线位置。
    panel.spawn((Node { width: Val::Percent(100.0), min_width: Val::Px(0.0), ..default() },
        Pickable::IGNORE))
        .with_children(|ruler| {
            for (label, percent, align_items) in [
                ("0", 12.5, AlignItems::FlexStart),
                ("2", 25.0, AlignItems::Center),
                ("4", 25.0, AlignItems::Center),
                ("6", 25.0, AlignItems::Center),
                ("8 m", 12.5, AlignItems::FlexEnd),
            ] {
                ruler.spawn((Node {
                    width: Val::Percent(percent),
                    min_width: Val::Px(0.0),
                    flex_direction: FlexDirection::Column,
                    align_items,
                    row_gap: Val::Px(1.0),
                    ..default()
                }, Pickable::IGNORE))
                    .with_children(|mark| {
                        mark.spawn((Node { width: Val::Px(1.0), height: Val::Px(4.0), ..default() },
                            BackgroundColor(colors::TEXT_MUTED), Pickable::IGNORE));
                        mark.spawn((Text::new(label), text_font(font, 11.0), TextColor(colors::TEXT_MUTED),
                            TextLayout::no_wrap(), Pickable::IGNORE));
                    });
            }
        });
}

fn sync_preview(
    state: Res<SurfacePresetEditorState>,
    asset_server: Option<Res<AssetServer>>,
    images: Option<Res<Assets<Image>>>,
    materials: Option<ResMut<Assets<SurfacePreviewMaterial>>>,
    mut image_events: Option<MessageReader<AssetEvent<Image>>>,
    inputs: Query<(&SurfaceNumericInput, &NumericInputValue, Ref<NumericInputScrubConfig>)>,
    mut canvases: Query<(
        &mut PreviewCanvas,
        &mut MaterialNode<SurfacePreviewMaterial>,
    )>,
    mut captions: Query<(&mut PreviewCaption, &mut Text)>,
    mut sensitivity: Query<&mut Text, (With<TileSensitivityText>, Without<PreviewCaption>)>,
) {
    // 中央工作区只挂载活动标签的正文；画布身份即预设身份，避免复制宿主的选择状态。
    let Ok((mut canvas, mut node)) = canvases.single_mut() else {
        return;
    };
    if canvas.revision != Some(state.ui_revision) {
        let Some(tab) = state.tabs.iter().find(|tab| tab.id == canvas.tab_id) else {
            return;
        };
        let descriptor = &tab.draft.descriptor;
        if canvas.source != descriptor.base_color_texture_path {
            // PathBuf 转换保留路径中的 #，正式工程 AssetReader 负责异步核对真实目录边界。
            canvas.requested_image = descriptor
                .base_color_texture_path
                .as_deref()
                .and_then(|path| safe_asset_path(Path::new(""), path).ok())
                .and_then(|path| asset_server.as_ref().map(|server| server.load(path)));
            canvas
                .source
                .clone_from(&descriptor.base_color_texture_path);
        }
        let [r, g, b, a] = descriptor.base_color_srgba;
        canvas.tint = Color::srgba(r, g, b, a).to_linear();
        canvas.tile_meters = descriptor.tile_meters;
        canvas.grid = tab.preview_grid_visible;
        canvas.revision = Some(state.ui_revision);
    }

    let tile_input = inputs
        .iter()
        .find(|(field, _, _)| field.0 == canvas.tab_id && field.1 == SurfacePresetField::TileMeters);
    if let Some((_, _, config)) = &tile_input
        && config.is_changed()
        && let Ok(mut label) = sensitivity.single_mut()
    {
        // 右拖、取消与工程设置恢复都修改公共配置，显示值直接跟随该字段。
        label.0 = format!("灵敏度 {:.2}×", config.sensitivity);
    }
    let tile_meters = tile_input
        .and_then(|(_, value, _)| value.0.as_f32())
        .filter(|meters| meters.is_finite() && *meters > 0.0)
        .unwrap_or(canvas.tile_meters);
    // 与地表运行时一致地防止 UV 除零，8 米区域的示意次数跟随滑块候选而非保存回执。
    let repeats = PREVIEW_METERS / tile_meters.max(0.01);
    let (image, phase) = match (&canvas.requested_image, asset_server.as_deref()) {
        (Some(handle), Some(server)) => match server.load_state(handle.id()) {
            LoadState::Loaded
                if images
                    .as_ref()
                    .and_then(|images| images.get(handle))
                    .is_some_and(sample_compatible) =>
            {
                (Some(handle), "基础色纹理")
            }
            LoadState::Loaded | LoadState::Failed(_) => (None, "基础色纹理无法预览"),
            _ => (None, "正在加载基础色纹理"),
        },
        _ if canvas.source.is_none() => (None, "未设置基础色纹理"),
        _ => (None, "基础色纹理无法预览"),
    };
    // 同路径热更新可用同一资产句柄替换 GPU 纹理视图，材质需要重新绑定当前源图。
    let source_modified = if let (Some(image), Some(events)) = (image, &mut image_events) {
        let modified = events.read().any(|event| event.is_modified(image.id()));
        events.clear();
        modified
    } else {
        false
    };
    if let Some(mut materials) = materials {
        let next = SurfacePreviewMaterial {
            options: PreviewUniform {
                tint: canvas.tint,
                repeats,
                grid: u32::from(canvas.grid),
            },
            image: image.cloned(),
        };
        if source_modified || materials.get(&node.0) != Some(&next) {
            if let Some(mut current) = materials.get_mut(&node.0) {
                *current = next;
            } else {
                node.0 = materials.add(next);
            }
        }
    }
    if let Ok((mut caption, mut text)) = captions.single_mut()
        && caption.0 != Some((repeats, phase))
    {
        caption.0 = Some((repeats, phase));
        let count = if repeats < 0.01 {
            "不到 0.01".into()
        } else {
            format!("{repeats:.2}")
        };
        text.0 = format!("8 m × 8 m · 每边 {count} 次\n{phase}");
    }
}
