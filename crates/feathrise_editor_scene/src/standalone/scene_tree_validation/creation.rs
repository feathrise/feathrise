//! 用原窗口右键、名称输入、后台文件写入与撤销验收场景树新建和空目录删除。

use super::*;
use crate::{
    types::EditorAction,
    ui::{
        file_manager::{FileAction, FileManagerButton}, gltf_browser::SceneTreeContents,
        scene_context_menu::scene_menu_panels_for_validation, scene_inspector::InspectorTree,
    },
};

pub(super) const ROOT_FOLDER: &str = "验收根目录";
pub(super) const ROOT_GLB: &str = "验收根空模型";
pub(super) const NESTED_GLB: &str = "验收夹内空模型";
const SOURCE_FOLDER: &str = "验收源节点";
pub(super) const DELETED_GLB: &str = "验收永久删除空模型";
pub(super) const CREATION_MENU_SCREENSHOT: &str = "scene-tree-new-glb-submenu.png";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Case {
    RootFolder, RootGlb, NestedGlb, SourceFolder, RemoveSourceFolder, RemoveEmptyFolder, RemoveGlb, RemoveSaved(usize), RemoveCube,
    ChooseGlb, NewMotion, RemoveMotion, NewMainPlane, NewMainCuboid, NewPointLight, NewSpotLight, NewRectLight, NewWindZone, NewSourceCuboid, DisposableGlb, DeleteGlbFile,
}

impl Case {
    fn action(self) -> SceneMenuAction {
        match self {
            Self::RootFolder => SceneMenuAction::NewPlacementFolder,
            Self::RootGlb | Self::NestedGlb | Self::DisposableGlb => SceneMenuAction::NewEmptyGlb,
            Self::ChooseGlb => SceneMenuAction::ChooseExistingGlb,
            Self::SourceFolder => SceneMenuAction::NewSourceFolder,
            Self::RemoveSourceFolder => SceneMenuAction::DeleteSourceFolder,
            Self::NewMotion => SceneMenuAction::NewSceneAnimation,
            Self::NewMainPlane => SceneMenuAction::NewGlbPlane,
            Self::NewMainCuboid | Self::NewSourceCuboid => SceneMenuAction::NewGlbCuboid,
            Self::NewPointLight => SceneMenuAction::NewPointLight,
            Self::NewSpotLight => SceneMenuAction::NewSpotLight,
            Self::NewRectLight => SceneMenuAction::NewRectLight,
            Self::NewWindZone => SceneMenuAction::NewWindZone,
            Self::RemoveGlb | Self::RemoveSaved(_) => SceneMenuAction::RemoveGlb,
            Self::DeleteGlbFile => SceneMenuAction::DeleteGlbFile,
            Self::RemoveEmptyFolder | Self::RemoveCube | Self::RemoveMotion => SceneMenuAction::Delete,
        }
    }

    fn light_kind(self) -> Option<lights::Kind> {
        match self {
            Self::NewPointLight => Some(lights::Kind::Point),
            Self::NewSpotLight => Some(lights::Kind::Spot),
            Self::NewRectLight => Some(lights::Kind::Rect),
            _ => None,
        }
    }

