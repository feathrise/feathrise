//! 固定操作文案、真实快捷键回显及根内避让；不扫描场景或估算文字宽度。

use bevy::prelude::*;
use feathrise_editor_core::EditorSettings;
use feathrise_editor_core::EditorShortcutAction;

use super::types::{TooltipAction, TooltipCopy};
use crate::types::{EditorAction, EditorLayoutAction};
use crate::ui::action_availability::EditorActionAvailability;

pub(super) fn tooltip_copy(action: TooltipAction, mesh_edit: bool) -> TooltipCopy {
    let (title, description, shortcut, fixed_key) = match action {
        TooltipAction::TimelineControl(title) => (title, "", None, None),
        TooltipAction::EditRulesRecord => ("编辑", "打开此记录的编辑表单。", None, None),
        TooltipAction::DeleteRulesRecord => ("删除", "删除此记录并保存工程规则。", None, None),
        TooltipAction::RulesPreviousPage => ("上一页", "", None, None),
        TooltipAction::RulesNextPage => ("下一页", "", None, None),
        TooltipAction::Editor(EditorAction::Undo) => (
            "撤销",
            "撤销当前场景的上一次作者修改，不影响其他文档。",
            Some(EditorShortcutAction::Undo),
            None,
        ),
        TooltipAction::Editor(EditorAction::Redo) => (
            "重做",
            "恢复当前场景刚撤销的作者修改。",
            Some(EditorShortcutAction::Redo),
            None,
        ),
        TooltipAction::Editor(EditorAction::Save) => (
            "保存场景",
            "保存当前场景及联动文件。在底栏“详情”中查看保存清单。",
            Some(EditorShortcutAction::Save),
            None,
        ),
        TooltipAction::Editor(EditorAction::NewScene) => (
            "新建场景",
            "填写场景名称和可选备注，在当前目录创建空白场景。",
            None,
            None,
        ),
        TooltipAction::Editor(EditorAction::AssetFolderUp) => (
            "上级目录", "返回当前目录的上一级。", None, None,
        ),
        TooltipAction::Editor(EditorAction::RefreshAssets) => (
            "刷新", "重新读取当前目录。", None, None,
        ),
        TooltipAction::Editor(EditorAction::Close) => (
            "启动",
            "收起编辑器并返回当前场景，不自动保存或丢弃草稿。",
            None,
            None,
        ),
        TooltipAction::Editor(EditorAction::ViewPerspective) => (
            "自由视图",
            "恢复自由观察方向；右键旋转，中键平移，滚轮缩放。",
            None,
            None,
        ),
        TooltipAction::Editor(EditorAction::ViewTop) => (
            "顶视",
            "从上方观察当前场景，保留当前位置与投影模式。",
            None,
            None,
        ),
        TooltipAction::Editor(EditorAction::ViewFront) => (
            "前视",
            "切换到前方观察方向，不修改场景或所选对象。",
            None,
            None,
        ),
        TooltipAction::Editor(EditorAction::ViewSide) => (
            "侧视",
            "切换到侧方观察方向，不修改场景或所选对象。",
            None,
            None,
        ),
        TooltipAction::Editor(EditorAction::ToggleOrthographic) => (
            "正交投影",
            "在正交与透视投影间切换，观察方向保持不变。",
            None,
            None,
        ),
        TooltipAction::Editor(EditorAction::ToggleWindPreview) => (
            "风摆预览",
            "播放或暂停当前场景视口的草木风摆。",
            None,
            None,
        ),
        TooltipAction::Editor(EditorAction::FocusSelected) => (
            "聚焦所选",
            "对准已确认的资产、水体或传送点；不采用候选悬停选择。",
            Some(EditorShortcutAction::FocusSelected),
            None,
        ),
        TooltipAction::Editor(EditorAction::FrameScene) => (
            "查看全图",
            "按当前场景边界取景，保留观察方向与投影模式。",
            Some(EditorShortcutAction::FrameScene),
            None,
        ),
        TooltipAction::Layout(EditorLayoutAction::Content) => (
            "导航",
            "显示或收起左侧内容浏览器，保留首选宽度与未保存草稿。",
            None,
            None,
        ),
        TooltipAction::Layout(EditorLayoutAction::Inspector) => (
            "工作区",
            "显示或收起右侧检查器及预览，保留当前选择。",
            None,
            None,
        ),
        TooltipAction::Layout(EditorLayoutAction::Focus) => (
            "专注编辑 / 展开两侧",
            "隐藏两侧以扩大工作区；再次点击展开左右两侧，保留各自宽度。",
            None,
            None,
        ),
        TooltipAction::Settings => (
            "设置",
            "调整界面缩放、配色、布局、吸附及快捷键；不修改作者数据。",
            None,
            None,
        ),
        TooltipAction::SceneTreeBranch => (
            "展开 / 收起", "点击箭头或图标展开或收起，点击名称选中。", None, None,
        ),
        TooltipAction::SceneTreeFollow => (
            "跟随视口选择", "开启后，在三维视口选中对象时展开其所在分支并定位到对应树行。", None, None,
        ),
        TooltipAction::SceneTreeSearch => (
            "查找场景对象", "按名称查找当前场景中的对象，选择结果可定位到树行。", None, Some("Ctrl+F"),
        ),
        TooltipAction::SceneTreeCompact => (
            "精简显示", "隐藏网格、图元和资源组。场景树还会隐藏「未加入场景的节点」。关闭后恢复完整目录和展开状态。", None, None,
        ),
        TooltipAction::SceneTreeName => ("完整名称", "", None, None),
        TooltipAction::SceneTreeParticipation => (
            "参与场景", "勾选表示参与场景；点击切换。会写入场景，可撤销；锁定时需先解锁。", None, None,
        ),
        TooltipAction::SceneTreeVisibility => (
            "编辑器显示", "左键切换显示。右键只显示该对象或分支。", None, None,
        ),
        TooltipAction::SceneTreeLock => (
            "锁定 / 解锁", "闭锁时禁止修改对象，仍可选中查看；再次点击解锁。", None, None,
        ),
        TooltipAction::SceneTreeMixed(toggle) => {
            use crate::ui::scene_sidebar::TreeRowToggle;
            match toggle {
                TreeRowToggle::Participation => ("部分参与场景", "点击启用文件夹内所有对象。锁定的对象需要先解锁。", None, None),
                TreeRowToggle::Visibility => ("部分对象可见", "左键显示文件夹内所有对象。右键只显示此分支。", None, None),
                TreeRowToggle::Lock => ("部分对象已锁定", "点击锁定文件夹内所有对象。", None, None),
            }
        }
        TooltipAction::SceneTreeInherited(toggle) => {
            use crate::ui::scene_sidebar::TreeRowToggle;
            match toggle {
                TreeRowToggle::Participation => ("上级分类已停用", "成员参与状态由上级分类暂停，成员的设置会保留。", None, None),
                TreeRowToggle::Visibility => ("上级分类已隐藏", "显示上级分类后，成员按各自的眼睛状态恢复显示。", None, None),
                TreeRowToggle::Lock => ("上级分类已锁定", "请先解锁上级分类，再编辑此成员。", None, None),
            }
        }
        TooltipAction::WeightSelect => (
            "选骨骼", "点击骨段或菱形起点，选中要调权的骨骼。", None, None,
        ),
        TooltipAction::WeightEdit => (
            "编辑权重", "打开当前骨骼的选区、画笔和权重编辑工具。", None, None,
        ),
        TooltipAction::ViewportMode(mode) => {
            use crate::viewport::modes::ViewportMode;
            match (mesh_edit, mode) {
                (true, ViewportMode::Select) => ("选择元素", "单击选择点、边或面；Shift 增减选择，A 全选。", None, None),
                (true, ViewportMode::Move) => ("移动所选元素", "拖动轴或平面手柄移动所选元素。G 开始移动，XYZ 约束。", None, Some("G")),
                (true, ViewportMode::Rotate) => ("旋转所选元素", "绕所选元素中心旋转；R 开始旋转，XYZ 约束。单点绕自身中心旋转不改变位置。", None, Some("R")),
                (true, ViewportMode::Scale) => ("缩放所选元素", "围绕所选边或面的中心缩放。S 开始缩放，XYZ 约束。", None, Some("S")),
                (true, ViewportMode::Transform) => ("变换", "箭头和平面用于移动，圆环用于旋转，方帽和外侧平面用于缩放边或面。", None, None),
                (_, ViewportMode::Select) => ("选择", "选择场景中的对象并查看属性，不落笔修改场景。", None, None),
                (_, ViewportMode::Move) => ("移动", "拖动一个轴或两个轴之间的平面手柄移动对象。", Some(EditorShortcutAction::MoveSelected), None),
                (_, ViewportMode::Rotate) => ("旋转", "彩色圆环绕对应轴旋转，外环绕视角转动。建筑沿用方向档位。", Some(EditorShortcutAction::RotateSelected), None),
                (_, ViewportMode::Scale) => ("缩放", "轴方帽和平面框缩放对应分量。拖动中心圆或外环向内缩小、向外放大。", Some(EditorShortcutAction::ScaleSelected), None),
                (_, ViewportMode::Transform) => ("变换", "箭头移动，圆环旋转，方帽和平面框缩放对应分量，中心圆等比缩放。", None, None),
                (_, ViewportMode::Edit) => ("编辑", "恢复当前工具面板上次使用的绘制工具。", None, None),
            } // 同一图标随对象/元素模式回显真实操作及键位，不能让 W/E/R 的对象说明误导网格编辑。
        },
        TooltipAction::ViewportOptions => ("筛选与操作", "展开选择类别与复制、粘贴、删除等对象操作。", None, None),
        TooltipAction::AssetThumbnails => ("缩略图", "在资产目录中可切换缩略图和列表视图。", None, None),
        TooltipAction::AssetSearch => (
            "内容搜索", "查找文件内容，或展开当前的资产引用结果。", None, Some("Ctrl+Shift+F"),
        ),
        TooltipAction::AssetMissingCheck => (
            "缺失检查", "检查场景和配置引用的资产。再次点击收起结果。", None, None,
        ),
        TooltipAction::AssetFavorites => (
            "收藏", "右键文件或文件夹加入收藏。展开后可定位收藏项和检查路径。", None, None,
        ),
        TooltipAction::AssetRecent => (
            "最近访问", "查看最近打开的文件和目录。展开后可定位条目或清空记录。", None, None,
        ),
        TooltipAction::MeshSubdivide => (
            "细分", "切分选中的边并按面内选边方式连线。预览时可调整切割次数、四边面角点和多边面。", None, None,
        ),
        TooltipAction::MeshJoinTriangles => (
            "三角面转四边面", "合并选区内的相邻三角面，保留材质分界、UV 接缝和硬边。预览时可调整最大面夹角。", None, None,
        ),
        TooltipAction::MeshSymmetry => (
            "X 对称", "变换、挤出和雕刻时，同步模型局部 X=0 两侧相互对应的点和面。", None, None,
        ),
        TooltipAction::MeshUvCheck => (
            "UV 检查", "红色为重叠，橙色为拉伸达到 2 倍，紫色为退化。按类别选面后可直接展开 UV。", None, None,
        ),
        TooltipAction::MeshSculpt => (
            "雕刻", "拖动改变可见顶点，Ctrl 反向推拉，Shift 临时平滑。可选中点、边或面后打开「仅选区」。", None, None,
        ),
        TooltipAction::MeshProportional => (
            "比例编辑", "移动、旋转或缩放时带动半径内的相连顶点，离选区越远，影响越弱。", None, Some("O"),
        ),
        TooltipAction::MeshRadius(increase) => (
            if increase { "半径 +" } else { "半径 −" }, "调整沿网格边的作用半径。加号加倍，减号减半，单位为米。", None, None,
        ),
        TooltipAction::MeshFalloff => (
            "线性衰减", "勾选后影响随距离线性减小，取消勾选后按平滑曲线减小。", None, None,
        ),
        TooltipAction::MeshExtrude => (
            "挤出", "只在选区边界生成侧壁，分离的面区沿各自法线移动。", None, Some("E"),
        ),
        TooltipAction::MeshShape(edit) => {
            use crate::authoring::mesh_edit::ShapeEdit::*;
            let (description, key) = match edit {
                Mirror => ("将所选面复制到局部 X=0 另一侧，沿中线连接。", None),
                Merge => ("将所选点焊接到它们的平均位置，移除收缩成线或点的面。", Some("M")),
                MergeByDistance => ("按世界距离合并所选点。移入视口后向右移动可增大范围。", None),
                Delete => ("删除所选面。选点或边时，同时移除使用它们的面。确认前可按 Esc 还原。", Some("Delete")),
                Fill => ("选择开口边界上的完整一圈边或顶点，沿边界填面。", Some("F")),
                Bridge => ("选择两个完整的开口边环，用新面连接两圈。", None),
                SubdivisionSurface => ("对整个网格执行一级 Catmull–Clark 细分，平滑原顶点和开口边缘。确认后可再次细分。", None),
                RecalculateNormals => ("统一相邻面的绕序，闭合外壳朝外，按几何更新法线和切线。", None),
                FlipNormals => ("反转选面朝向，保留面角上的 UV、颜色和蒙皮数据。", None),
                ShadeSmooth => ("对整个网格按相邻面夹角计算平滑法线，保留顶点位置和 UV 接缝。", None),
                Retopologize => ("在选面原表面插入三角重心点，重新连接共面邻居，保留折痕、材质和 UV 接缝。", None),
                RotateEdge => ("把两个共面三角形之间的共边换成另一条对角线。", None),
            };
            (edit.label(), description, None, key)
        }
        TooltipAction::ViewShading(mode) => (mode.label(), match mode {
            crate::viewport::shading::types::ShadingMode::Wireframe => "显示网格真实边；内置网格隐藏面内三角对角线。下拉可切换穿透线框。",
            crate::viewport::shading::types::ShadingMode::Solid => "使用真实表面法线显示灰色实体；下拉可增强凹凸轮廓或显示法线颜色。",
            crate::viewport::shading::types::ShadingMode::MaterialPreview => "预览原始材质并使用当前相机专属工作室补光。",
            crate::viewport::shading::types::ShadingMode::Rendered => "显示场景原始材质、灯光和环境。",
        }, None, None),
        TooltipAction::OrientationAxis => ("沿轴观察", "点击轴端点切到对应正交视图；再次点击已对准的端点翻到反方向。", None, None),
        TooltipAction::OrientationProjection => ("切换投影", "在正交与透视间切换，保留当前观察角度和焦点。", None, None),
        _ => unreachable!("只有已登记的编辑器动作具有提示文案"),
    };
    TooltipCopy {
        title,
        description,
        shortcut,
        fixed_key,
    }
}

