//! 模型预设用同一排距离档和同一画布编辑基础、距离、部件与碰撞。
use super::super::super::{
    PresetLodThumbnail,
    components::PresetButtonKind,
    types::{MeshGroup, PresetChange, PresetDraft, PresetEditorAction as Action, PresetEditorSection as Section},
};
use super::super::widgets::{spawn_button, spawn_readonly, spawn_row, spawn_selector_row};
use super::{
    blade_coverage::meters,
    mesh,
    preview_layout::{columns, host, title},
    spawn_basics,
};
use crate::ui::theme as colors;
use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use feathrise_scene_content::{MeshPresetLod, MeshPresetMeshDerivation, MeshPresetWindPart};

pub(super) fn spawn(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    draft: &PresetDraft,
    lods: &[MeshPresetLod],
    lod: &MeshPresetLod,
) {
    spawn_row(parent, |row| {
        title(row, font, "LOD 层级");
        if draft.section == Section::MeshLod {
            for (text, action) in [
                ("从选中GLB新增LOD", Action::AppendMeshLod),
                ("复制当前档", Action::Change(PresetChange::DuplicateMeshLod)),
                ("删除当前档", Action::Change(PresetChange::RemoveMeshLod)),
            ] {
                spawn_button(row, font, text, action, PresetButtonKind::Ordinary, false);
            }
        }
    });
    spawn_row(parent, |row| {
        for (index, item) in lods.iter().enumerate() {
            let label = format!(
                "LOD{} · {} 部件\n{} – {}",
                item.level,
                item.parts.len(),
                meters(item.start[0]).trim_end_matches(" m"),
                meters(item.end[1])
            );
            let card = spawn_button(
                row,
                font,
                &label,
                Action::SelectLod(index),
                PresetButtonKind::Ordinary,
                index == draft.selected_lod,
            );
            let image = row
                .commands()
                .spawn((
                    PresetLodThumbnail(index),
                    ImageNode {
                        color: Color::NONE,
                        ..default()
                    },
                    Node {
                        width: px(48),
                        height: px(48),
                        margin: UiRect::right(px(5)),
                        ..default()
                    },
                    BackgroundColor(colors::MODEL_PREVIEW_BG),
                    bevy::ui::FocusPolicy::Pass,
                ))
                .id();
            row.commands().entity(card).insert_children(0, &[image]);
        }
    });
    columns(
        parent,
        |preview| {
            spawn_row(preview, |row| {
                title(row, font, &format!("LOD{} · 模型预览", lod.level));
                for (label, wire) in [("材质", false), ("线框", true)] {
                    spawn_button(
                        row,
                        font,
                        label,
                        Action::MeshWire(wire),
                        PresetButtonKind::Ordinary,
                        draft.mesh_wire == wire,
                    );
                }
            });
            host(preview, font, "点击「材质」或「线框」返回模型预览");
            if draft.section == Section::MeshPart {
                spawn_button(
                    preview,
                    font,
                    "仅显示选中部件",
                    Action::ToggleMeshSolo,
                    PresetButtonKind::Ordinary,
                    draft.mesh_solo,
                );
            }
            if let Some(first) = lod.parts.first() {
                let mut paths = lod
                    .parts
                    .iter()
                    .map(|p| feathrise_scene_content::gltf_source::asset_path_label(&p.mesh_path).0);
                let first_file = feathrise_scene_content::gltf_source::asset_path_label(&first.mesh_path).0;
                let caption = if paths.all(|p| p == first_file) {
                    first_file
                } else {
                    "多个文件（见部件引用）"
                };
                spawn_readonly(preview, font, "网格来源", caption);
            }
            let scale = draft.descriptor.scale_range;
            spawn_readonly(
                preview,
                font,
                "实例缩放",
                &format!("{:.3} ×（随机范围中点）", scale[0] * 0.5 + scale[1] * 0.5),
            );
            if lod
                .parts
                .iter()
                .any(|p| p.mesh_derivation != MeshPresetMeshDerivation::Direct)
            {
                spawn_readonly(preview, font, "派生部件显示派生前的源网格", "");
            }
        },
        |fields| match draft.section {
            Section::MeshLod => {
                title(fields, font, &format!("LOD{} · 可见距离", lod.level));
                profile(fields, font, lod);
                spawn_row(fields, |row| mesh::spawn_lod(row, font, draft));
                title(fields, font, "本档部件");
                parts(fields, font, draft, lod);
                spawn_button(
                    fields,
                    font,
                    "选中GLB替换当前档全部部件",
                    Action::ApplySelectedAsset,
                    PresetButtonKind::Ordinary,
                    false,
                );
            }
            Section::MeshPart => {
                title(fields, font, "模型部件");
                parts(fields, font, draft, lod);
                spawn_row(fields, |row| mesh::spawn_part(row, font, draft, lod));
            }
            Section::MeshCollision => spawn_row(fields, |row| mesh::spawn_collision(row, font, draft)),
            _ => spawn_row(fields, |row| spawn_basics(row, font, draft)),
        },
    );
}

