//! 非零静置形态的独立窗口拾取凭据；目标仍由公共拾取器与真实键鼠输入选择。

use crate::{
    authoring::{AuthoringRetirement, mesh_edit::{MeshEditState, validation_pick::{PickProgress, ValidationPickScan}}},
    ui::asset_preview::types::{AssetPreviewCamera, AssetPreviewCanvas},
    viewport::{placement_move::MoveCamera, tool_preview::AuthorToolFrame},
};
use bevy::{gltf::gltf, math::DVec2, prelude::*, ui::UiGlobalTransform};
use feathrise_author_tools::{AuthorTool, TransformPreview};

pub(super) struct Pick {
    pub index: usize,
    pub cursor: DVec2,
    pub source_vertex: usize,
    pub world: Vec3,
    pub displaced_pixels: f32,
    pub projection_error_pixels: f32,
}

#[derive(Default)]
pub(super) struct Probe {
    scan: Option<ValidationPickScan>,
}

impl Probe {
    /// 独立读取本轮自建 GLB 的基础顶点和目标位移，不从工作网格反推期望值。
    pub fn advance(&mut self, world: &mut World, source: &[u8], node_index: usize,
        node: Entity, default_weight: f32) -> Result<Option<Pick>, String> {
        let (canvas, layout) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
            .single(world).map_err(|_| "蒙皮拾取验收缺少唯一画布")?;
        let (size, center, inverse_scale) = (canvas.size(), layout.translation, canvas.inverse_scale_factor());
        let (projection, transform, propagated) = world.query_filtered::<(&Projection, &Transform, &GlobalTransform), With<AssetPreviewCamera>>()
            .single(world).map_err(|_| "蒙皮拾取验收缺少唯一相机")?;
        // 输入读取传播值而标记使用本帧姿态；两者一致后才能让真实鼠标命中同一画面。
        if propagated.to_matrix() != GlobalTransform::from(*transform).to_matrix() { return Ok(None); }
        let camera = MoveCamera::from_projection(projection, propagated, size, inverse_scale)
            .ok_or("蒙皮拾取验收相机尚未就绪")?;
        let state = world.resource::<MeshEditState>();
        let base = state.native_model_base().ok_or("蒙皮拾取缺少当前源文档的基础模型")?;
        let preview = world.resource::<super::super::AssetPreviewState>();
        if base.node != node_index || base.entity != node
            || preview.modeling_base_document(&base.document).is_none()
            || preview.model.as_ref().and_then(|model| model.scene_nodes.get(&node_index))
                .is_none_or(|entry| entry.entity != node)
        { return Err("蒙皮拾取的场景根、节点与作者文档不同版".into()); }
        if self.scan.is_none() {
            self.scan = Some(ValidationPickScan::new(
            world.resource::<feathrise_editor_mesh_model::MeshOperations>().input.pick, state, camera, center, size, Some(0..3), false)
                .ok_or("蒙皮拾取缺少可验收的原生拓扑")?);
        }
        let result = self.scan.as_mut().expect("已启动拾取扫描").advance(state, camera, center, size);
        let (index, cursor, affected) = match result {
            Ok(PickProgress::Waiting) => return Ok(None),
            result => {
                self.scan.take().expect("已启动拾取扫描").retire(&mut world.resource_mut::<AuthoringRetirement>());
                match result? {
                    PickProgress::Found { index, cursor, affected } => (index, cursor, affected),
                    PickProgress::Waiting => unreachable!(),
                }
            }
        };
        let [source_vertex] = affected.as_slice() else { return Err("静置形态接缝错误合并了来源顶点".into()); };
        let glb = gltf::Gltf::from_slice(source).map_err(|error| error.to_string())?;
        let bin = glb.blob.as_deref().ok_or("验收 GLB 缺少 BIN")?;
        let glb_node = glb.nodes().nth(node_index).ok_or("验收 GLB 缺少来源节点")?;
        let mesh = glb_node.mesh().ok_or("验收 GLB 缺少来源网格")?;
        if glb_node.weights().or_else(|| mesh.weights()) != Some(&[default_weight][..]) {
            return Err("拾取验收权重不是冻结文件的默认值".into());
        }
        let primitive = mesh.primitives().next().ok_or("验收 GLB 缺少来源图元")?;
        let reader = primitive.reader(|_| Some(bin));
        let position = Vec3::from_array(reader.read_positions().ok_or("验收 GLB 缺少 POSITION")?
            .nth(*source_vertex).ok_or("验收源顶点越界")?);
        let delta = Vec3::from_array(reader.read_morph_targets().next().and_then(|(positions, _, _)| positions)
            .ok_or("验收 GLB 缺少形态 POSITION")?.nth(*source_vertex).ok_or("验收形态顶点越界")?);
        let transform = world.get::<GlobalTransform>(node).ok_or("来源节点缺少世界姿态")?;
        if transform.to_matrix() != base.world { return Err("拾取期间来源节点姿态发生变化".into()); }
        let expected = transform.transform_point(position + default_weight * delta);
        let base_position = transform.transform_point(position);
        let expected_screen = camera.project(expected).ok_or("静置形态顶点不在相机内")?;
        let base_screen = camera.project(base_position).ok_or("基础顶点不在相机内")?;
        let displacement = ((expected_screen - base_screen) * size * inverse_scale).length();
        if displacement <= 12.0 { return Err(format!("夹具形态只移动 {displacement:.1} 逻辑像素，无法区分基础拾取")); }
        let projection_error = ((expected_screen - cursor) * size).length();
        if projection_error > 1.5 {
            return Err("公共拾取点与独立解码的静置形态位置不一致".into());
        }
        Ok(Some(Pick { index, cursor: (center + cursor * size).as_dvec2(),
            source_vertex: *source_vertex, world: expected, displaced_pixels: displacement,
            projection_error_pixels: projection_error }))
    }
}

/// 观察实际作者工具帧的手柄原点；选区和截图仍由原业务系统生成。
pub(super) fn handle_error(world: &World, expected: Vec3) -> Option<f32> {
    world.resource::<AuthorToolFrame>().preview.items.iter().filter_map(|item| match item {
        AuthorTool::Transform(TransformPreview::Move { origin, .. }
            | TransformPreview::Rotate { origin, .. } | TransformPreview::Scale { origin, .. }) =>
                Some(Vec3::from_array(*origin).distance(expected)),
        _ => None,
    }).min_by(f32::total_cmp)
}
