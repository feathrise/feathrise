//! 材质、UV 与节点都由当前选区和冻结文档生成可提交的操作。此处不持有文件窗口或历史。
use super::{MeshEditState, MeshElementKind, MeshSurfaceAction, UvAction, UvMode, paint,
    jobs::{JobKind, Prepared}, native_source::NativeSource, selection::MeshSelection};
use bevy::prelude::*;
use feathrise_editor_animation_model::data::MeshSurfaceEdit;
use feathrise_editor_mesh_model::{surface::{material::Graph, SurfaceOperations, SWATCHES}, tools::{NodeAction, PaintAction}};
use feathrise_editor_scene_model::mesh_session::{input::{DocumentAction, SurfaceCommit}, surface::TexturePick};
use std::sync::{Arc, atomic::{AtomicU64, Ordering}};

// 烘焙也在原结构写入任务内执行，提交前不在主线程生成任何贴图。
enum SurfaceChange {
    Direct(MeshSurfaceEdit),
    Bake(Arc<Graph>),
    Seams { marked: bool, edges: Option<MeshSelection> },
}

/// 完整根的材质、图元数量和内嵌资源可能变化，沿用文档结构事务及整根草稿重载。
pub(super) fn action(state: &mut MeshEditState, ops: &'static SurfaceOperations, action: MeshSurfaceAction,
    image: Option<Arc<[u8]>>, output: &mut DocumentAction) -> Result<&'static str, String> {
    use MeshSurfaceAction::*;
    let source = state.surface_source().cloned().ok_or("当前网格尚未就绪")?;
    let count = state.surface_document().ok_or("材质所属文档已变化")?.material_count();
    if matches!(action, Toggle | Nodes(NodeAction::Toggle) | Paint(PaintAction::Toggle)) {
        state.surface.inspection.open = false;
        state.surface.canvas.expanded = false;
        state.surface.view.cancel_pick();
        state.cancel_uv_drag();
    }
    match action {
        Uv(UvAction::Expand) => {
            state.surface.canvas.expanded = !state.surface.canvas.expanded;
            state.surface.view.cancel_pick();
            state.cancel_uv_drag();
            return Ok(if state.uv_expanded() { "单击或框选，Shift 多选，中键平移，滚轮缩放" }
                else { "已返回三维视口，保留 UV 选区" });
        }
        Uv(UvAction::Mode(mode)) => {
            state.surface.view.cancel_pick();
            state.surface.view.mode = mode;
            return Ok(match mode {
                UvMode::Island => "选取整座 UV 岛，Shift 多选",
                UvMode::Face => "选择多边面，可标记选区边界",
                UvMode::Edge => "点选或框选 UV 边，再标记或清除接缝",
                UvMode::Move => "在画布拖动选面 UV，松开确认，Esc 取消",
            });
        }
        Uv(UvAction::Fit) => {
            state.surface.view.fit();
            return Ok("已适配 UV 视图");
        }
        Uv(UvAction::Zoom(step)) => {
            state.surface.view.zoom(Vec2::splat(0.5), 1.25_f32.powi(step as i32));
            return Ok("已缩放 UV 视图");
        }
        Check(command) => return state.check_uv(command),
        Paint(command) => return paint::action(state, ops, command),
        Nodes(command) if command != NodeAction::Apply => {
            state.surface.picker = None;
            let slot = state.surface.material.min(count.saturating_sub(1));
            return node_action(state, command, source, slot);
        }
        Toggle => {
            state.sculpt.active = None;
            state.surface.paint.close();
            state.surface.nodes.open = false;
            if state.kind != MeshElementKind::Face {
                state.kind = MeshElementKind::Face;
                state.selected = MeshSelection::default();
                state.pivot = None;
                state.surface.open = false;
            }
            state.surface.open = !state.surface.open;
            state.surface.picker = None;
            return Ok(if state.surface.open { "选面或按 A 全选，UV 和材质操作只应用到选面" } else { "已收起 UV 与材质" });
        }
        Palette => {
            state.surface.palette = !state.surface.palette;
            return Ok(if state.surface.palette { "拖动滑杆或输入 0–255 的 RGB 色值" } else { "已收起调色" });
        }
        Color(index) if index < SWATCHES.len() => {
            state.surface.paint.color = SWATCHES[index];
            if state.paint_open() { return Ok("已选择绘制颜色"); }
            if state.nodes_open() { return Ok("点「写入颜色」修改当前颜色节点，或点「＋颜色」新增节点"); }
            return Ok("已选择新材质的基础色");
        }
        StepMaterial(step) if count > 0 => {
            state.surface.material = state.surface.material.min(count - 1).wrapping_add_signed(step as isize);
            if state.surface.material == usize::MAX { state.surface.material = count - 1; }
            state.surface.material %= count;
            return Ok(if state.nodes_open() { "点「读取节点」载入所选材质的配方" } else { "点击「分配」应用到选面" });
        }
        StepMaterial(_) | Assign if count == 0 => return Err("请先创建材质".into()),
        _ => {}
    }
    if state.surface.view.picking() { return Err("请等待 UV 选区更新".into()); }
    let operation = if let Uv(UvAction::Mark(marked)) = action {
        let edges = (state.surface.view.mode == UvMode::Edge).then(|| state.surface.view.edges.clone());
        if edges.as_ref().unwrap_or(&state.selected).is_empty() {
            return Err(if edges.is_some() { "请先选择 UV 边" } else { "请先选择要处理边界的面" }.into());
        }
        SurfaceChange::Seams { marked, edges }
    } else if state.kind != MeshElementKind::Face || state.selected.is_empty() {
        return Err("请先选择要编辑的面".into());
    } else if action == Nodes(NodeAction::Apply) && state.nodes_open() {
        SurfaceChange::Bake(state.surface.nodes.graph.clone())
    } else { SurfaceChange::Direct(match action {
        Unwrap => MeshSurfaceEdit::Unwrap,
        Uv(UvAction::UnwrapSeams) => MeshSurfaceEdit::UnwrapSeams,
        Uv(UvAction::Pack) => MeshSurfaceEdit::Pack,
        Uv(UvAction::CommitMove) => MeshSurfaceEdit::Transform {
            offset: std::mem::take(&mut state.surface.view.offset), angle: 0., scale: 1.,
        },
        Translate(x, y) => MeshSurfaceEdit::Transform { offset: Vec2::new(x as f32, y as f32) * 0.05, angle: 0., scale: 1. },
        Rotate(step) => MeshSurfaceEdit::Transform { offset: Vec2::ZERO, angle: (step as f32 * 15.).to_radians(), scale: 1. },
        Scale(step) => MeshSurfaceEdit::Transform { offset: Vec2::ZERO, angle: 0., scale: 1.1_f32.powi(step as i32) },
        Assign => MeshSurfaceEdit::Assign(state.surface.material.min(count - 1)),
        NewMaterial => {
            let [r, g, b] = state.surface_color();
            MeshSurfaceEdit::Create { color: bevy::prelude::Color::srgb_u8(r, g, b).to_linear().to_f32_array(), image: None }
        }
        Texture if image.is_some() => MeshSurfaceEdit::Create { color: [1.; 4], image },
        Texture => {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
            *output = DocumentAction::PickTexture(TexturePick { ticket, source, selected: state.selected.clone(), path: None });
            return Ok("选择工程内的 PNG 或 JPEG，将创建带基础色贴图的材质并分配到选面");
        }
        _ => return Err("无效的材质或 UV 选项".into()),
    }) };
    let mesh = state.surface_mesh().cloned().ok_or("网格选区尚未就绪")?;
    let (node, expected_mesh) = (source.node, source.mesh);
    let selected = state.selected.clone();
    let material = matches!(action, NewMaterial | Texture | Nodes(NodeAction::Apply)).then_some(count);
    *output = DocumentAction::Surface(Box::new(move |draft, cancel, assigned| {
        let mut chosen = Vec::new();
        let edit = match operation {
            SurfaceChange::Seams { marked, edges } => {
                // 选面时只标区域外轮廓。显式选边时保留区域内部的切口。
                let mut corners = Vec::new();
                for edge in 0..mesh.edges().len() {
                    if cancel.load(Ordering::Relaxed) { return Err("已取消接缝编辑".into()); }
                    if edges.as_ref().map_or_else(
                        || mesh.edge_faces(edge).filter(|&f| selected.contains(f)).count() == 1,
                        |edges| edges.contains(edge)) {
                        corners.extend(mesh.edge_corners(edge));
                    }
                }
                if corners.is_empty() { return Err("选区没有边界，请切换到边模式选取接缝".into()); }
                MeshSurfaceEdit::Seams { edges: corners, marked }
            }
            SurfaceChange::Direct(edit) => edit,
            SurfaceChange::Bake(graph) => (ops.bake)(&graph, cancel)?,
        };
        if !matches!(edit, MeshSurfaceEdit::Seams { .. }) {
            for face in selected.iter() {
                if cancel.load(Ordering::Relaxed) { return Err("已取消表面编辑".into()); }
                // 多边面按整体操作，图元写入器仍按三角号处理属性角。
                let sources = mesh.face_sources(face).ok_or("选面已变化")?;
                chosen.extend(sources.iter().map(|face| (face.primitive, face.triangle)));
            }
        }
        let mut mapped = std::collections::HashSet::new();
        let changed = draft.edit_mesh_surface_mapped(node, expected_mesh, &chosen, edit, cancel, Some(&mut mapped))?;
        if !mapped.is_empty() { let _ = assigned.set(mapped); }
        Ok(changed)
    }), SurfaceCommit::Faces { material });
    Ok("正在更新所选面的 UV 与材质")
}