pub(super) fn group(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    draft: &PresetDraft,
    id: MeshGroup,
    label: &str,
) -> bool {
    let open = draft.mesh_groups[id as usize];
    spawn_row(parent, |row| {
        let prefix = if open { "−" } else { "+" };
        spawn_button(
            row,
            font,
            &format!("{prefix}  {label}"),
            Action::ToggleMeshGroup(id),
            PresetButtonKind::Ordinary,
            open,
        );
    });
    open
}

fn parts(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, draft: &PresetDraft, lod: &MeshPresetLod) {
    spawn_selector_row(
        parent,
        font,
        lod.parts.iter().enumerate().map(|(index, part)| {
            let label = part.mesh_path.rsplit('#').next().unwrap_or(&part.mesh_path);
            let role = match part.wind.as_ref().map(|w| w.part) {
                Some(MeshPresetWindPart::Stem) => "茎干",
                Some(MeshPresetWindPart::Foliage) => "叶簇",
                None => "部件",
            };
            (
                format!("{role} {} · {label}", part.part_id),
                Action::SelectPart(index),
                draft.section == Section::MeshPart && index == draft.selected_part,
            )
        }),
    );
}

/// 横轴取当前档真实距离，纵轴取线性可见度。零宽淡变在边界处直接跳变。
fn profile(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, lod: &MeshPresetLod) {
    let [a, b] = lod.start;
    let [c, d] = lod.end;
    if !(0.0 <= a && a <= b && b <= c && c <= d && a < d && d.is_finite()) {
        spawn_readonly(parent, font, "请按距离顺序填写四个边界", "");
        return;
    }
    let plot = parent
        .spawn((
            Node {
                width: percent(100),
                height: px(48),
                ..default()
            },
            BackgroundColor(colors::MODEL_PREVIEW_BG),
        ))
        .id();
    // 四个距离只在正文重建时生成小图。单个画布跨 DPI 连续采样，淡变边界没有子节点接缝。
    parent.commands().queue(move |world: &mut World| {
        let Some(mut images) = world.get_resource_mut::<Assets<Image>>() else {
            return;
        };
        const W: usize = 256;
        const H: usize = 48;
        let mut rgba = vec![0u8; W * H * 4];
        for x in 0..W {
            let distance = a + (d - a) * (x as f32 / (W - 1) as f32);
            let weight = if distance < b {
                (distance - a) / (b - a)
            } else if distance > c {
                (d - distance) / (d - c)
            } else {
                1.0
            };
            let top = 4.0 + (1.0 - weight) * (H - 5) as f32;
            for y in top.floor() as usize..H {
                let depth = y as f32 - top;
                let pixel = if depth < 1.25 {
                    [151, 191, 133, ((depth + 1.0).clamp(0.0, 1.0) * 255.0) as u8]
                } else {
                    [102, 147, 109, 95]
                };
                let i = (y * W + x) * 4;
                rgba[i..i + 4].copy_from_slice(&pixel);
            }
        }
        let handle = images.add(Image::new(
            Extent3d {
                width: W as u32,
                height: H as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            rgba,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        ));
        world.entity_mut(plot).insert(ImageNode::new(handle));
    });
    spawn_readonly(
        parent,
        font,
        "淡入",
        &format!("{} → {}     淡出  {} → {}", meters(a), meters(b), meters(c), meters(d)),
    );
}
