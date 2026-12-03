//! 草本逐档工作台。档位、公共图元视口与同尺度覆盖图共同读取当前草稿。

use bevy::{prelude::*, text::LineBreak};
use feathrise_scene_content::{BladePresetLod, VegetationPresetRuntime};

use super::super::super::{
    components::PresetButtonKind,
    types::{BladeLodField, BladeLodPreview, PresetDraft, PresetEditorAction, PresetField},
};
use super::super::widgets::{spawn_button, spawn_field, spawn_group_title, spawn_readonly, spawn_row, spawn_selector_row, text_font};
use super::blade_coverage as coverage;
use crate::ui::{asset_preview::{EmbeddedPrimitivePreviewHost, EmbeddedPreviewIdle, primitive_preview_reference}, theme as colors};

pub(super) fn spawn(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, draft: &PresetDraft) {
    let VegetationPresetRuntime::Blade { lods, .. } = &draft.descriptor.runtime else { return; };
    let Some((index, lod)) = draft.blade_lod() else {
        spawn_readonly(parent, font, "当前预设没有可编辑的草本档位", "");
        return;
    };

    spawn_row(parent, |row| {
        title(row, font, "LOD 层级");
        for (label, action) in [
            ("新增层", PresetEditorAction::AppendBladeLod),
            ("复制当前层", PresetEditorAction::DuplicateBladeLod),
            ("删除当前层", PresetEditorAction::RemoveBladeLod),
        ] {
            spawn_button(row, font, label, action, PresetButtonKind::Ordinary, false);
        }
    });
    spawn_selector_row(parent, font, lods.iter().enumerate().map(|(candidate, lod)| (
        format!("LOD{} · {}\n{}", lod.level, lod.name, coverage::interval(lod)),
        PresetEditorAction::SelectLod(candidate),
        candidate == index,
    )));

    // 两列都按自身内容换行，正文滚动和窄窗上下排布仍由原工作台负责。
    parent.spawn(Node {
        width: Val::Percent(100.0), min_width: Val::Px(0.0), flex_wrap: FlexWrap::Wrap,
        align_items: AlignItems::Start, column_gap: Val::Px(12.0), row_gap: Val::Px(12.0),
        margin: UiRect::top(Val::Px(6.0)), ..default()
    }).with_children(|row| {
        column(row, |preview| spawn_preview(preview, font, draft.blade_preview, lod));
        column(row, |parameters| spawn_parameters(parameters, font, draft, index, lod));
    });
}

fn column(parent: &mut ChildSpawnerCommands, body: impl FnOnce(&mut ChildSpawnerCommands)) {
    parent.spawn((
        Node {
            flex_grow: 1.0, flex_basis: Val::Px(310.0), min_width: Val::Px(0.0),
            max_width: Val::Percent(100.0), flex_direction: FlexDirection::Column,
            padding: UiRect::all(Val::Px(10.0)), border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(4.0)), row_gap: Val::Px(8.0), ..default()
        },
        BackgroundColor(colors::PANEL_BG_SECTION),
        BorderColor::all(colors::COPPER_BORDER_WEAK),
    )).with_children(body);
}

fn title(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, label: &str) {
    parent.spawn((
        Text::new(label), text_font(font, 13.0), TextColor(colors::TEXT_PRIMARY),
        TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
        Node { flex_grow: 1.0, min_width: Val::Px(0.0), ..default() },
    ));
}

fn spawn_preview(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, mode: BladeLodPreview, lod: &BladePresetLod) {
    spawn_row(parent, |row| {
        title(row, font, "草地预览");
        for (view, label) in [(BladeLodPreview::Model, "草簇预览"), (BladeLodPreview::Coverage, "覆盖范围")] {
            spawn_button(row, font, label, PresetEditorAction::SelectBladePreview(view), PresetButtonKind::Ordinary, mode == view);
        }
    });
    match mode {
        BladeLodPreview::Model if primitive_preview_reference(&lod.mesh_path).is_some() => {
            parent.spawn((EmbeddedPrimitivePreviewHost, Node {
                width: Val::Percent(100.0), min_width: Val::Px(0.0), flex_direction: FlexDirection::Column, ..default()
            })).with_child((
                EmbeddedPreviewIdle,
                Text::new("点击「草簇预览」从资产栏取回画布"),
                text_font(font, 11.0), TextColor(colors::TEXT_MUTED),
                TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
                Node { display: Display::None, width: Val::Percent(100.0), ..default() },
            ));
        }
        BladeLodPreview::Model => spawn_readonly(parent, font, "请为当前档位指定 GLB 或 GLTF 图元", ""),
        BladeLodPreview::Coverage => coverage::spawn(parent, font, lod),
    }
    coverage::spawn_profile(parent, font, lod);
}

fn spawn_parameters(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, draft: &PresetDraft, index: usize, lod: &BladePresetLod) {
    use BladeLodField as Field;

    title(parent, font, &format!("LOD{} · 档位参数", lod.level));
    for (group, fields) in [
        ("模型", &[("档位名称", Field::Name), ("Mesh 子资产路径", Field::MeshPath)][..]),
        ("覆盖与淡变", &[("内半径/m", Field::InnerRadius), ("外半径/m", Field::OuterRadius),
            ("内淡变宽度/m", Field::InnerFade), ("外淡变宽度/m", Field::OuterFade)]),
        ("网格采样", &[("候选网格单边数", Field::GridSide), ("世界格距/m", Field::Spacing)]),
        ("种子与吸附", &[("档位种子", Field::Seed), ("吸附格数", Field::SnapCells)]),
    ] {
        spawn_group_title(parent, font, group, "");
        spawn_row(parent, |row| {
            for &(label, field) in fields {
                spawn_field(row, font, &draft.descriptor, label, PresetField::BladeLod { lod: index, field });
            }
            if group == "网格采样" {
                spawn_readonly(row, font, "候选窗口边长", &coverage::meters(lod.patch_extent()));
            }
        });
    }
}