fn node_action(
    state: &mut MeshEditState,
    action: NodeAction,
    source: Arc<NativeSource>,
    slot: usize,
) -> Result<&'static str, String> {
    use NodeAction::*;
    let color = state.surface_color();
    let panel = &mut state.surface.nodes;
    if action == Toggle {
        panel.open = !panel.open;
        if panel.open {
            state.surface.paint.close();
        }
        return Ok(if panel.open {
            "选择节点，切换 A、B 上游或连接输出，烘焙后才写入选面"
        } else {
            "已收起节点"
        });
    }
    if !panel.open {
        return Err("请先打开材质节点".into());
    }
    if let Select(step) = action {
        let len = panel.graph.nodes().len();
        panel.focus = if step < 0 {
            (panel.focus + len - 1) % len
        } else {
            (panel.focus + 1) % len
        };
        return Ok("已切换节点");
    }
    // 大图反序列化、重排和仍被预览占用的快照复制交给既有单飞任务。
    if action != Load
        && action != Remove
        && Arc::strong_count(&panel.graph) == 1
        && (!matches!(action, Add(_)) || panel.graph.can_append_without_copy())
    {
        panel.focus = Arc::make_mut(&mut panel.graph).edit(panel.focus, action, color)?;
        return Ok("已更新节点草稿，烘焙后应用到选面");
    }
    let mut draft = panel.clone();
    let document = state.surface_document().cloned().ok_or("材质来源已更换")?;
    state.jobs.submit(JobKind::SurfaceDraft, move |cancel| {
        if action == Load {
            let data = document
                .material_nodes(slot)
                .ok_or("当前材质没有可读取的节点")?;
            draft.graph = Arc::new(Graph::read(data, cancel)?);
            draft.focus = draft.graph.base();
        } else {
            draft.focus = Arc::make_mut(&mut draft.graph).edit_cancellable(draft.focus, action, color, cancel)?;
        }
        Ok(Prepared::MaterialNodes(source, draft))
    });
    Ok("正在更新节点草稿")
}
