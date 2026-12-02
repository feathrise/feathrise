//! 文件目录的标签与图标由资源类型决定，引用树与独立标签使用同一呈现。

use super::{Index, Kind, Row};
use bevy::prelude::Color;
use crate::ui::{asset_icons, theme as colors};
use feathrise_editor_animation_model::data::ContentKind;
use feathrise_editor_ui::localization::EditorLocale;

pub(crate) fn localized(locale: EditorLocale, chinese: &'static str, english: &'static str) -> &'static str {
    match locale {
        EditorLocale::Chinese => chinese,
        EditorLocale::English => english,
    }
}

impl Kind {
    pub(crate) fn color(self) -> Color {
        if matches!(self, Kind::Scene | Kind::LooseNodes | Kind::LooseAssets | Kind::Resources(_)) {
            colors::TEXT_PRIMARY
        } else { colors::TEXT_VALUE }
    }

    pub(crate) fn icon(self) -> &'static str {
        use ContentKind as Resource;
        // 自动类别沿用同类成员的语义图标，展开只改变独立箭头。
        match self {
            Kind::Animation | Kind::Resources(Resource::Animation) => "icons/editor/tree_animation.png",
            Kind::Scene => "icons/editor/tree_scene.png",
            Kind::Node | Kind::Resources(Resource::Node) => "icons/editor/tool_transform.png",
            Kind::Joint => "icons/editor/tree_joint.png",
            Kind::Mesh(_) => asset_icons::MESH,
            Kind::Primitive { .. } => "icons/editor/tree_primitive.png",
            Kind::Skin(_) | Kind::Resources(Resource::Skin) => "icons/editor/tree_skin.png",
            Kind::Material | Kind::Resources(Resource::Material) => "icons/editor/tree_material.png",
            Kind::Texture | Kind::Resources(Resource::Texture) => "icons/editor/tree_texture.png",
            Kind::Image | Kind::Resources(Resource::Image) => "icons/editor/tree_image.png",
            Kind::Camera | Kind::Resources(Resource::Camera) => "icons/editor/tree_camera.png",
            Kind::LooseNodes => "icons/editor/tree_loose_nodes.png",
            Kind::LooseAssets => "icons/editor/tree_loose_assets.png",
        }
    }
}

impl Index {
    pub(crate) fn row_icon(&self, row: &Row, expanded: bool) -> &'static str {
        // GLB 中只有正式标记的作者文件夹使用开合图标，普通空节点仍表示对象。
        if matches!(row.kind, Kind::Node | Kind::Joint) && self.is_source_folder(row.index) {
            asset_icons::folder(expanded)
        } else {
            row.kind.icon()
        }
    }
}

impl Row {
    pub(super) fn caption(&self) -> impl Iterator<Item = char> + '_ {
        caption(&self.name)
    }

    pub(crate) fn label(&self, locale: EditorLocale) -> (String, Color) {
        use Kind::*;
        let tr = |zh, en| localized(locale, zh, en);
        let index = self.index;
        let kind = match self.kind {
            Animation => tr("动画", "Animation"),
            Scene => tr("场景", "Scene"),
            Node => tr("节点", "Node"),
            Joint => tr("骨骼", "Joint"),
            Mesh(_) => tr("网格", "Mesh"),
            Primitive { .. } => tr("图元", "Primitive"),
            Skin(_) => tr("蒙皮", "Skin"),
            Material => tr("材质", "Material"),
            Texture => tr("纹理", "Texture"),
            Image => tr("图像", "Image"),
            Camera => tr("相机", "Camera"),
            LooseNodes => return (tr("未加入场景的节点", "Unassigned nodes").into(), self.kind.color()),
            LooseAssets => return (tr("未挂接的资源", "Unassigned assets").into(), self.kind.color()),
            Resources(kind) => return (match kind {
                ContentKind::Material => tr("材质", "Materials"),
                ContentKind::Texture => tr("纹理", "Textures"),
                ContentKind::Image => tr("图像", "Images"),
                ContentKind::Camera => tr("相机", "Cameras"),
                _ => kind.label(),
            }.into(), self.kind.color()),
        };
        let mut title = if self.name.is_empty() { format!("{kind} {index}") } else {
            let name = self.caption();
            if matches!(self.kind, Animation | Node | Material | Texture | Image | Camera) {
                name.collect()
            } else {
                let mut title = format!("{kind} {index} · ");
                title.extend(name);
                title
            }
        };
        use std::fmt::Write;
        match self.kind {
            Mesh(count) => { let _ = write!(title, "  ({count} {})", tr("图元", "primitives")); }
            Skin(count) => { let _ = write!(title, "  ({count} {})", tr("关节", "joints")); }
            _ => {}
        }
        (title, self.kind.color())
    }
}

pub(in crate::ui::gltf_browser) fn caption(name: &str) -> impl Iterator<Item = char> + '_ {
    name.chars().filter(|value| !value.is_control()).take(super::CAPTION_CHARS)
}
