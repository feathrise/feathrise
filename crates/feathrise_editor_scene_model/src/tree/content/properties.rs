//! 点选后只从共享索引取当前项。播放时间、局部姿态和图元引用都来自文件自身或该文件的活动草稿。

use super::{Index, Kind, Row};
use bevy::prelude::{Quat, Transform, Vec3};
use feathrise_editor_animation_model::{
    media::{AssetPreviewModelTarget, AssetPreviewPrimitiveId}, request::{GlbNodeTransform, GlbTreeAction, GlbTreeProperties},
};
use serde::Deserialize;

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Pose {
    matrix: Option<Box<[f32; 16]>>,
    translation: Option<[f32; 3]>,
    rotation: Option<[f32; 4]>,
    scale: Option<[f32; 3]>,
}

pub struct NodeInfo {
    pub name: Option<String>,
    pub placement_id: Option<String>,
    pub folder: bool,
    pub mesh: Option<usize>,
    pub skin: Option<usize>,
    pub(super) pose: Pose,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Primitive {
    pub(super) material: Option<usize>,
    pub(super) mode: Option<u32>,
    // 目录仅记录是否有形态目标；位移数据由源文档读取。
    targets: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct ResourceDetail {
    source: Option<usize>,
    sampler: Option<usize>,
    mime_type: Option<String>,
    buffer_view: Option<usize>,
    double_sided: bool,
    alpha_mode: Option<String>,
    #[serde(rename = "type")]
    camera_type: Option<String>,
}

#[derive(Default)]
pub(super) struct Details {
    pub(super) clips: Vec<(usize, usize, Option<f32>)>,
    pub(super) draft_clips: bool,
    pub(super) nodes: Vec<NodeInfo>,
    pub(super) primitives: Vec<Vec<Primitive>>,
    pub(super) materials: Vec<ResourceDetail>,
    pub(super) textures: Vec<ResourceDetail>,
    pub(super) images: Vec<ResourceDetail>,
    pub(super) cameras: Vec<ResourceDetail>,
}

impl Index {
    /// 含蒙皮或形态的网格要求完整模型画布。glTF 同一网格的图元共享形态键数。
    pub fn needs_source_model(&self, node: usize) -> bool {
        self.node_info(node).is_some_and(|info| info.skin.is_some() || info.mesh
            .and_then(|mesh| self.details.primitives.get(mesh)?.first())
            .is_some_and(|primitive| primitive.targets.is_some()))
    }

    /// glTF 省略 mode 时为 TRIANGLES，正是公共视口射线能读取的三角形列表。
    pub fn is_triangle_list(&self, mesh: usize, primitive: usize) -> bool {
        self.details.primitives.get(mesh).and_then(|items| items.get(primitive))
            .is_some_and(|item| matches!(item.mode, None | Some(4)))
    }

    /// 已采用的新目录仅更新当前项，保留所选区间。该项消失时清空旧属性和操作。
    pub fn refresh_properties(&self, raw: Option<usize>, pick: &mut feathrise_editor_animation_model::request::GlbTreeSelection) {
        if let Some(properties) = raw.and_then(|raw| self.properties(raw)) {
            pick.properties = Some(properties);
            pick.revision = pick.revision.wrapping_add(1);
        } else { pick.clear(); }
    }

    pub fn properties(&self, raw: usize) -> Option<GlbTreeProperties> {
        self.properties_for(raw, true)
    }

    pub fn properties_for(&self, raw: usize, published: bool) -> Option<GlbTreeProperties> {
        let Row { kind, index, name, .. } = self.get(raw)?;
        let i = *index;
        let mut action = None;
        let mut local = None;
        let (kind, section, mut fields, reference) = match *kind {
            Kind::Animation => {
                action = Some(GlbTreeAction::OpenClip);
                let &(channels, targets, duration) = self.details.clips.get(raw)?;
                let time = duration.map_or_else(|| "未记录".into(), |v| format!("{v:.3} 秒"));
                ("动画片段", "片段属性", vec![("时长", time), ("通道", format!("{channels} 条")),
                    ("目标节点", format!("{targets} 个"))], format!("Animation{i}"))
            }
            Kind::Scene => {
                if i == 0 { action = Some(GlbTreeAction::Preview(AssetPreviewModelTarget::Scene0, None)); }
                ("场景", "场景属性", Vec::new(), format!("Scene{i}"))
            }
            Kind::Node | Kind::Joint => {
                let node = self.node_info(i)?;
                let parent = self.parent(raw).and_then(|p| self.get(p))
                    .filter(|row| matches!(row.kind, Kind::Node | Kind::Joint))
                    .map_or_else(|| "场景根".into(), |p| if p.name.is_empty() { format!("Node{}", p.index) } else { p.name.clone() });
                let pose = &node.pose;
                let mut fields = vec![("父级", parent)];
                local = Some(match &pose.matrix {
                    Some(matrix) => GlbNodeTransform::Matrix(**matrix),
                    None => GlbNodeTransform::Trs(Transform {
                        translation: Vec3::from_array(pose.translation.unwrap_or([0.; 3])),
                        rotation: Quat::from_array(pose.rotation.unwrap_or([0., 0., 0., 1.])),
                        scale: Vec3::from_array(pose.scale.unwrap_or([1.; 3])),
                    }),
                });
                if let Some(mesh) = node.mesh { fields.push(("网格", format!("Mesh{mesh}"))); }
                if let Some(skin) = node.skin { fields.push(("蒙皮", format!("Skin{skin}"))); }
                if let Some(id) = &node.placement_id { fields.push(("摆放 ID", id.clone())); }
                let label = if *kind == Kind::Joint { "骨骼" }
                    else if node.name.as_deref().is_some_and(feathrise_scene_content::sockets::valid) { "挂点" }
                    else { "对象" };
                (label, "局部变换 · 静置", fields, format!("Node{i}"))
            }
            Kind::Mesh(count) => ("网格", "网格属性", vec![("图元", format!("{count} 个"))], format!("Mesh{i}")),
            Kind::Primitive { .. } if !published => ("图元", "图元属性", Vec::new(), String::new()),
            Kind::Primitive { mesh } => {
                let slot = self.details.primitives.get(mesh)?.get(i)?.material;
                let material = slot.map_or_else(|| "默认材质".into(), |m| format!("Material{m}"));
                action = Some(GlbTreeAction::Preview(AssetPreviewModelTarget::Primitive(AssetPreviewPrimitiveId { mesh, primitive: i }), slot));
                ("图元", "图元属性", vec![("材质", material)], format!("Mesh{mesh}/Primitive{i}"))
            }
            Kind::Skin(joints) => ("蒙皮", "蒙皮属性", vec![("关节", format!("{joints} 个"))], format!("Skin{i}")),
            Kind::Material => {
                let mat = self.details.materials.get(i)?;
                ("材质", "材质属性", vec![("透明模式", mat.alpha_mode.as_deref().unwrap_or("OPAQUE").into()),
                    ("双面", if mat.double_sided { "是" } else { "否" }.into())], format!("Material{i}"))
            }
            Kind::Texture => {
                let texture = self.details.textures.get(i)?;
                let mut fields = Vec::new();
                if let Some(image) = texture.source { fields.push(("图像", format!("Image{image}"))); }
                if let Some(sampler) = texture.sampler { fields.push(("采样器", format!("Sampler{sampler}"))); }
                ("纹理", "纹理属性", fields, format!("Texture{i}"))
            }
            Kind::Image => {
                let image = self.details.images.get(i)?;
                let mut fields = Vec::new();
                if let Some(mime) = &image.mime_type { fields.push(("格式", mime.clone())); }
                if let Some(view) = image.buffer_view { fields.push(("缓冲视图", format!("BufferView{view}"))); }
                ("图像", "图像属性", fields, format!("Image{i}"))
            }
            Kind::Camera => {
                let camera = self.details.cameras.get(i)?;
                let fields = camera.camera_type.as_ref().map(|ty| ("投影", ty.clone())).into_iter().collect();
                ("相机", "相机属性", fields, format!("Camera{i}"))
            }
            Kind::Resources(_) | Kind::LooseNodes | Kind::LooseAssets => {
                let (name, _) = self.get(raw)?.label(Default::default());
                return Some(GlbTreeProperties { name, kind: "资源分组", section: "分组属性",
                    fields: vec![("包含条目", (self.subtree_end(raw)? - raw - 1).to_string())], local: None, action: None });
            }
        };
        if published { fields.push(("资源编号", reference)); }
        let name = if name.is_empty() { format!("{kind} {i}") } else { name.clone() };
        Some(GlbTreeProperties { name, kind, section, fields, local, action })
    }
}
