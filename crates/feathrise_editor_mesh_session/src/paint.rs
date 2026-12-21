//! 三维笔触使用同一份工作网格与相机。松手后把栅格化和编码交给表面写入任务。
use super::{MeshEditState, jobs::{JobKind, Prepared}, native_source::NativeSource};
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::handles::MoveCamera;
use feathrise_editor_mesh_model::{surface::{Stroke, SurfaceOperations}, tools::PaintAction};
use feathrise_editor_scene_model::mesh_session::{input::{DocumentAction, SurfaceCommit}, paint::Gesture};
use std::sync::Arc;

pub(super) fn action(
    state: &mut MeshEditState,
    ops: &'static SurfaceOperations,
    action: PaintAction,
) -> Result<&'static str, String> {
    use PaintAction::*;
    let panel = &mut state.surface.paint;
    if action == Toggle {
        if panel.open {
            panel.close();
            return Ok("已返回 UV 与材质");
        }
        state.surface.nodes.open = false;
        panel.open = true;
        return Ok("在三维表面绘制，松手写入一笔，关闭「纹理绘制」回到选面");
    }
    if !panel.open {
        return Err("请先打开纹理绘制".into());
    }
    match action {
        Blank => {
            if state.selected.is_empty() {
                return Err("请先在 UV 与材质选面，可按 A 全选".into());
            }
            state.jobs.submit(JobKind::Texture, move |cancel| {
                Ok(Prepared::Texture((ops.blank)(cancel)?.into()))
            });
            Ok("正在为选面生成白色 512 × 512 基础色贴图")
        }
        Radius(step) => {
            panel.radius = (panel.radius + step as f32 * 2.).max(1.);
            Ok("已调整画笔直径")
        }
        Mirror => {
            panel.mirror = !panel.mirror;
            Ok(if panel.mirror {
                "已开启模型局部 X 镜像"
            } else {
                "已关闭镜像绘制"
            })
        }
        _ => {
            panel.mode = action;
            Ok(match action {
                Erase => "拖动擦除颜色和透明度",
                Sample => "点击当前基础色贴图取色，再回到画笔",
                Fill => "点击以填充贴图中相连的同色区",
                _ => "拖动画笔，松手提交一笔，Esc 取消",
            })
        }
    }
}

pub(super) fn accept_sample(
    state: &mut MeshEditState,
    source: &Arc<NativeSource>,
    color: [u8; 3],
) -> Result<String, String> {
    if !state.paint_open()
        || state
            .surface_source()
            .is_none_or(|s| !Arc::ptr_eq(s, source))
    {
        return Err("模型已变化，未采用上一次吸色".into());
    }
    state.surface.paint.color = color;
    state.surface.paint.mode = PaintAction::Brush;
    Ok(format!(
        "已吸取 #{:02X}{:02X}{:02X}，切回画笔",
        color[0], color[1], color[2]
    ))
}

/// 帧上只收集当前手势的指针轨迹，松手后在同一个文档任务中拾取、栅格化和编码。
pub(super) fn pointer(
    state: &mut MeshEditState,
    ops: &'static SurfaceOperations,
    mouse: &ButtonInput<MouseButton>,
    start: Option<Vec2>,
    cursor: Option<Vec2>,
    camera: MoveCamera,
    output: &mut DocumentAction,
) -> Result<Option<&'static str>, String> {
    let source = state.surface_source().cloned().ok_or("请等待模型加载完成")?;
    let panel = &mut state.surface.paint;
    if let Some(start) = start {
        panel.stroke = Some(Gesture {
            source: source.clone(),
            camera,
            points: vec![start],
        });
    }
    let Some(gesture) = panel.stroke.as_mut() else {
        return Ok(None);
    };
    state.release_capture = true;
    if mouse.just_pressed(MouseButton::Right)
        || mouse.just_pressed(MouseButton::Middle)
        || !Arc::ptr_eq(&source, &gesture.source)
        || gesture.camera != camera
        || cursor.is_none()
    {
        panel.cancel();
        return Ok(Some("已取消本次笔触"));
    }
    let cursor = cursor.unwrap();
    if gesture.points.last() != Some(&cursor) {
        gesture.points.push(cursor);
    }
    if mouse.pressed(MouseButton::Left) {
        return Ok(None);
    }
    let gesture = panel.stroke.take().unwrap();
    if !mouse.just_released(MouseButton::Left) {
        return Ok(Some("已取消本次笔触"));
    }
    let node = source.node;
    let expected = source.mesh;
    let stroke = Stroke {
        camera,
        points: gesture.points,
        radius: panel.radius,
        color: panel.color,
        mode: panel.mode,
        mirror: panel.mirror.then_some(source.world),
        node,
        expected,
    };
    let sampling = panel.mode == PaintAction::Sample;
    let mesh = state.surface_mesh().cloned().ok_or("当前工作网格已失效")?;
    if sampling {
        let document = state.surface_document().cloned().ok_or("当前工作文档已失效")?;
        state.jobs.submit(JobKind::SurfaceDraft, move |cancel| {
            let rgb = document.inspect_structure(|draft| (ops.sample)(&stroke, draft, &mesh, cancel))?;
            Ok(Prepared::PaintSample(source, rgb))
        });
        return Ok(Some("正在读取基础色"));
    }
    *output = DocumentAction::Surface(Box::new(move |draft, cancel, _| (ops.paint)(&stroke, draft, &mesh, cancel)),
        SurfaceCommit::Paint);
    Ok(Some("正在更新基础色贴图"))
}
