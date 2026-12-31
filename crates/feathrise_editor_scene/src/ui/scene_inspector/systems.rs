//! 只读同步当前场景的选择身份和原状态文字，不遍历场景实例或猜测运行时成功。

use bevy::prelude::*;

use super::components::{SceneInspectorOverview, SceneInspectorProperties, SceneInspectorText};
use super::types::{SceneInspectorField, SceneInspectorObservation};
use crate::authoring::EditorAuthoringSession;
use crate::resources::SceneEditorState;
use crate::ui::gltf_browser::{EditorGltfBrowserState, asset_file_name};
use crate::ui::placement_transform::PlacementTransformInputState;
use crate::viewport::{LayerCandidateState, LayerTarget};
use super::components::{InspectorSection, InspectorBody};

/// 只依据正式选择分派固定属性域，不让其他工具记住的旧选择接管检查器。
pub(super) fn section_for(target: Option<&LayerTarget>) -> Option<InspectorSection> {
    match target? {
        LayerTarget::TerrainObject(_) => Some(InspectorSection::Terrain),
        LayerTarget::Water(_, _) => Some(InspectorSection::Water),
        LayerTarget::Vegetation(_) => Some(InspectorSection::Vegetation),
        LayerTarget::Domain(_) => Some(InspectorSection::Domain),
        LayerTarget::Subscene(_) => Some(InspectorSection::Subscene),
        LayerTarget::Placement(_) => Some(InspectorSection::ObjectManagement),
        _ => None,
    }
}

