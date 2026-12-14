//! 水色和网格表面共用的 sRGB 取色器。正文只负责颜色回显和轨道，数值格式与提交由各自草稿处理。
use bevy::{
    ecs::system::SystemParam, prelude::*, ui::FocusPolicy,
    ui_widgets::{Slider, SliderPrecision, SliderStep, SliderThumb, SliderValue, TrackClick},
};
use feathrise_editor_ui::{EditorLiteralColor, InteractionButton, SliderVisual, spawn_slider_with_visual};
use super::theme as colors;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Picker {
    Water(u64),
    Surface,
}

#[derive(Component, Clone, Copy)]
#[require(Slider { track_click: TrackClick::Snap, ..default() }, SliderStep(0.01), SliderPrecision(3))]
pub(crate) struct ColorSlider {
    pub target: Picker,
    pub channel: usize,
}

#[derive(Component)]
#[require(SliderThumb)]
struct ColorThumb(ColorSlider);
#[derive(Component)]
struct PickerBody(Picker);
#[derive(Component)]
struct ColorChip(Picker);
#[derive(Component)]
struct HexValue(Picker);

fn text_font(font: &Handle<Font>) -> TextFont {
    TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() }
}

impl Picker {
    pub(crate) fn button(self, parent: &mut ChildSpawnerCommands, font: &Handle<Font>, rgb: Srgba,
        action: impl Bundle, label: Option<&'static str>) {
        parent.spawn((
            InteractionButton, action, FocusPolicy::Block,
            Node { height: px(25), align_items: AlignItems::Center, justify_content: JustifyContent::Center,
                padding: UiRect::horizontal(px(6)), column_gap: px(6), border: UiRect::all(px(1)),
                flex_grow: if label.is_some() { 1. } else { 0. }, ..default() },
            BackgroundColor(colors::INPUT_BG), BorderColor::all(colors::COPPER_BORDER_WEAK),
        )).with_children(|button| {
            button.spawn((ColorChip(self), EditorLiteralColor, Pickable::IGNORE,
                Node { width: px(26), height: px(15), border: UiRect::all(px(1)), ..default() },
                BackgroundColor(rgb.into()), BorderColor::all(colors::COPPER_BORDER)));
            button.spawn((HexValue(self), Text::new(rgb.to_hex()), text_font(font),
                TextColor(colors::TEXT_VALUE), Pickable::IGNORE));
            if let Some(label) = label {
                button.spawn((feathrise_editor_ui::localization::editor_label(label), text_font(font),
                    TextColor(colors::TEXT_PRIMARY), Pickable::IGNORE));
            }
        });
    }

    pub(crate) fn slider(self, parent: &mut ChildSpawnerCommands, font: &Handle<Font>, channel: usize, value: f32) {
        let style = SliderVisual { track_width: 145., track_height: 8., thumb_width: 10., thumb_height: 16., ..default() };
        let slider = ColorSlider { target: self, channel };
        spawn_slider_with_visual(parent, slider, ColorThumb(slider), font.clone(),
            (style.track_width - style.thumb_width) * value, &[], style);
    }

    /// 水色横排并自适应换行。右栏每个通道独占一行，轨道和字节输入框分别对齐。
    pub(crate) fn channels(self, parent: &mut ChildSpawnerCommands, font: &Handle<Font>, rgb: Srgba,
        open: bool, mut suffix: impl FnMut(&mut ChildSpawnerCommands, usize)) {
        parent.spawn((PickerBody(self), Node {
            display: if open { Display::Flex } else { Display::None },
            width: percent(100), flex_wrap: FlexWrap::Wrap, column_gap: px(14), row_gap: px(3),
            padding: UiRect::vertical(px(3)), ..default()
        })).with_children(|picker| {
            for (channel, label) in ["R", "G", "B"].into_iter().enumerate() {
                let basis = if self == Picker::Surface { percent(100) } else { px(164) };
                picker.spawn(Node { align_items: AlignItems::Center, column_gap: px(5), min_height: px(24), flex_basis: basis,
                    flex_grow: 1., min_width: px(0), max_width: percent(100), ..default() })
                    .with_children(|pair| {
                        pair.spawn((Text::new(label), text_font(font), TextColor(colors::TEXT_MUTED),
                            Node { width: px(10), ..default() }));
                        pair.spawn(Node { flex_basis: px(145), flex_grow: 1., min_width: px(0),
                            align_items: AlignItems::Center, ..default() }).with_children(|bar| {
                            self.slider(bar, font, channel, rgb.to_f32_array()[channel]);
                        });
                        suffix(pair, channel);
                    });
            }
        });
    }
}

#[derive(SystemParam)]
pub(crate) struct PickerUi<'w, 's> {
    commands: Commands<'w, 's>,
    chips: Query<'w, 's, (&'static ColorChip, &'static mut BackgroundColor)>,
    values: Query<'w, 's, (&'static HexValue, &'static mut Text)>,
    bodies: Query<'w, 's, (&'static PickerBody, &'static mut Node), (Without<ColorThumb>, Without<ColorSlider>)>,
    tracks: Query<'w, 's, (Entity, &'static ColorSlider, &'static SliderValue, &'static mut Node), Without<ColorThumb>>,
    thumbs: Query<'w, 's, (&'static ColorThumb, &'static mut Node, &'static mut UiTransform)>,
}

impl PickerUi<'_, '_> {
    /// 仅在颜色或开合状态变化时同步。每个 RGB 轨道展示固定另外两个分量时能选到的实际颜色。
    pub(crate) fn sync(&mut self, target: Picker, rgba: [f32; 4], open: bool) -> bool {
        // 正文尚未挂载时不消费颜色变更，下一帧继续同步。
        let Some((_, mut background)) = self.chips.iter_mut().find(|(chip, _)| chip.0 == target) else {
            return false;
        };
        let rgb = Srgba::rgb(rgba[0], rgba[1], rgba[2]);
        background.0 = rgb.into();
        for (key, mut value) in &mut self.values {
            if key.0 == target { **value = rgb.to_hex(); }
        }
        for (body, mut node) in &mut self.bodies {
            if body.0 == target { node.display = if open { Display::Flex } else { Display::None }; }
        }
        for (entity, track, value, mut node) in &mut self.tracks {
            if track.target != target { continue; }
            node.width = percent(100);
            let next = rgba[track.channel];
            if value.0 != next { self.commands.entity(entity).insert(SliderValue(next)); }
            if track.channel < 3 {
                let stops = [0., 1.].into_iter().map(|end| {
                    let mut c = rgba;
                    c[track.channel] = end;
                    Color::srgb(c[0], c[1], c[2]).into()
                }).collect();
                self.commands.entity(entity).insert((EditorLiteralColor, BackgroundGradient::from(LinearGradient::to_right(stops))));
            }
        }
        for (thumb, mut node, mut transform) in &mut self.thumbs {
            if thumb.0.target != target { continue; }
            // 按轨道和手柄各自宽度定位，拖动侧栏宽度后两端仍然对齐。
            let fraction = 100. * rgba[thumb.0.channel];
            node.left = percent(fraction);
            transform.translation.x = percent(-fraction);
        }
        true
    }
}
