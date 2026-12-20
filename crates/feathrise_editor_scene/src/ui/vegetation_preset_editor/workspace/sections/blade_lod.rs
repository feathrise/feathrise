//! 草本逐档工作台。档位、公共图元视口与同尺度覆盖图共同读取当前草稿。

use bevy::prelude::*;
use feathrise_scene_content::{BladePresetLod, VegetationPresetRuntime};

use super::super::super::{
    components::PresetButtonKind,
    types::{BladeLodField, BladeLodPreview, PresetChange, PresetDraft, PresetEditorAction, PresetField},
};
use super::super::widgets::{spawn_button, spawn_field, spawn_group_title, spawn_readonly, spawn_row, spawn_selector_row};
use super::blade_coverage as coverage;
use super::preview_layout::{columns, host, title};
use crate::ui::asset_preview::primitive_preview_reference;

pub(super) fn spawn(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, draft: &PresetDraft) {
    let VegetationPresetRuntime::Blade { lods, .. } = &draft.descriptor.runtime else { return; };
    let Some((index, lod)) = draft.blade_lod() else {
        spawn_readonly(parent, font, "当前预设没有可编辑的草本档位", "");
        return;
    };

    spawn_row(parent, |row| {
        title(row, font, "LOD 层级");
        for (label, action) in [
            ("新增层", PresetEditorAction::Change(PresetChange::AppendBladeLod)),
            ("复制当前层", PresetEditorAction::Change(PresetChange::DuplicateBladeLod)),
            ("删除当前层", PresetEditorAction::Change(PresetChange::RemoveBladeLod)),
        ] {
            spawn_button(row, font, label, action, PresetButtonKind::Ordinary, false);
        }
    });
    spawn_selector_row(parent, font, lods.iter().enumerate().map(|(candidate, lod)| (
        format!("LOD{} · {}\n{}", lod.level, lod.name, coverage::interval(lod)),
        PresetEditorAction::SelectLod(candidate),
        candidate == index,
    )));

    columns(parent, |preview| spawn_preview(preview, font, draft.blade_preview, lod),
        |parameters| spawn_parameters(parameters, font, draft, index, lod));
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
            host(parent, font, "点击「草簇预览」从资产栏取回画布");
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
                spawn_field(row, font, draft, label, PresetField::BladeLod { lod: index, field });
            }
            if group == "网格采样" {
                spawn_readonly(row, font, "候选窗口边长", &coverage::meters(lod.patch_extent()));
            }
        });
    }
}
