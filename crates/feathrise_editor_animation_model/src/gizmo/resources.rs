//! 工具语义帧与屏幕几何分开提交，工程预览可以直接消费语义帧。

use super::{
    foreground::Canvas, handles::MoveCamera, transform::TransformHandles,
    presentation::{AuthorSpatialToolGizmos, AuthorToolGizmos, AuthorTransformGizmos, PlacementGizmo},
};
use bevy::{prelude::*, render::{RenderApp, extract_resource::ExtractResource}};
use feathrise_author_tools::{AuthorTool, AuthorToolPreview, MAX_AUTHOR_BRUSHES, MAX_AUTHOR_TRANSFORMS, MAX_AUTHOR_SELECTIONS};
use feathrise_editor_core::viewport::{ExtractedForeground, ForegroundVertex, ViewportHost};

/// 每个工具只提交一次完整手柄。逐轴几何与整帧合成都由安装的视口实现完成。
#[derive(Resource, Clone, Copy)]
pub struct ToolRenderer {
    pub handles: fn(&PlacementGizmo, TransformHandles, Option<Vec2>, &mut AuthorToolFrame, &mut Canvas),
    pub draw: fn(&AuthorToolFrame, Option<MoveCamera>, Gizmos<AuthorToolGizmos>,
        Gizmos<AuthorSpatialToolGizmos>, Gizmos<AuthorTransformGizmos>, &mut Foreground),
}

#[derive(Resource, Default)]
pub struct AuthorToolFrame {
    pub preview: AuthorToolPreview,
    pub error: Option<String>,
    brushes: usize,
    transforms: usize,
    selections: usize,
}

impl AuthorToolFrame {
    pub fn clear(&mut self) {
        self.preview.items.clear();
        self.error = None;
        self.brushes = 0;
        self.transforms = 0;
        self.selections = 0;
    }

    pub fn has_transforms(&self) -> bool { self.transforms > 0 }

    pub fn push(&mut self, item: AuthorTool) {
        if self.error.is_some() { return; }
        let (count, limit) = match &item {
            AuthorTool::Brush(_) => (&mut self.brushes, MAX_AUTHOR_BRUSHES),
            AuthorTool::Transform(_) => (&mut self.transforms, MAX_AUTHOR_TRANSFORMS),
            AuthorTool::Selection(_) => (&mut self.selections, MAX_AUTHOR_SELECTIONS),
        };
        *count += 1;
        if *count > limit {
            self.preview.items.clear();
            self.error = Some("作者工具预览超过分类预算，本帧预览已清空".into());
            return; // 超限不发送部分选择，下一帧重新收集完整结果。
        }
        self.preview.items.push(item);
    }
}

#[derive(Default, Resource)]
pub struct Foreground {
    vertices: Vec<ForegroundVertex>,
    host: ViewportHost,
    /// 实窗验收只跟踪指定工具条目的箭头。切帧或清空前景时证据一同失效。
    #[cfg(feature = "validation")]
    pub move_sample: Option<(usize, u8)>,
}

impl Foreground {
    pub fn vertex_count(&self) -> usize { self.vertices.len() }

    pub fn clear(&mut self) {
        self.vertices.clear();
        self.host = ViewportHost::Scene;
        #[cfg(feature = "validation")]
        { self.move_sample = None; }
    }

    /// 本帧的画布坐标只属于一个宿主，不能叠到同时存在的另一个视口。
    pub fn set_host(&mut self, host: ViewportHost) { self.host = host; }

    pub fn canvas(&mut self, size: Vec2) -> Canvas<'_> { Canvas { vertices: &mut self.vertices, size } }
}

#[cfg(feature = "runtime_test_support")]
impl Foreground {
    pub fn vertices(&self) -> &[ForegroundVertex] { &self.vertices }

    pub fn contains_viewport_guide(&self) -> bool {
        self.vertices.iter().any(|vertex| vertex[0].abs() > 1. || vertex[1].abs() > 1.)
    }

    /// 按实际提交的三角形采样，允许交互夹具检验特定前景笔画是否出现。
    pub fn covers_white_at(&self, canvas_size: Vec2, point: Vec2) -> bool {
        let point = point / canvas_size * Vec2::new(2., -2.);
        self.vertices.chunks_exact(3).any(|triangle| {
            if triangle[0][5] <= 0. || triangle[0][2..5].iter().any(|&channel| channel < 0.75) {
                return false;
            }
            let [a, b, c] = [0, 1, 2].map(|index| Vec2::new(triangle[index][0], triangle[index][1]));
            let sides = [(a, b), (b, c), (c, a)].map(|(a, b)| (b - a).perp_dot(point - a));
            sides.iter().all(|&side| side >= 0.) || sides.iter().all(|&side| side <= 0.)
        })
    }
}

// 以工具帧作提取标记。沿用 Bevy 的变更检测和单次复制，渲染世界无需读取作者工具。
impl ExtractResource<RenderApp, Foreground> for ExtractedForeground {
    type Source = Foreground;

    fn extract_resource(source: &Foreground) -> Self {
        Self { vertices: source.vertices.clone(), host: source.host }
    }
}
