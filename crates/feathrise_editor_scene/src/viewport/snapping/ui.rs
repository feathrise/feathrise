//! 场景同排工具条的吸附偏好；复用输入所有权、主题和现有设置自动保存链。
use feathrise_editor_ui::UiInteraction;
use feathrise_editor_ui::InteractionButton;
use feathrise_editor_ui::EditorButtonClick;
use super::components::{SnapAction, SnapButton, SnapLabel};
use crate::{
    resources::SceneEditorNumericScrubMouseGuard,
    ui::{scene::FONT_PATH, theme as colors},
    viewport::{components::ViewportHost, context::Views, navigation::NavigationGate},
};
use bevy::{prelude::*, text::FontSourceTemplate};
use feathrise_editor_core::EditorSnapMode;

fn button(label: &str, action: SnapAction, host: ViewportHost) -> impl Scene {
    bsn! {
        InteractionButton SnapButton(action)
        ~{host}
        Node { height: px(26), padding: UiRect::horizontal(px(8)), flex_shrink: 0.0, align_items: AlignItems::Center, justify_content: JustifyContent::Center, border: UiRect::bottom(px(2)) }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            SnapLabel(action) ~{host} Text(label)
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(11) }
            TextColor(colors::TEXT_PRIMARY) TextLayout::no_wrap()
        ]
    }
}

pub(crate) fn toolbar(host: ViewportHost) -> impl Scene {
    bsn! {
        Node { height: px(26), column_gap: px(2), align_items: AlignItems::Center, flex_shrink: 0.0 }
        Children [@button("网格", SnapAction::Grid, host)-- @button("吸附", SnapAction::Enabled, host)-- @button("网格点", SnapAction::Mode, host)-- @button("1米", SnapAction::Step, host)]
    }
}

pub(crate) fn handle_buttons(
    mut views: Views,
    guard: Option<Res<SceneEditorNumericScrubMouseGuard>>,
    gate: NavigationGate,
    buttons: Query<(&SnapButton, &ViewportHost, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut keyboard: ResMut<ButtonInput<KeyCode>>,
) {
    let Some((action, host)) = buttons.iter().find_map(|(action, host, interaction)| {
        (interaction.is_clicked() && views.available(*host) && !gate.blocked() && !views.rigging_owns_mouse()
            && guard.as_ref().is_none_or(|guard| !guard.blocked())).then_some((action.0, *host))
    }) else {
        return;
    };
    let mut snap = views.snapping(host);
    match action {
        SnapAction::Grid => snap.show_grid = !snap.show_grid,
        SnapAction::Enabled => snap.enabled = !snap.enabled,
        SnapAction::Mode => {
            snap.mode = match snap.mode {
                EditorSnapMode::WorldGrid => EditorSnapMode::Relative,
                EditorSnapMode::Relative => EditorSnapMode::WorldGrid,
            }
        }
        SnapAction::Step => {
            const STEPS: [f32; 10] = [0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0];
            snap.translation_meters = STEPS
                .into_iter()
                .find(|step| *step > snap.translation_meters + 0.00001)
                .unwrap_or(STEPS[0]);
        }
    }
    views.set_snapping(host, snap);
    views.editor.status = format!(
        "{} · {:.3}米 · {}；Ctrl临时反转，精确步长在设置中调整",
        snap.mode.label(),
        snap.translation_meters,
        if snap.enabled {
            "吸附常开"
        } else {
            "吸附关闭"
        }
    );
    views.editor.suppress_world_pick_this_frame = true; // 工具条点击不能同帧触发摆放、拾取或笔刷。
    if host == ViewportHost::Asset && let Some(navigation) = views.navigation.as_mut() {
        navigation.mouse_captured = true;
    }
    keyboard.clear();
}

pub(crate) fn sync_buttons(
    mut commands: Commands,
    views: Views,
    locale: Option<Res<feathrise_editor_ui::localization::EditorLocale>>,
    mut labels: Query<(&SnapLabel, &ViewportHost, &mut Text, &mut TextColor)>,
    mut buttons: Query<(
        Entity,
        &SnapButton,
        &ViewportHost,
        &UiInteraction,
        Has<bevy::ui::InteractionDisabled>,
        &mut BackgroundColor,
        &mut BorderColor,
    )>,
) {
    let locale = locale.as_deref().copied().unwrap_or_default();
    for (label, host, mut text, mut color) in &mut labels {
        let snap = views.snapping(*host);
        let enabled = views.available(*host);
        color.set_if_neq(TextColor(if enabled { colors::TEXT_PRIMARY } else { colors::TEXT_MUTED }));
        let wanted = match label.0 {
            SnapAction::Grid => locale.text("label.grid").into(),
            SnapAction::Enabled => if snap.enabled {
                locale.text("viewport.snap.on")
            } else {
                locale.text("viewport.snap.off")
            }
            .into(),
            SnapAction::Mode => locale.editor_label(snap.mode.label()).into(),
            SnapAction::Step => locale.format("viewport.snap.step", &[("meters", snap.translation_meters.to_string())]),
        };
        if text.as_str() != wanted {
            **text = wanted;
        }
    }
    for (entity, action, host, interaction, disabled, mut background, mut border) in &mut buttons {
        let snap = views.snapping(*host);
        let enabled = views.available(*host);
        if enabled == disabled {
            if enabled { commands.entity(entity).remove::<bevy::ui::InteractionDisabled>(); }
            else { commands.entity(entity).insert(bevy::ui::InteractionDisabled); }
        }
        let selected = match action.0 {
            SnapAction::Grid => snap.show_grid,
            SnapAction::Enabled => snap.enabled,
            _ => false,
        };
        let color = if !enabled { colors::SLOT_BG_DISABLED } else { match (interaction, selected) {
            (UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED,
            (UiInteraction::Hovered, _) => colors::BUTTON_DEV_SMALL_HOVERED,
            (_, true) => colors::SELECT_BG,
            _ => colors::BUTTON_DEV_SMALL_NORMAL,
        }};
        background.set_if_neq(BackgroundColor(color));
        border.set_if_neq(BorderColor::all(if selected {
            colors::COPPER_BORDER
        } else {
            colors::COPPER_BORDER_WEAK
        }));
    }
}
