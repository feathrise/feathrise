//! 首次移动立方体时，从场景相机完成可见性裁剪的图元独立核对模型本体。
use super::{EditorAuthoringSession, SceneEditorViewportState};
use bevy::{camera::visibility::VisibleEntities, diagnostic::FrameCount, mesh::VertexAttributeValues, prelude::*};
use feathrise_editor_animation_model::surface::CandidateSource;
use feathrise_scene::ScenePlacementInstance;
use serde_json::{Value, json};
use std::any::TypeId;

pub(super) struct GridBody {
    original: Option<Entity>,
    expected: Vec<Vec3>,
    changed: usize,
    last: Option<Entity>,
    stable: usize,
    pub frames: Vec<Value>,
}

impl GridBody {
    pub fn begin(world: &World, cube: &str, positions: &[[f32; 3]], changed: usize) -> Result<Self, String> {
        let (_, pose) = super::grid_shape(world, cube).ok_or("未取得松手前的立方体世界姿态")?;
        let mut body = Self {
            original: None, changed, last: None, stable: 0, frames: Vec::new(),
            expected: positions.iter().map(|&point| pose.transform_point3(Vec3::from_array(point))).collect(),
        };
        body.observe(world, cube, false)?;
        Ok(body)
    }

    // 工作网格和实际模型都接手后，再看两帧，覆盖手势画面退出和旧根隐藏。
    pub fn settled(&self) -> bool { self.stable >= 3 }

    pub fn observe(&mut self, world: &World, cube: &str, work_mesh: bool) -> Result<(), String> {
        let frame = world.resource::<FrameCount>().0;
        let (root, entity) = visible_body(world, cube, self.original)
            .map_err(|error| format!("立方体本体第 {} 帧（窗口 {frame}）：{error}", self.frames.len()))?;
        let mesh = world.get::<Mesh3d>(entity).ok_or("可见图元缺少 Mesh3d")?;
        let asset = world.resource::<Assets<Mesh>>().get(&mesh.0).ok_or("可见图元缺少网格资产")?;
        let pose = world.get::<GlobalTransform>(entity).ok_or("可见图元缺少世界姿态")?;
        let actual = check_corners(asset, pose, &self.expected, self.changed)
            .map_err(|error| format!("立方体本体第 {} 帧（窗口 {frame}），根 {root:?}，图元 {entity:?}，句柄 {:?}：{error}",
                self.frames.len(), mesh.0.id()))?;
        // 旧根成为回退画面时会失去摆放标记，必须记住它以便继续检查，包括新旧图元同时可见的帧。
        self.original.get_or_insert(root);
        let adopted = work_mesh && world.get::<ScenePlacementInstance>(root)
            .is_some_and(|instance| instance.is_active() && !instance.asset_target().is_builtin_mesh());
        if !adopted || self.last != Some(entity) { self.stable = 0; }
        self.stable += usize::from(adopted);
        self.last = Some(entity);
        self.frames.push(json!({"frame":frame,"root":format!("{root:?}"),"entity":format!("{entity:?}"),
            "mesh":format!("{:?}", mesh.0.id()),"world":actual.to_array(),"corners":self.expected.len(),"adopted":adopted}));
        Ok(())
    }
}

pub(super) fn visible_body(world: &World, cube: &str, original: Option<Entity>) -> Result<(Entity, Entity), String> {
    let scene = &world.resource::<EditorAuthoringSession>().draft.as_ref().ok_or("场景已关闭")?.scene_id;
    let camera = world.resource::<SceneEditorViewportState>().camera;
    if !world.get::<Camera>(camera).is_some_and(|camera| camera.is_active) { return Err("场景相机已停用".into()); }
    let visible = world.get::<VisibleEntities>(camera).ok_or("场景相机没有可见图元清单")?;
    let owner = |entity| std::iter::successors(Some(entity), |e| world.get::<ChildOf>(*e).map(ChildOf::parent))
        .find(|&e| original == Some(e) || world.get::<ScenePlacementInstance>(e)
            .is_some_and(|instance| instance.scene_id() == scene && instance.id() == cube));
    let mut found = None;
    for &entity in visible.get(TypeId::of::<Mesh3d>()) {
        let Some(root) = owner(entity).or_else(|| owner(world.get::<CandidateSource>(entity)?.original)) else { continue; };
        if let Some(old) = found.replace((root, entity)) {
            return Err(format!("立方体有重叠图元 {old:?} 与 ({root:?}, {entity:?})"));
        }
        if !world.get::<InheritedVisibility>(entity).is_some_and(|v| v.get())
            || !world.get::<ViewVisibility>(entity).is_some_and(|v| v.get()) {
            return Err(format!("立方体图元 {entity:?} 已隐藏"));
        }
    }
    found.ok_or_else(|| format!("场景相机未绘制立方体 {cube}，原根 {original:?}"))
}

/// 此夹具的 GLB 和内置模型均按十二个三角形展开。检查实际索引引用的所有面角，不能只查一个被移动的点。
fn check_corners(mesh: &Mesh, pose: &GlobalTransform, expected: &[Vec3], changed: usize) -> Result<Vec3, String> {
    let Some(VertexAttributeValues::Float32x3(vertices)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else { return Err("图元缺少三维顶点坐标".into()); };
    let indices = mesh.indices();
    if expected.len() != 36 || indices.map_or(vertices.len(), |i| i.len()) != expected.len() {
        return Err("可见网格没有完整的十二个三角形".into());
    }
    let mut actual = None;
    let mut corners = indices.map(|i| i.iter());
    for (index, &target) in expected.iter().enumerate() {
        let vertex = corners.as_mut().map_or(Some(index), |i| i.next()).ok_or("模型缺少面角索引")?;
        let point = pose.transform_point(Vec3::from_array(*vertices.get(vertex).ok_or("模型面角索引越界")?));
        if !point.abs_diff_eq(target, 0.001) {
            return Err(format!("可见网格面角 {index} 回退或错位，世界坐标 {point:?}，预期 {target:?}"));
        }
        if index == changed { actual = Some(point); }
    }
    actual.ok_or_else(|| "未检查到被移动的面角".into())
}