pub(crate) fn sync_scene_inspector(
    (editor, progress): (Res<SceneEditorState>, Option<Res<feathrise_scene_core::state::LoadingProgress>>),
    locale: Option<Res<feathrise_editor_ui::localization::EditorLocale>>,
    session: Res<EditorAuthoringSession>,
    browser: Res<EditorGltfBrowserState>,
    inspector: (Option<Res<crate::ui::scene_source_glb::SourceNodeInspector>>, Option<Res<crate::ui::sidebars::SceneEditorSidebarState>>),
    mesh_edit: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    transform: Res<PlacementTransformInputState>,
    selection: (Option<Res<LayerCandidateState>>, Option<Res<crate::viewport::multi_select::PlacementSelectionSet>>),
    domain: Option<Res<crate::game_authoring::scene_interaction::SceneInteractionState>>,
    mut previous: Local<Option<SceneInspectorObservation>>,
    added: Query<(), Added<SceneInspectorOverview>>,
    mut texts: Query<
        (&SceneInspectorText, &mut Text, &mut Node),
        (Without<SceneInspectorProperties>, Without<InspectorSection>),
    >,
    mut properties: Query<&mut Node, (With<SceneInspectorProperties>, Without<SceneInspectorText>, Without<InspectorSection>)>,
    mut sections: Query<(&InspectorSection, &mut Node), (Without<SceneInspectorText>, Without<SceneInspectorProperties>)>,
    mut scrolls: Query<&mut ScrollPosition, With<InspectorBody>>,
    mut metadata: Query<&mut Node, (With<super::components::SceneInspectorMetadata>, Without<SceneInspectorText>, Without<SceneInspectorProperties>, Without<InspectorSection>)>,
) {
    if !editor.open {
        return;
    }
    let loading_key = editor.scene_transition_in_progress.then(|| {
        if crate::ui::scene_loading::loading_failed(&editor, progress.as_deref()) {
            "inspector.scene_load_failed"
        } else {
            "inspector.scene_loading"
        }
    });
    let draft = session.draft.as_ref().filter(|draft| {
        editor.selected_scene_id.as_ref() == Some(&draft.scene_id) && !editor.scene_transition_in_progress
    }); // 旧草稿和新图同名实例不得在检查器中串用。
    let animation_name = draft.and_then(|draft| crate::ui::scene_motion::selected_clip_name(&browser, draft));
    let animation = animation_name.is_some();
    let author_category = draft.and_then(|draft| browser.selected_author_category(&draft.scene_id));
    // 动画是当前属性对象，旧地形/选集不再占用右栏，姿势目标原样留给时间轴。
    let target = selection.0.as_deref().and_then(|state| state.selected.as_ref())
        .filter(|_| draft.is_some() && !animation && author_category.is_none());
    let main_glb = target.is_none() && draft.is_some_and(|draft| {
        draft.placement_glb_hash.is_some() && browser.is_main_glb_selected(&draft.scene_id)
    });
    let multi_count = selection.1.as_deref().filter(|state| state.ready_for(&session))
        .map_or(0, |state| state.members.len());
    let management = !animation && author_category.is_none() && matches!(target, None | Some(LayerTarget::Placement(_)))
        && (multi_count > 1 || browser.selected_group.is_some());
    let multi = management && multi_count > 1 && browser.selected_group.is_none();
    let batch = transform.multi.binding().filter(|_| multi);
    let shared = batch.is_some_and(|b| b.writable > 0);
    let placement_selected = browser.transform_placement_id().is_some();
    let section = if management { Some(InspectorSection::ObjectManagement) }
        else if !placement_selected && matches!(target, Some(LayerTarget::Placement(_))) { None }
        else { section_for(target) };
    let indexed_record = draft.and_then(|draft| {
        if animation || author_category.is_some() || management
            || target.is_some_and(|target| !matches!(target, LayerTarget::Placement(_))) { return None; }
        let id = browser.selected_placement_id.as_ref()?;
        let index = browser.placement_record_index(id, session.placement_structure_revision)?;
        draft
            .placements
            .placements
            .get(index)
            .filter(|record| record.id == *id)
            .map(|record| (index, record))
    }); // 复用结构签名的O(1)下标，禁止为一个概览扫描8192条记录。
    let record_index = indexed_record.map(|(index, _)| index);
    let record = indexed_record.map(|(_, record)| record);
    // 写入范围取自原变换目标，不能根据显示坐标系、可见网格或文件扩展名推测。
    let source_node = record.is_some() && crate::ui::scene_source_glb::selected_record(&browser, &editor, &session).is_some();
    let assets = inspector.1.as_deref().is_some_and(|state| state.right == crate::ui::sidebars::EditorRightSidebarTab::Assets);
    // 切图时旧文件行或网格选区仍可能保留，不能压掉概览或显示上一场景的来源。
    let file = inspector.0.as_deref().filter(|_| loading_key.is_none()).and_then(|inspector| inspector.file_node());
    let file_node = file.map(|(tab, index, _, animation)| (tab, index, animation));
    let editing_state = mesh_edit.as_deref().filter(|state| match file {
        Some((Some(tab), index, path, _)) => state.edits_file_node(tab, index, path),
        Some((None, ..)) => false, // 骨骼姿态检查器不接管同编号的网格。
        None => draft.zip(record).is_some_and(|(draft, record)| {
            let node = browser.transform_source_node().filter(|_| source_node).and_then(|mesh| mesh.node_index);
            state.edits_placement(&draft.scene_id, &record.id, node)
        }),
    });
    let editing = editing_state.map(|state| (state.display_kind(), state.selected_count()));
    let native_mesh = editing_state.and_then(|state| state.native_mesh_parts());
    let file_item = loading_key.is_none() && browser.selected_file_item();
    let draft_scene_id = session.draft.as_ref().map(|draft| &draft.scene_id);
    let relocation_armed = transform.relocation_armed();
    let unchanged = previous.as_ref().is_some_and(|old| {
        old.target.as_ref() == target && old.multi_count == multi_count && old.group == browser.selected_group
            && old.batch_revision == transform.multi.revision
            && old.main_glb == main_glb && old.file_item == file_item && old.placement_selected == placement_selected
            && old.source_node == source_node && old.file_node == file_node && old.assets == assets
            && old.editing == editing && old.native_mesh == native_mesh
            && old.animation == animation && old.author_category == author_category
            && old.scene_id.as_ref() == editor.selected_scene_id.as_ref()
            && old.draft_scene_id.as_ref() == draft_scene_id
            && old.revision == session.revision
            && old.structure_revision == session.placement_structure_revision
            && old.saving == session.saving
            && old.tool == editor.tool
            && old.loading_key == loading_key
            && old.placement_id.as_ref() == browser.selected_placement_id.as_ref()
            && old.mesh.as_ref() == browser.selection.as_ref()
            && old.record_index == record_index
            && old.relocation_armed == relocation_armed
    });
    if unchanged && added.is_empty() && !locale.as_ref().is_some_and(|locale| locale.is_changed()) {
        return;
    } // 只借用比较一份有界选择，不因浏览进度或光标Changed克隆路径。
    let changed_selection = previous.as_ref().is_none_or(|old| {
        old.assets != assets || old.file_node.map(|(tab, node, _)| (tab, node)) != file_node.map(|(tab, node, _)| (tab, node))
            || old.target.as_ref() != target || old.scene_id != editor.selected_scene_id
            || old.placement_id != browser.selected_placement_id || old.group != browser.selected_group
            || old.multi_count != multi_count || old.main_glb != main_glb || old.animation != animation
            || old.author_category != author_category || old.file_item != file_item || old.placement_selected != placement_selected
            || old.mesh != browser.selection || old.editing.is_some() != editing.is_some() || old.source_node != source_node
    });
    if changed_selection {
        // 新对象从属性标题开始阅读；数值回显、后台反馈与分隔拖动不打断当前滚动位置。
        for mut scroll in &mut scrolls {
            if scroll.0 != Vec2::ZERO { scroll.0 = Vec2::ZERO; }
        }
    }
    *previous = Some(SceneInspectorObservation {
        target: target.cloned(), multi_count, batch_revision: transform.multi.revision, group: browser.selected_group.clone(), main_glb, file_item, placement_selected, animation, author_category,
        source_node, file_node, assets, editing, native_mesh,
        scene_id: editor.selected_scene_id.clone(),
        draft_scene_id: draft_scene_id.cloned(),
        revision: session.revision,
        structure_revision: session.placement_structure_revision,
        saving: session.saving,
        tool: editor.tool,
        loading_key,
        placement_id: browser.selected_placement_id.clone(),
        mesh: browser.selection.clone(),
        record_index,
        relocation_armed,
    }); // 只在真实身份/状态边沿拥有短快照，不复制摆放记录或场景树。
    for (kind, mut node) in &mut sections {
        let visible = match kind {
            InspectorSection::Overview => !assets || file.is_some(),
            InspectorSection::SceneOnly => !assets,
            InspectorSection::PlacementControls => file.is_some() || !assets && (record.is_some() || shared),
            _ => !assets && draft.is_some() && (section == Some(*kind)
                || (matches!(kind, InspectorSection::ObjectManagement | InspectorSection::ObjectName)
                    && !animation && ((placement_selected && record.is_some()) || browser.selected_group.is_some()))),
        };
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    let mesh = browser
        .selection
        .as_ref()
        .filter(|selection| record.is_some_and(|record| record.id == selection.placement_id));
    for mut node in &mut properties {
        let display = if file.is_some() || !assets && (record.is_some() || shared || main_glb || animation) {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let (name, details, hint) = if let Some(key) = loading_key {
        // 原因和重试、取消入口只在底栏。检查器不再上报一条重复的全局诊断。
        (locale.text(key).to_owned(), locale.text("inspector.scene_wait_help").to_owned(), String::new())
    } else if let Some(draft) = draft {
        if let Some(name) = animation_name {
            (name.to_owned(), format!("{}  {}", locale.text("label.type"), locale.editor_label("场景动画")), String::new())
        } else if let Some(category) = author_category {
            (locale.editor_label(category.label()).to_owned(), String::new(), String::new())
        } else if multi {
            (locale.format("batch.selection", &[("count", multi_count.to_string())]),
                String::new(), String::new())
        } else if management {
            (browser.selected_group.as_ref().map_or_else(|| format!("已选择 {multi_count} 个对象"), |group| format!("文件夹 · {group}")),
                "批量属性".to_owned(), "文件夹归类、显隐和锁定作用于当前选集。".to_owned())
        } else if target.is_some_and(|target| !matches!(target, LayerTarget::Placement(_))) {
            let (label, id) = match target.unwrap() {
                LayerTarget::TerrainObject(id) => ("网格", id), LayerTarget::Subscene(id) => ("子场景", id),
                LayerTarget::Water(_, id) | LayerTarget::RootWater(_, id) => ("水域", id), LayerTarget::Domain(id) => (domain.as_deref().map_or("扩展内容", |state| state.label()), id),
                LayerTarget::Vegetation(id) => ("植被层", id), LayerTarget::Surface(id) => ("地表层", id),
                LayerTarget::Portal(id) => ("传送点", id), LayerTarget::Boundary(id) => ("空气墙", id),
                LayerTarget::Placement(id) => ("摆放对象", id),
            };
            (format!("所选{label}"), format!("对象 ID  {id}"),
                "属性修改沿用场景保存与撤销；创建与绘制入口位于顶部工具栏。".to_owned())
        } else if main_glb {
            (
                format!("{}\n{}", locale.text("label.main-scene-glb"), draft.placements_path()),
                format!("{}  GLB\n{}  {}\n{}  {}", locale.text("label.type"), locale.text("label.scene"),
                    draft.manifest.display_name, locale.text("project.filter.animations"),
                    draft.motion.clip_count() + draft.motion.foreign_clip_count()),
                String::new(),
            )
        } else if let Some(record) = record {
            let name = if source_node && editing.is_none() {
                String::new() // 源节点名称已由名称输入框显示。
            } else if let Some(selection) = mesh {
                if selection.is_source_folder() || source_node {
                    selection.node_path.last().cloned().unwrap_or_default()
                } else if selection.mesh_name.trim().is_empty() {
                    locale.editor_label("未命名网格").to_owned()
                } else { selection.mesh_name.clone() }
            } else if record.asset_target.is_builtin() {
                record.asset_target.label()
            } else if editing.is_some() && !record.editor.name.is_empty() {
                record.editor.name.clone()
            } else if record.editor.name.is_empty() {
                asset_file_name(&record.asset_path).to_owned()
            } else { String::new() };
            let effect = crate::authoring::builtin_effect_label(&record.asset_target);
            let kind = if let Some(label) = effect {
                label
            } else if record.asset_target.is_builtin() {
                "网格"
            } else if record.building_preset_id.is_some() {
                "建筑预设实例"
            } else if !record.asset_target.is_scene0() {
                "静态子资产实例"
            } else {
                "普通摆放实例"
            };
            let mut details = format!(
                "类型  {kind}\n来源  {}\n实例  {}",
                if matches!(record.asset_target, feathrise_scene_content::ScenePlacementAssetTarget::EditableMesh { .. }) {
                    "编辑网格 · 自定义拓扑"
                } else if matches!(record.asset_target, feathrise_scene_content::ScenePlacementAssetTarget::EditableCuboid { .. }) {
                    "编辑网格 · 8点 / 12边 / 6面"
                } else if effect.is_some() { locale.text("label.main-scene-glb") }
                else if record.asset_target.is_builtin() { "内置立方体" } else { &record.asset_path }, record.id
            );
            if let Some(selection) = mesh {
                details.push_str(&format!(
                    "\n网格路径  {} / {}",
                    selection.node_path.join(" / "),
                    selection.mesh_name
                ));
            }
            let hint = if session.saving {
                "场景保存中，暂不能修改所选对象。"
            } else if mesh.is_some_and(|selection| !selection.valid) {
                "网格名称不稳定，请在 Blender 中显式命名对象与网格。"
            } else if transform.relocation_armed() {
                "等待中央视口单击落点；吸附地面沿用真实地形命中规则。"
            } else if record.building_preset_id.is_some() {
                "建筑使用受检落点与90°旋转，不开放任意变换数值。"
            } else {
                "对象操作位于场景树右键菜单。"
            };
            (name, details, hint.to_owned())
        } else if browser.selected_placement_id.is_some() {
            (
                "所选对象暂不可用".to_owned(),
                "场景树正在更新，或实例身份已失效".to_owned(),
                "等待场景树完成后重新选择；不按名称猜测替代对象。".to_owned(),
            )
        } else {
            (
                format!("场景 · {}", draft.manifest.display_name),
                format!("备注  {}", if draft.manifest.notes.trim().is_empty() { "未填写" } else { &draft.manifest.notes }),
                "在场景树或视口选择对象以编辑属性；场景资料可在左侧场景页修改。".to_owned(),
            )
        }
    } else if editor.selected_scene_id.is_some() {
        (
            "等待场景草稿".to_owned(),
            "当前场景的作者草稿尚未就绪".to_owned(),
            "就绪前不显示其他场景的对象来源与属性。".to_owned(),
        )
    } else {
        (
            "未进入场景".to_owned(),
            "从左侧场景页选择并进入场景".to_owned(),
            "空世界仍可编辑全局预设；预设使用对应的独立预览。".to_owned(),
        )
    };
    for mut node in &mut metadata {
        // 多选没有单个对象的来源和详情，收起空帮助按钮。文件摘要仍复用这个页脚。
        let display = if section == Some(InspectorSection::Terrain) || (multi && !file_item && file.is_none()) {
            Display::None
        } else { Display::Flex };
        if node.display != display { node.display = display; }
    }
    let (name, hint) = if section == Some(InspectorSection::Terrain) {
        (String::new(), String::new()) // 网格自身已给出真实名称、来源与常用属性，避免重复“所选网格”和固定教程。
    } else if file.is_some() || file_item && editing.is_none() {
        (String::new(), hint) // 对象名称由编辑行给出，其他文件行由公共摘要给出。
    } else { (name, hint) };
    let object = file.is_some() || record.is_some() && (placement_selected || source_node);
    let (title, scope) = if let Some((kind, _)) = editing {
        (locale.editor_label("网格编辑"), locale.format("mesh.edit.mode", &[("kind", locale.editor_label(kind.label()).into())]))
    } else if object {
        (locale.editor_label("对象属性"), locale.editor_label(if source_node || file.is_some() { "源节点" } else { "仅此摆放" }).to_owned())
    } else { ("", String::new()) };
    let warning = if let Some((None, _, path, _)) = file {
        locale.format("inspector.source_joint", &[("file", asset_file_name(path).to_owned())])
    } else if let Some((_, _, path, true)) = file {
        locale.format("inspector.source_frame", &[("file", asset_file_name(path).to_owned())])
    } else if let Some(path) = editing_state.and_then(|state| state.native_scene_path()) {
        locale.format("mesh.edit.warning", &[("file", asset_file_name(path).to_owned())])
    } else if let Some(path) = file.map(|(_, _, path, _)| path).or_else(|| record
        .filter(|_| source_node && editing.is_none() && !mesh.is_some_and(|selection| selection.is_source_folder()))
        .map(|record| record.asset_path.as_str())) {
        locale.format("inspector.source_transform", &[("file", asset_file_name(path).to_owned())])
    } else { String::new() };
    let mut summary = String::new();
    if multi {
        if let Some(b) = batch {
            summary = locale.format("batch.access", &[("editable", b.writable.to_string()),
                ("locked", b.locked.to_string()), ("read_only", b.unwritable.to_string())]);
        } else if let Some(reason) = transform.multi.notice {
            summary = locale.editor_label(reason).to_owned();
        }
    }
    if let Some(state) = editing_state {
        summary = format!("{}  ·  {}", locale.editor_label("当前选择"), state.selection_caption(locale));
        if let Some((mesh, count)) = native_mesh {
            summary.push('\n');
            let key = if count == 1 { "mesh.edit.single_primitive" } else { "mesh.edit.multiple_primitives" };
            summary.push_str(&locale.format(key, &[("mesh", mesh.to_string()), ("count", count.to_string())]));
        }
    }
    // 文件行保留共用的「来源信息」和复制按钮。直接命中的对象也在属性末尾给出完整路径。
    let source = record.filter(|record| !file_item && !record.asset_path.is_empty()).map_or_else(
        String::new, |record| format!("{}\n{}", locale.editor_label("来源信息"), record.asset_path));
    for (marker, mut text, mut node) in &mut texts {
        let value: &str = match marker.0 {
            SceneInspectorField::Name => &name,
            SceneInspectorField::Title => title,
            SceneInspectorField::Scope => &scope,
            SceneInspectorField::Warning => &warning,
            SceneInspectorField::Selection => &summary,
            SceneInspectorField::SelectionHelp if editing.is_some() => locale.editor_label("点、边、面与建模命令在视口左上角。"),
            // 作用范围紧随可写统计，底栏接管 Hint 时仍可见。
            SceneInspectorField::SelectionHelp if shared => locale.text("batch.help"),
            SceneInspectorField::TransformHint if editing.is_some() => locale.editor_label("整件变换 · 返回对象后可编辑"),
            SceneInspectorField::SelectionHelp | SceneInspectorField::TransformHint => "",
            SceneInspectorField::Source => &source,
            SceneInspectorField::Details => &details,
            SceneInspectorField::Hint => &hint,
        };
        // 只本地化编辑器反馈。已选对象及插件分类的名称来源于作者数据。
        let value = if matches!(marker.0, SceneInspectorField::Details | SceneInspectorField::Hint)
            || marker.0 == SceneInspectorField::Name && draft.is_none() {
            locale.editor_notice(value)
        } else {
            std::borrow::Cow::Borrowed(value)
        };
        if text.as_str() != value.as_ref() {
            **text = value.as_ref().to_owned();
        }
        let display = if value.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != display {
            node.display = display;
        }
    }
}
