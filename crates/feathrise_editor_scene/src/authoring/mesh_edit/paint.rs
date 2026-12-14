//! 三维纹理绘制使用工作台已冻结的 GLB、拾取网格与局部 X 轴。松手才创建一笔可撤销提交。
pub(super) mod raster;

use super::{MeshEditState, PaintAction, SWATCHES};
use super::{
    jobs::{JobKind, Prepared},
    native_source::{NativeOrigin, NativeSource},
    types::EditTarget,
};
use crate::{
    authoring::EditorAuthoringSession,
    ui::asset_preview::{AnimationEditorState, DocumentState, structure_edits},
    viewport::placement_move::MoveCamera,
};
use bevy::prelude::*;
use std::sync::Arc;

struct Gesture {
    source: Arc<NativeSource>,
    camera: MoveCamera,
    points: Vec<Vec2>,
}

pub(super) struct PaintPanel {
    pub open: bool,
    mode: PaintAction,
    radius: f32,
    mirror: bool,
    pub color: [u8; 3],
    stroke: Option<Gesture>,
}

impl Default for PaintPanel {
    fn default() -> Self {
        Self {
            open: false,
            mode: PaintAction::Brush,
            radius: 10.,
            mirror: false,
            color: SWATCHES[0],
            stroke: None,
        }
    }
}

impl PaintPanel {
    pub fn drawing(&self) -> bool {
        self.stroke.is_some()
    }
    pub fn cancel(&mut self) {
        self.stroke = None;
    }

    /// 只读最近一个指针段，拖动反馈开销不随整条笔迹长度增长。
    pub fn tip(&self) -> Option<(Color, Option<Vec2>)> {
        if !self.open || !matches!(self.mode, PaintAction::Brush | PaintAction::Fill) {
            return None;
        }
        let [r, g, b] = self.color;
        let previous = self
            .stroke
            .as_ref()
            .and_then(|s| s.points.iter().rev().nth(1).copied());
        Some((Color::srgb_u8(r, g, b), previous))
    }

    pub fn close(&mut self) {
        self.open = false;
        self.stroke = None;
    }

    pub fn selected(&self, action: PaintAction) -> bool {
        match action {
            PaintAction::Toggle => self.open,
            PaintAction::Mirror => self.mirror,
            _ => self.mode == action,
        }
    }
}

impl MeshEditState {
    pub(crate) fn paint_open(&self) -> bool {
        self.surface.paint.open && self.surface_open()
    }

    pub(super) fn paint_radius(&self) -> Option<f32> {
        let panel = &self.surface.paint;
        self.paint_open().then_some(match panel.mode {
            PaintAction::Brush | PaintAction::Erase => panel.radius,
            _ => 2.,
        })
    }

    pub(crate) fn paint_status(&self) -> String {
        let panel = &self.surface.paint;
        let [r, g, b] = panel.color;
        format!(
            "#{r:02X}{g:02X}{b:02X}  ·  直径 {:.0} px  ·  基础色 UV0\n左键绘制，Esc 取消，贴图随 GLB 保存",
            panel.radius * 2.
        )
    }
}

impl MeshEditState {
    pub(super) fn paint_action(
        &mut self,
        action: PaintAction,
        animation: Option<&mut AnimationEditorState>,
    ) -> Result<&'static str, String> {
        use PaintAction::*;
        let panel = &mut self.surface.paint;
        if action == Toggle {
            if panel.open {
                panel.close();
                return Ok("已返回 UV 与材质");
            }
            self.surface.nodes.open = false;
            panel.open = true;
            return Ok("在三维表面绘制，松手写入一笔，关闭「纹理绘制」回到选面");
        }
        if !panel.open {
            return Err("请先打开纹理绘制".into());
        }
        match action {
            Save => {
                let source = self.surface_source().ok_or("模型尚未就绪")?;
                let NativeOrigin::Asset { document, .. } = &source.origin else {
                    return Err("请先打开源 GLB".into());
                };
                let editor = animation.ok_or("文档不可用")?;
                if editor.busy()
                    || editor.pending.is_some()
                    || editor
                        .document_snapshot()
                        .is_none_or(|doc| !Arc::ptr_eq(document, &doc))
                {
                    return Err("请等待当前 GLB 工作区完成更新".into());
                }
                editor.pending =
                    Some(feathrise_editor_animation_model::resources::PendingAction::Save);
                Ok("正在将基础色贴图和当前模型修改一并保存到 GLB")
            }
            Blank => {
                if self.selected.is_empty() {
                    return Err("请先在 UV 与材质选面，可按 A 全选".into());
                }
                self.jobs.submit(JobKind::Texture, || {
                    Ok(Prepared::Texture(raster::blank()?.into()))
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
        &mut self,
        source: &Arc<NativeSource>,
        color: [u8; 3],
    ) -> Result<String, String> {
        if !self.paint_open()
            || self
                .surface_source()
                .is_none_or(|s| !Arc::ptr_eq(s, source))
        {
            return Err("模型已变化，未采用上一次吸色".into());
        }
        self.surface.paint.color = color;
        self.surface.paint.mode = PaintAction::Brush;
        Ok(format!(
            "已吸取 #{:02X}{:02X}{:02X}，切回画笔",
            color[0], color[1], color[2]
        ))
    }

    /// 帧上只收集当前手势的指针轨迹，松手后在同一个文档任务中拾取、栅格化和编码。
    pub(super) fn paint_pointer(
        &mut self,
        mouse: &ButtonInput<MouseButton>,
        cursor: Option<Vec2>,
        camera: MoveCamera,
        session: &EditorAuthoringSession,
        documents: Option<&DocumentState>,
        animation: Option<&mut AnimationEditorState>,
    ) -> Result<Option<&'static str>, String> {
        let source = self.surface_source().cloned().ok_or("请等待模型加载完成")?;
        let panel = &mut self.surface.paint;
        if mouse.just_pressed(MouseButton::Left)
            && let Some(cursor) = cursor
        {
            panel.stroke = Some(Gesture {
                source: source.clone(),
                camera,
                points: vec![cursor],
            });
        }
        let Some(gesture) = panel.stroke.as_mut() else {
            return Ok(None);
        };
        self.release_capture = true;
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
        let NativeOrigin::Asset {
            document, binding, ..
        } = &source.origin
        else {
            return Err("请打开源 GLB".into());
        };
        let mesh = self.world_mesh.clone().ok_or("当前工作网格已失效")?;
        let node = source.node;
        let expected = source.mesh;
        let stroke = raster::Stroke {
            camera,
            points: gesture.points,
            radius: panel.radius,
            color: panel.color,
            mode: panel.mode,
            mirror: panel.mirror.then_some(source.world),
            node,
            expected,
        };
        if panel.mode == PaintAction::Sample {
            let document = document.clone();
            self.jobs.submit(JobKind::Texture, move || {
                let rgb = document.inspect_structure(|draft| stroke.sample(draft, &mesh))?;
                Ok(Prepared::PaintSample(source, rgb))
            });
            return Ok(Some("正在读取基础色"));
        }
        structure_edits::queue_from_if_changed(
            animation.ok_or("GLB 工作区不可用")?,
            binding,
            session,
            documents.ok_or("工程不可用")?,
            document,
            None,
            move |draft| stroke.apply(draft, &mesh),
        )?;
        if let Some(EditTarget::Native(target)) = &mut self.target {
            target.pending_commit = Some(0);
            target.pending_selection = Some((self.kind, self.selected.clone()));
        }
        Ok(Some("正在更新基础色贴图"))
    }
}