pub(super) fn tooltip_title(
    copy: &TooltipCopy,
    settings: &EditorSettings,
    locale: feathrise_editor_ui::localization::EditorLocale,
) -> String {
    let key = copy
        .shortcut
        .map(|action| {
            settings
                .editor_keybindings
                .get(action)
                .map_or_else(|| locale.editor_label("未绑定").to_owned(), |binding| binding.display())
        })
        .or_else(|| copy.fixed_key.map(str::to_owned));
    let title = locale.editor_label(copy.title);
    key.map_or_else(|| title.to_owned(), |key| format!("{title} · {key}"))
}

pub(super) fn unavailable_reason(
    action: TooltipAction,
    state: &EditorActionAvailability,
) -> Option<&'static str> {
    match action {
        TooltipAction::Editor(action) => state.reason(action),
        _ => None,
    }
}

/// 读取布局完成后的真实尺寸，先尝试按钮下方，再向上翻转并在F12根内收。
pub(super) fn tooltip_position(anchor: Rect, size: Vec2, viewport: Vec2) -> Vec2 {
    let margin = ((viewport - size) * 0.5).clamp(Vec2::ZERO, Vec2::splat(6.0));
    let maximum = (viewport - size - margin).max(margin);
    let below = anchor.max.y + 6.0;
    let top = if below + size.y <= viewport.y - margin.y {
        below
    } else {
        anchor.min.y - size.y - 6.0
    };
    Vec2::new(anchor.min.x, top).clamp(margin, maximum)
}