    fn new_name(self) -> Option<&'static str> {
        match self {
            Self::RootFolder => Some(ROOT_FOLDER),
            Self::RootGlb => Some(ROOT_GLB),
            Self::NestedGlb => Some(NESTED_GLB),
            Self::DisposableGlb => Some(DELETED_GLB),
            Self::SourceFolder => Some(SOURCE_FOLDER),
            _ => None,
        }
    }

    fn node(self, world: &mut World, cube: &str) -> Option<Entity> {
        match self {
            Self::RootFolder | Self::RootGlb => world.query_filtered::<Entity, With<InspectorTree>>().single(world).ok(),
            Self::NestedGlb | Self::ChooseGlb | Self::DisposableGlb => folder_row(world, ROOT_FOLDER),
            Self::SourceFolder | Self::RemoveGlb => model_row(world),
            Self::RemoveSaved(index) => scene_row(world, loose::REMOVE_IDS[index], false),
            Self::NewSourceCuboid => scene_row(world, MODEL, false),
            Self::DeleteGlbFile => named_model_row(world, DELETED_GLB),
            Self::RemoveSourceFolder => {
                let id = world.resource::<EditorAuthoringSession>().draft.as_ref()?.placements.placements.iter()
                    .find(|record| record.editor.name == ROOT_GLB)?.id.clone();
                let is_folder = |mesh: &crate::ui::gltf_browser::EditorGltfMeshSelection| mesh.is_source_folder()
                    && mesh.node_path.last().is_some_and(|name| name == SOURCE_FOLDER);
                tree_object_row(world, |target, slot, browser| {
                    matches!(&target.key, SceneObjectKey::Placement { id: owner, mesh: Some(mesh), .. } if owner == &id && is_folder(mesh))
                        && slot.mounted_row(browser, &id).is_some_and(|(file, raw)|
                            file.get(raw).is_some_and(|row| row.kind == Kind::Node && row.name == SOURCE_FOLDER))
                }, |entry| entry.selection.as_ref().is_some_and(|mesh| mesh.placement_id == id && is_folder(mesh)))
            },
            Self::RemoveEmptyFolder => folder_row(world, CREATED_CHILD),
            Self::RemoveCube => scene_row(world, cube, false),
            Self::NewMotion | Self::NewMainPlane | Self::NewMainCuboid | Self::NewPointLight | Self::NewSpotLight | Self::NewRectLight | Self::NewWindZone => main_scene_row(world),
            Self::RemoveMotion => {
                let row = world.query::<(Entity, &SceneObjectRow)>().iter(world).find_map(|(entity, row)|
                    matches!(row.0.as_ref()?.key, SceneObjectKey::MainSceneAnimation(_)).then_some(entity));
                if let Some(row) = row { return reveal_tree_entity(world, row); }
                world.query_filtered::<&mut ScrollPosition, With<SceneEditorGltfBrowserList>>().single_mut(world).ok()?.y = 0.;
                None
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Stage {
    CollapseMain(Case, u8), Menu(Case, u8), OpenCreation(Case, u8, Option<(Entity, [u32; 4])>),
    VerifyCreation(Case, Entity, [u32; 4]), CreationScreenshot(Case), ChooseCreation(Case, u8),
    Action(Case), Name(Case), Applied(Case),
    Light(Case, lights::Step),
    WindZone(wind_zone::Step),
    RootVisible(Case), ExpandSource(u8), Mode(ViewportMode), Undo(Case), Restored(Case),
    PickDirectory(u8, u8), PickFile(Option<(Entity, bool)>), ConfirmFile(u8),
    MoveMesh(u8), MeshMoved, MeshRestored, MeshRedone, MeshReset,
    MotionLayout, MotionScreenshot, SelectParent(u8),
}

pub(super) fn begin() -> Stage { Stage::CollapseMain(Case::RootFolder, 0) }
pub(super) fn begin_lights() -> Stage { Stage::Menu(Case::NewPointLight, 0) }
pub(super) fn begin_rect_light() -> Stage { Stage::Menu(Case::NewRectLight, 0) }
pub(super) fn begin_wind_zone() -> Stage { Stage::Menu(Case::NewWindZone, 0) }

fn model_row(world: &mut World) -> Option<Entity> {
    named_model_row(world, ROOT_GLB)
}

fn named_model_row(world: &mut World, name: &str) -> Option<Entity> {
    let id = world.resource::<EditorAuthoringSession>().draft.as_ref()?.placements.placements.iter()
        .find(|record| record.editor.name == name)?.id.clone();
    scene_row(world, &id, false)
}

fn panel_rect(world: &World, panel: Entity) -> Option<Rect> {
    let layout = world.get::<ComputedNode>(panel)?;
    let center = world.get::<UiGlobalTransform>(panel)?.translation;
    let scale = layout.inverse_scale_factor();
    Some(Rect::from_center_size(center * scale, layout.size() * scale))
}

fn rect_bits(rect: Rect) -> [u32; 4] {
    [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(f32::to_bits)
}

pub(super) fn advance(world: &mut World, stage: &mut Stage, cube: &str, revision: &mut u64, pulse: &mut Option<Entity>) -> Result<bool, String> {
    use Case::*;
    *stage = match *stage {
        Stage::CollapseMain(case, frame) => {
            if frame == 0 && choose_glb_only()
                && world.query_filtered::<&Node, With<SceneTreeContents>>().single(world)
                    .is_ok_and(|node| node.display == Display::None)
            {
                *stage = Stage::Menu(case, 0);
                return Ok(false);
            }
            let Some(root) = main_scene_row(world) else { return Ok(false); };
            let Some(icon) = tree_row_glyph(world, root) else { return Ok(false); };
            click_control(world, icon, frame)?.map_or(Stage::Menu(case, 0), |next| Stage::CollapseMain(case, next))
        }
        Stage::Menu(case, frame) => {
            let root_case = matches!(case, RootFolder | RootGlb);
            if root_case && frame == 0 {
                let (contents, layout) = world.query_filtered::<(&Node, &ComputedNode), With<SceneTreeContents>>()
                    .single(world).map_err(|_| "验收缺少场景树正文")?;
                if contents.display != Display::None { return Err("创建前应通过文件图标收起主 GLB".into()); }
                if !layout.is_empty() { return Ok(false); }
            }
            let Some(row) = case.node(world, cube) else { return Ok(false); };
            // 文件图标左键开合，右键仍应打开所属 GLB 的菜单。
            let node = if matches!(case, NewMotion | NewSourceCuboid) {
                let Some(icon) = tree_row_glyph(world, row) else { return Ok(false); };
                icon
            } else { row };
            if let Some(next) = right_click_tree(world, (!root_case).then_some(row), node, frame)? { Stage::Menu(case, next) }
            else if case.light_kind().is_some() || matches!(case, NewMotion | NewMainPlane | NewMainCuboid | NewSourceCuboid | NewWindZone) { Stage::OpenCreation(case, 0, None) }
            else { Stage::Action(case) }
        }
        Stage::OpenCreation(case, frame, before) => {
            let Some(button) = visible_action_for_validation(world, SceneMenuAction::NewGlbContent) else { return Ok(false); };
            let (panel, original) = if let Some(before) = before { before } else {
                let Some((main, side)) = scene_menu_panels_for_validation(world) else { return Ok(false); };
                if side.is_some() || visible_action_for_validation(world, case.action()).is_some() {
                    return Err("GLB 新建项目应在打开子菜单后显示".into());
                }
                let Some(original) = panel_rect(world, main) else { return Ok(false); };
                (main, rect_bits(original))
            };
            click_control(world, button, frame)?.map_or(Stage::VerifyCreation(case, panel, original),
                |next| Stage::OpenCreation(case, next, Some((panel, original))))
        }
        Stage::VerifyCreation(case, panel, original) => {
            let Some((main, Some(side))) = scene_menu_panels_for_validation(world) else { return Ok(false); };
            let (Some(main_rect), Some(side_rect)) = (panel_rect(world, main), panel_rect(world, side)) else { return Ok(false); };
            if panel != main || original != rect_bits(main_rect) {
                return Err("打开 GLB 新建子菜单移动或调整了原右键菜单".into());
            }
            // 子面板只与主面板共用一个边框，不纵向挤进父菜单。
            let seam = if side_rect.center().x > main_rect.center().x {
                side_rect.min.x - main_rect.max.x
            } else {
                main_rect.min.x - side_rect.max.x
            };
            if (seam + 1.0).abs() > 1.1 || side_rect.min.y >= main_rect.max.y || side_rect.max.y <= main_rect.min.y {
                return Err(format!("GLB 新建子菜单没有贴在原菜单侧边：{main_rect:?}，{side_rect:?}"));
            }
            if case == NewMotion {
                if visible_action_for_validation(world, SceneMenuAction::EditInBlender).is_none() {
                    return Err("打开新建子菜单应保留主 GLB 的 Blender 入口".into());
                }
                let Some(create) = visible_action_for_validation(world, SceneMenuAction::NewGlbContent) else { return Ok(false); };
                if row_icon(world, create, "icons/editor/tree_expand.png").is_none() {
                    return Err("「新建」应显示实际的小箭头图标".into());
                }
                request_screenshot(world, CREATION_MENU_SCREENSHOT)?;
                Stage::CreationScreenshot(case)
            } else { Stage::ChooseCreation(case, 0) }
        }
        Stage::CreationScreenshot(case) => {
            let Some(result) = world.get_resource_mut::<StartupScreenshot>()
                .and_then(|mut capture| check_ready(&mut capture.0)) else { return Ok(false); };
            result?;
            world.remove_resource::<StartupScreenshot>();
            Stage::ChooseCreation(case, 0)
        }
        // 第 2 帧已发出鼠标释放，真实菜单随后关闭。等待作者结果无需再找已隐藏的子项。
        Stage::ChooseCreation(case, 3) => Stage::Applied(case),
        Stage::ChooseCreation(case, frame) => {
            let Some(button) = visible_action_for_validation(world, case.action()) else { return Ok(false); };
            click_control(world, button, frame)?.map_or(Stage::Applied(case), |next| Stage::ChooseCreation(case, next))
        }
        Stage::Action(case) => {
            let Some(button) = visible_action_for_validation(world, case.action()) else { return Ok(false); };
            if matches!(case, SourceFolder | RemoveSourceFolder) && visible_action_for_validation(world, SceneMenuAction::NewEmptyGlb).is_some() {
                return Err("源 GLB 内部菜单不能创建另一份 GLB".into());
            }
            if case == RemoveCube && visible_action_for_validation(world, SceneMenuAction::EditInBlender).is_some() {
                return Err("主场景内嵌网格应从主 GLB 根行打开 Blender".into());
            }
            if case == SourceFolder && visible_action_for_validation(world, SceneMenuAction::EditInBlender).is_none() {
                return Err("独立 GLB 应在文件根提供 Blender 入口".into());
            }
            if case == DeleteGlbFile && (visible_action_for_validation(world, SceneMenuAction::RemoveGlb).is_none()
                || !world.get::<Children>(button).is_some_and(|labels| labels.iter().any(|label|
                    world.get::<TextColor>(label).is_some_and(|color| color.0 == crate::ui::theme::DANGER_TEXT))))
            {
                return Err("整份 GLB 应提供单独的移除与红色删除".into());
            }
            world.entity_mut(button).insert(EditorButtonClick::triggered());
            *pulse = Some(button);
            if case == ChooseGlb { Stage::PickDirectory(0, 0) }
            else if case.new_name().is_some() { Stage::Name(case) } else { Stage::Applied(case) }
        }
        Stage::Name(case) => {
            let Some((input, button)) = visible_rename_controls_for_validation(world) else { return Ok(false); };
            set_test_name(world, input, case.new_name().ok_or("新建入口缺少名称")?)?;
            world.entity_mut(button).insert(EditorButtonClick::triggered());
            *pulse = Some(button);
            Stage::Applied(case)
        }
        Stage::Applied(case) => {
            let session = world.resource::<EditorAuthoringSession>();
            if session.revision == *revision { return Ok(false); }
            if session.revision != revision.wrapping_add(1) { return Err("一次右键操作应只采用一笔作者变更".into()); }
            let draft = session.draft.as_ref().ok_or("缺少场景草稿")?;
            let source = format!("{}/models/{ROOT_GLB}.glb", draft.folder.trim_end_matches('/'));
            let source_folder_exists = || draft.source_glb_edits.version(&source).is_some_and(|version|
                version.file.meshes.iter().any(|node| node.mesh_index.is_none() && node.node_path.last().is_some_and(|name| name == SOURCE_FOLDER)));
            let model_exists = |name, group| draft.placements.placements.iter().any(|item|
                item.editor.name == name && item.editor.group == group && item.asset_target.is_scene0());
            let expected = match case {
                RootFolder => draft.object_folders.contains(ROOT_FOLDER) && draft.object_folders.parent(ROOT_FOLDER).is_none(),
                RootGlb => model_exists(ROOT_GLB, ""),
                NestedGlb => model_exists(NESTED_GLB, ROOT_FOLDER),
                DisposableGlb => model_exists(DELETED_GLB, ROOT_FOLDER),
                ChooseGlb => draft.placements.placements.iter().any(|item| {
                    item.asset_path == chosen_glb::asset_path() && item.editor.group == ROOT_FOLDER && item.asset_target.is_scene0()
                }),
                SourceFolder => source_folder_exists(),
                RemoveSourceFolder => !source_folder_exists(),
                RemoveEmptyFolder => !draft.object_folders.contains(CREATED_CHILD),
                RemoveGlb => !model_exists(ROOT_GLB, ""),
                RemoveSaved(index) => loose::REMOVE_IDS.iter().enumerate().all(|(i, id)|
                    draft.placements.placements.iter().any(|item| item.id == *id) == (i > index))
                    && draft.placements.placements.iter().any(|item| item.id == MODEL && item.asset_path == ASSET_PATH)
                    && draft.glb_deletions.is_empty(),
                DeleteGlbFile => !model_exists(DELETED_GLB, ROOT_FOLDER),
                RemoveCube => !draft.placements.placements.iter().any(|item| item.id == cube),
                NewMotion => draft.motion.clip_name().is_some(),
                NewMainPlane => matches!(session.undo.last(), Some(EditorCommand::PlacementAdded(record))
                    if matches!(&record.asset_target, feathrise_scene_content::ScenePlacementAssetTarget::EditableMesh {geometry, ..}
                        if geometry.is_open())
                    && record.translation == world.resource::<crate::resources::SceneEditorViewportState>().scene_center.to_array()),
                NewMainCuboid => matches!(session.undo.last(), Some(EditorCommand::PlacementAdded(record))
                    if matches!(&record.asset_target, feathrise_scene_content::ScenePlacementAssetTarget::Cuboid { .. })
                        && record.translation == [0.0; 3] && record.terrain_offset == 0.0
                        && record.height_mode == feathrise_scene_content::ScenePlacementHeightMode::FixedHeight),
                NewPointLight | NewSpotLight | NewRectLight => matches!(session.undo.last(), Some(EditorCommand::PlacementAdded(record))
                    if case.light_kind().is_some_and(|kind| kind.matches(&record.asset_target))
                    && record.translation == (world.resource::<SceneEditorViewportState>().scene_center + Vec3::Y * 2.0).to_array()),
                NewWindZone => matches!(session.undo.last(), Some(EditorCommand::PlacementAdded(record))
                    if crate::authoring::wind_zones::parameters(&record.asset_target) == Some((crate::authoring::wind_zones::DEFAULT_WIND_GRADE, 1.0))
                    && record.scale == crate::authoring::wind_zones::DEFAULT_SIZE),
                NewSourceCuboid => {
                    // 用原夹具已有偏移的引用，确认写入的是文件坐标而非场景位置。
                    let center = world.resource::<crate::resources::SceneEditorViewportState>().scene_center.to_array();
                    if !draft.placements.placements.iter().any(|item|
                        item.id == MODEL && item.translation != [0.0; 3] && item.translation != center)
                    {
                        return Err("外部 GLB 立方体验收需要偏移且不处于场景中心的引用".into());
                    }
                    let version = draft.source_glb_edits.version(ASSET_PATH).ok_or("新立方体未写入选中的外部 GLB")?;
                    let glb = bevy::gltf::gltf::Gltf::from_slice(version.encoded_bytes()?.as_slice()).map_err(|error| error.to_string())?;
                    glb.nodes().any(|node| node.name().is_some_and(|name| name.starts_with("立方体")
                        && node.mesh().and_then(|mesh| mesh.name()).is_some_and(|mesh_name| mesh_name == name))
                        && node.transform().decomposed().0 == [0.0; 3])
                }
                RemoveMotion => draft.motion.clip_name().is_none(),
            };
            if !expected { return Err(format!("场景树操作落在了错误的目标下：{case:?}")); }
            if matches!(case, RemoveGlb | DeleteGlbFile) {
                let paths = feathrise_editor_core::editor_project_paths().ok_or("GLB 删除验收缺少当前资产根")?;
                let file = if case == RemoveGlb { ROOT_GLB } else { DELETED_GLB };
                let path = format!("{}/models/{file}.glb", draft.folder.trim_end_matches('/'));
                if !platform_path(paths.asset_root()).join(path).is_file() {
                    return Err("移除 GLB 或提交待保存删除时应保留原文件".into());
                }
            }
            *revision = session.revision;
            match case {
                RootFolder | RootGlb => Stage::RootVisible(case),
                RemoveSaved(index) if index + 1 < loose::REMOVE_IDS.len() => Stage::Menu(RemoveSaved(index + 1), 0),
                RemoveSaved(_) => return Ok(true),
                NestedGlb => Stage::Menu(ChooseGlb, 0),
                DisposableGlb => Stage::Menu(DeleteGlbFile, 0),
                ChooseGlb if choose_glb_only() => return Ok(true),
                ChooseGlb => Stage::MoveMesh(0),
                SourceFolder => Stage::ExpandSource(0),
                RemoveSourceFolder => Stage::Menu(RemoveEmptyFolder, 0),
                RemoveEmptyFolder | RemoveGlb | RemoveCube | NewSourceCuboid => Stage::Undo(case),
                NewMainPlane => Stage::Menu(NewMainCuboid, 0),
                NewMainCuboid => Stage::Menu(NewSourceCuboid, 0),
                NewPointLight | NewSpotLight | NewRectLight => Stage::Light(case, lights::Step::Input(0)),
                NewWindZone => Stage::WindZone(wind_zone::Step::Input(0)),
                NewMotion => Stage::MotionLayout,
                RemoveMotion => Stage::Menu(DisposableGlb, 0),
                DeleteGlbFile => Stage::Mode(ViewportMode::Move),
            }
        }
        Stage::Light(case, mut input) => {
            let kind = case.light_kind().ok_or("灯光验收缺少预期灯具类型")?;
            if lights::advance(world, &mut input, kind, revision, pulse)? {
                if case != NewPointLight { return Ok(true); }
                Stage::Menu(NewSpotLight, 0)
            } else { Stage::Light(case, input) }
        }
        Stage::WindZone(mut input) => {
            if wind_zone::advance(world, &mut input, cube, revision, pulse)? { return Ok(true); }
            Stage::WindZone(input)
        }
        Stage::RootVisible(case) => {
            // 用户在收起的主文件下创建根级对象，验收只读发布行、根级深度及真实裁切结果。
            let mut rows = world.query::<(Entity, &SceneEditorGltfBrowserRow, &SceneObjectRow)>();
            let browser = world.resource::<EditorGltfBrowserState>();
            let draft = world.resource::<EditorAuthoringSession>().draft.as_ref().ok_or("新建根行验收缺少活动草稿")?;
            let visible = rows.iter(world).any(|(entity, slot, object)| {
                let Some(entry) = slot.bound_entry(browser).and_then(|i| browser.entries.get(i)) else { return false; };
                let Some(target) = &object.0 else { return false; };
                entry.depth == 0 && match (&target.key, case) {
                    (SceneObjectKey::PlacementFolder { .. } | SceneObjectKey::Group { .. }, RootFolder) => target.name == ROOT_FOLDER,
                    (SceneObjectKey::Placement { id, index, mesh: None }, RootGlb) =>
                        draft.placements.placements.get(*index).is_some_and(|r| &r.id == id && r.editor.name == ROOT_GLB),
                    _ => false,
                } && ui_visible(world, entity)
            });
            if !visible { return Ok(false); }
            if case == RootFolder {
                if choose_glb_only() { Stage::Menu(ChooseGlb, 0) }
                else { Stage::CollapseMain(RootGlb, 0) }
            } else {
                Stage::Menu(NestedGlb, 0)
            }
        }
        Stage::PickDirectory(press, frame) => {
            let Some((id, directory)) = ready_picker(world) else { return Ok(false); };
            if directory.ends_with("scene") {
                Stage::PickFile(None)
            } else {
                let Some(row) = picker_row(world, id, "scene") else { return Ok(false); };
                if let Some(next) = click_control(world, row, frame)? { Stage::PickDirectory(press, next) }
                else if press == 0 { Stage::PickDirectory(1, 0) }
                else { Stage::PickFile(None) }
            }
        }
        Stage::PickFile(mut click) => {
            let Some((id, _)) = ready_picker(world) else { return Ok(false); };
            let Some(row) = picker_row(world, id, chosen_glb::asset_path()) else { return Ok(false); };
            // 目录切换会重用文件行。与天空贴图选择共用真实悬停、按下、释放，不能靠帧数推断选中。
            let (window, _) = pointer_context(world, row)?;
            if crate::ui::file_manager_validation::click(world, &mut click, window, Some(row)) {
                Stage::ConfirmFile(0)
            } else { Stage::PickFile(click) }
        }
        Stage::ConfirmFile(frame) => {
            let Some((id, _)) = ready_picker(world) else { return Ok(false); };
            if frame == 0 {
                let files = world.resource::<FileManagerState>();
                let window = files.active(id).ok_or("GLB 选择窗口已关闭")?;
                let sessions = world.resource::<feathrise_editor_file_manager_model::browser::BrowserSessions>();
                if sessions.picker_glb(window) != Some(chosen_glb::asset_path()) {
                    let session = sessions.sessions.get(&id);
                    return Err(format!("选择 GLB 后路径不匹配，目录版本 {}，列表 {:?}，选中 {:?}，路径 {:?}",
                        window.revision, session.map(|s| (s.applied, s.assets)), window.selected_picker_index(), sessions.picker_glb(window)));
                }
            }
            let Some(button) = world.query::<(Entity, &FileManagerButton)>().iter(world).find_map(|(entity, button)| {
                (button.window == Some(id) && button.action == FileAction::ChooseClip && ui_visible(world, entity)
                    && world.get::<bevy::ui::InteractionDisabled>(entity).is_none()).then_some(entity)
            }) else { return Ok(false); };
            // 确认后由活动文件窗和正常资源加载完成摆放，验收不直接创建记录。
            click_control(world, button, frame)?.filter(|next| *next < 3)
                .map_or(Stage::Applied(ChooseGlb), Stage::ConfirmFile)
        }
        Stage::MoveMesh(frame) => {
            let point = if frame < 2 { scene_row(world, MODEL, true) } else { named_model_row(world, NESTED_GLB) };
            let Some(point) = point else { return Ok(false); };
            if frame == 2 {
                let target = world.get::<SceneObjectRow>(point).and_then(|row| row.0.as_ref());
                let Some(SceneObjectKey::Placement { id, .. }) = target.map(|target| &target.key) else { return Ok(false); };
                if !branch_collapsed(world, id)? { return Err("网格拖放应以折叠的空 GLB 为目标".into()); }
            }
            drag_tree_rows(world, point, frame)?.map_or(Stage::MeshMoved, Stage::MoveMesh)
        }
        Stage::MeshMoved | Stage::MeshRestored | Stage::MeshRedone | Stage::MeshReset => {
            let session = world.resource::<EditorAuthoringSession>();
            if session.revision == *revision { return Ok(false); }
            let draft = session.draft.as_ref().ok_or("跨 GLB 拖放缺少场景草稿")?;
            let contains_mesh = |path| draft.source_glb_edits.version(path).is_some_and(|version|
                version.file.meshes.iter().any(|node| node.mesh_name == MESH && node.node_path.last().is_some_and(|name| name == RENAMED_NODE)));
            let target = format!("{}/models/{NESTED_GLB}.glb", draft.folder.trim_end_matches('/'));
            let moved = matches!(*stage, Stage::MeshMoved | Stage::MeshRedone);
            if session.revision != revision.wrapping_add(1) || contains_mesh(ASSET_PATH) == moved
                || contains_mesh(&target) != moved
            { return Err(format!("跨 GLB 拖放、撤销或重做未同步两份草稿，当前阶段 {stage:?}")); }
            let applied = session.revision;
            // 复用真实拖放和场景文档历史。重做后再次撤销，后续新建目录继续检查原始归属。
            let action = if moved { EditorAction::Undo } else { EditorAction::Redo };
            if *stage != Stage::MeshReset && !press_scene_history(world, action, pulse) { return Ok(false); }
            *revision = applied;
            match *stage {
                Stage::MeshMoved => Stage::MeshRestored,
                Stage::MeshRestored => Stage::MeshRedone,
                Stage::MeshRedone => Stage::MeshReset,
                _ => Stage::Menu(SourceFolder, 0),
            }
        }
        Stage::ExpandSource(frame) => {
            let Some(row) = model_row(world) else { return Ok(false); };
            let arrow = row_arrow(world, row)?;
            match click_control(world, arrow, frame)? {
                Some(frame) => Stage::ExpandSource(frame),
                None => Stage::Menu(RemoveSourceFolder, 0),
            }
        }
        Stage::Mode(mode) => {
            // 普通选择模式会同步派生选集，覆盖曾使右键删除丢失的真实调度顺序。
            if world.resource::<ViewportModeState>().mode != mode {
                *pulse = Some(modes::validation_press_mode(world, mode)?);
                return Ok(false);
            }
            if mode == ViewportMode::Select { Stage::Menu(RemoveGlb, 0) } else { Stage::SelectParent(0) }
        }
        Stage::Undo(case) => {
            if case != NewSourceCuboid && case.node(world, cube).is_some() { return Ok(false); }
            if !press_scene_history(world, EditorAction::Undo, pulse) { return Ok(false); }
            Stage::Restored(case)
        }
        Stage::Restored(case) => {
            let session = world.resource::<EditorAuthoringSession>();
            if session.revision == *revision { return Ok(false); }
            let draft = session.draft.as_ref().ok_or("撤销后缺少场景草稿")?;
            let restored = match case {
                RemoveEmptyFolder => draft.object_folders.parent(CREATED_CHILD) == Some(RENAMED_FOLDER),
                RemoveGlb => draft.placements.placements.iter().any(|item| item.editor.name == ROOT_GLB && item.editor.group.is_empty()),
                RemoveCube => draft.placements.placements.iter().any(|item| item.id == cube && item.asset_target.is_builtin()),
                NewSourceCuboid => draft.source_glb_edits.version(ASSET_PATH).is_none_or(|version|
                    !version.file.meshes.iter().any(|node| node.mesh_index.is_some() && node.mesh_name.starts_with("立方体"))),
                _ => false,
            };
            if !restored || session.revision != revision.wrapping_add(1) {
                return Err(format!("撤销操作未恢复该行：{case:?}"));
            }
            if case.node(world, cube).is_none() { return Ok(false); }
            *revision = world.resource::<EditorAuthoringSession>().revision;
            match case {
                RemoveEmptyFolder => Stage::Mode(ViewportMode::Select),
                RemoveGlb => Stage::Menu(RemoveCube, 0),
                RemoveCube => Stage::Menu(NewMainPlane, 0),
                _ => Stage::Menu(NewMotion, 0),
            }
        }
        Stage::MotionLayout => {
            let Some(row) = RemoveMotion.node(world, cube) else { return Ok(false); };
            let Some(cube) = scene_row(world, cube, false) else { return Ok(false); };
            let Some(animation_icon) = row_icon(world, row, "icons/editor/tree_animation.png") else { return Ok(false); };
            let Some(cube_icon) = row_icon(world, cube, super::OBJECT_ICON) else { return Ok(false); };
            let x = |entity| world.get::<UiGlobalTransform>(entity).unwrap().translation.x;
            if (x(animation_icon) - x(cube_icon)).abs() >= 1.1 {
                return Err("同级场景动画和内嵌网格图标应对齐".into());
            }
            request_screenshot(world, "scene-tree-animation-alignment.png")?;
            Stage::MotionScreenshot
        }
        Stage::MotionScreenshot => {
            let Some(result) = world.get_resource_mut::<StartupScreenshot>().and_then(|mut task| check_ready(&mut task.0))
            else { return Ok(false); };
            result?;
            world.remove_resource::<StartupScreenshot>();
            Stage::Menu(RemoveMotion, 0)
        }
        Stage::SelectParent(frame) => {
            let Some(row) = folder_row(world, RENAMED_FOLDER) else { return Ok(false); };
            if let Some(next) = click_control(world, row, frame)? {
                Stage::SelectParent(next)
            } else {
                return if world.resource::<EditorGltfBrowserState>().selected_group.as_deref() == Some(RENAMED_FOLDER) {
                    Ok(true)
                } else {
                    Err("删除验证结束后未恢复父文件夹选择".into())
                };
            }
        }
    };
    Ok(false)
}

fn ready_picker(world: &World) -> Option<(u64, PathBuf)> {
    let state = world.resource::<FileManagerState>();
    let window = state.windows.iter().find(|window| {
        !window.loading && state.focused == Some(window.id) && state.glb_picker_open(window.id)
    })?;
    Some((window.id, window.directory()?.to_path_buf()))
}

pub(super) fn picker_row(world: &mut World, id: u64, path: &str) -> Option<Entity> {
    world.query::<(Entity, &FileRow)>().iter(world).find_map(|(entity, row)| {
        (row.window == id && row.path.as_ref().is_some_and(|source| source.ends_with(path))
            && ui_visible(world, entity)).then_some(entity)
    })
}
