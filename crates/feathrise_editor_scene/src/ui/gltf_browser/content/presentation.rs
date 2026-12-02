//! 文件目录的标签与图标由资源类型决定，引用树与独立标签使用同一呈现。

use super::{Kind, Row};
use bevy::prelude::Color;
use crate::ui::theme as colors;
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

    pub(crate) fn icon(self, collapsed: bool) -> &'static str {
        match self {
            Kind::Scene => "icons/editor/tree_scene.png",
            Kind::LooseNodes | Kind::LooseAssets | Kind::Resources(_) => {
                if collapsed { "icons/editor/tree_folder.png" } else { "icons/editor/tree_root.png" }
            }
            Kind::Node => "icons/editor/tool_transform.png",
            Kind::Mesh(_) | Kind::Primitive { .. } => "icons/editor/tree_mesh.png",
            _ => "icons/editor/tree_file.png",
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
