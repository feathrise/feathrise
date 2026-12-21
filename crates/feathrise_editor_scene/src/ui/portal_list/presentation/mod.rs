//! 只在这里读取场景私有会话，控件创建、布局和交互由传送点插件负责。
use bevy::prelude::*;
use feathrise_editor_scene_model::portals::{PortalLists, PortalRowCaption, components::*};
use feathrise_scene_content::{SceneContentRegistry, SceneId, SceneManifestAsset, ScenePortalTarget, ScenePortalsAsset};
use crate::{authoring::EditorAuthoringSession, resources::{SceneBrowserState, SceneEditorState}};
use super::{
    helpers::{PortalDisplayContext, TargetPortalDocuments, selected_target_scene, target_portal_documents},
    navigation::PortalSidebarNavigation,
};

#[derive(PartialEq, Eq)]
pub(crate) struct PortalListSignature {
    visible: bool,
    current: Option<SceneId>,
    target: Option<SceneId>,
    portal_revision: u64,
    catalog_revision: u64,
    selected: Option<String>,
    endpoint: Option<ScenePortalTarget>,
}

pub(crate) fn prepare_portal_lists(
    editor: Res<SceneEditorState>,
    navigation: PortalSidebarNavigation,
    browser: Res<SceneBrowserState>,
    session: Res<EditorAuthoringSession>,
    registry: Option<Res<SceneContentRegistry>>,
    manifests: Res<Assets<SceneManifestAsset>>,
    portal_assets: Res<Assets<ScenePortalsAsset>>,
    mut previous: Local<Option<PortalListSignature>>,
    mut lists: ResMut<PortalLists>,
) {
    let signature = PortalListSignature {
        visible: navigation.visible(&editor),
        current: session.draft.as_ref().map(|draft| draft.scene_id.clone()),
        target: selected_target_scene(&browser).cloned(),
        portal_revision: session.portal_revision,
        catalog_revision: registry.as_ref().map_or(0, |registry| registry.revision),
        selected: editor.selected_current_portal_id.clone(),
        endpoint: editor.portal_target.clone(),
    };
    if previous.as_ref() == Some(&signature) && !manifests.is_changed() && !portal_assets.is_changed() {
        return;
    }
    let visible = signature.visible;
    *previous = Some(signature);
    if !visible {
        if lists.visible { lists.visible = false; }
        return;
    }
    let current_count = session.draft.as_ref().map_or(0, |draft| draft.portals.portals.len());
    let current_title = session.draft.as_ref().map_or_else(
        || "当前场景传送点 · 等待作者数据".to_owned(),
        |draft| format!("当前场景 · {} · {current_count}项", draft.manifest.display_name),
    );
    let target_scene_id = selected_target_scene(&browser).cloned(); // 冻结场景树目标，避免后续格式化重复解析。
    let documents = target_scene_id.as_ref().map(|scene_id| {
        target_portal_documents(
            scene_id,              // 只解析场景树高亮的一个场景。
            &session,            // 同图优先读取未保存草稿。
            registry.as_deref(), // 其他场景从正式目录句柄读取。
            &manifests,          // 默认出生点来自清单。
            &portal_assets,      // 具体落点来自传送图。
        )
    });
    let display_context = PortalDisplayContext::new(&session, registry.as_deref(), &manifests); // 本次刷新统一从目标清单派生“前往{场景名}”。
    let total = match documents.as_ref() {
        Some(TargetPortalDocuments::Ready { portals, .. }) => portals.portals.len() + 1, // 默认出生点始终是首项。
        Some(TargetPortalDocuments::Loading | TargetPortalDocuments::Missing) | None => 0, // 半套资产不提供可点击行。
    };
    let target_title = match (target_scene_id.as_ref(), documents.as_ref()) {
            (None, _) => "目标场景落点 · 请在场景页高亮场景".to_owned(),
            (Some(_), Some(TargetPortalDocuments::Loading)) => {
                "目标场景 · 资产加载中".to_owned() // 清单名称未Ready时不把SceneId冒充场景名。
            }
            (Some(_), Some(TargetPortalDocuments::Missing)) | (Some(_), None) => {
                "目标场景 · 数据不可用".to_owned() // 身份损坏状态不暴露内部SceneId。
            }
            (Some(_), Some(TargetPortalDocuments::Ready { manifest, .. })) => {
                format!("目标场景 · {} · {total}项", manifest.display_name)
            }
        }; // 标题明确场景树选择和资产完整状态。
    let summary = match (
        target_scene_id.as_ref(),
        documents.as_ref(),
        editor.portal_target.as_ref(),
    ) {
        (None, _, _) => "传送关系：先在场景页高亮目标场景，再选择目标落点".to_owned(),
        (Some(_), Some(TargetPortalDocuments::Loading), _) => {
            "传送关系：目标场景落点资产加载中".to_owned() // 名称尚未Ready时也不回退显示MAP-*。
        }
        (Some(_), Some(TargetPortalDocuments::Missing) | None, _) => {
            "传送关系：目标场景数据不可用".to_owned() // 损坏引用给出状态语义而不是内部ID。
        }
        (Some(scene_id), Some(TargetPortalDocuments::Ready { manifest, portals }), Some(target))
            if target.scene_id == *scene_id =>
        {
            format!(
                "新传送点：中央点击位置 → {} / {}",
                manifest.display_name, // 当前选择摘要只保留作者能直接理解的场景名称。
                display_context.target_endpoint_label(target, portals), // 端点名称支持作者自定义区域语义。
            )
        }
        (Some(_), Some(TargetPortalDocuments::Ready { manifest, .. }), _) => {
            format!(
                "新点目标：已选场景{}；请在上方选择落点",
                manifest.display_name, // 标题已经提供场景上下文，不重复SceneId制造噪音。
            )
        }
    };
    *lists = PortalLists { visible, current_count, target_count: total, current_title, target_title, summary };
}

/// 插件先按本帧预算补齐新的槽位。这里只给实际存在的行绑定草稿身份。
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn bind_portal_rows(
    lists: Res<PortalLists>,
    editor: Res<SceneEditorState>,
    browser: Res<SceneBrowserState>,
    session: Res<EditorAuthoringSession>,
    registry: Option<Res<SceneContentRegistry>>,
    manifests: Res<Assets<SceneManifestAsset>>,
    assets: Res<Assets<ScenePortalsAsset>>,
    added: Query<(), Or<(Added<SceneEditorCurrentPortalRowText>, Added<SceneEditorTargetPortalRowText>)>>,
    mut current: Query<(&mut SceneEditorCurrentPortalRow, &mut PortalRowCaption), Without<SceneEditorTargetPortalRow>>,
    mut targets: Query<(&mut SceneEditorTargetPortalRow, &mut PortalRowCaption), Without<SceneEditorCurrentPortalRow>>,
) {
    if !lists.visible || (!lists.is_changed() && added.is_empty()) { return; }
    let display = PortalDisplayContext::new(&session, registry.as_deref(), &manifests);
    for (mut row, mut caption) in &mut current {
        if !lists.is_changed() && !caption.is_added() { continue; }
        let portal = session.draft.as_ref().and_then(|draft| draft.portals.portals.get(row.slot));
        row.portal_id = portal.map(|portal| portal.id.clone());
        caption.text = portal.map(|portal| format!("◇ {}", display.portal_label(portal)));
        caption.selected = row.portal_id.is_some() && row.portal_id == editor.selected_current_portal_id;
    }
    let ready = selected_target_scene(&browser).and_then(|scene_id| {
        match target_portal_documents(scene_id, &session, registry.as_deref(), &manifests, &assets) {
            TargetPortalDocuments::Ready { portals, .. } => Some((scene_id, portals)),
            _ => None,
        }
    });
    for (mut row, mut caption) in &mut targets {
        if !lists.is_changed() && !caption.is_added() { continue; }
        let endpoint = ready.and_then(|(scene, portals)| {
            if row.slot == 0 {
                return Some((ScenePortalTarget::default_spawn(scene.clone()), "◎ 默认落点（原点贴地）".to_owned()));
            }
            let portal = portals.portals.get(row.slot - 1)?;
            Some((ScenePortalTarget::portal(scene.clone(), portal.id.clone()), format!("◇ {}", display.portal_label(portal))))
        });
        (row.target, caption.text) = endpoint.unzip();
        caption.selected = row.target.is_some() && row.target == editor.portal_target;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::AssetPlugin;
    use crate::types::EditorTool;
    use feathrise_editor_scene_model::portals::{PortalListsPrepared, PortalRowsBound};

    #[test]
    fn portal_presentation_queries_are_disjoint_in_a_real_schedule() {
        let mut app = App::new();
        feathrise_editor_portals::install_lists_for_test(&mut app);
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .insert_resource(SceneEditorState { open: true, tool: EditorTool::Portal, ..default() })
            .init_resource::<SceneBrowserState>()
            .init_resource::<EditorAuthoringSession>()
            .init_asset::<SceneManifestAsset>()
            .init_asset::<ScenePortalsAsset>()
            .init_asset::<Font>()
            .add_systems(Update, (
                prepare_portal_lists.in_set(PortalListsPrepared),
                bind_portal_rows.in_set(PortalRowsBound),
            ));
        let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
        let scene_id = draft.scene_id.clone();
        // 地形夹具初始没有传送点。加入一个未保存的同图引用，同时验证两列和默认落点。
        draft.portals.portals.push(feathrise_scene_content::ScenePortalRecord {
            id: "portal".into(), label: "测试入口".into(), label_customized: true,
            position: [1., 0., 1.], arrival: [2., 0., 2.],
            target: ScenePortalTarget::default_spawn(scene_id.clone()),
            terrain_binding: None, arrival_terrain_binding: None,
            color_srgba: [1.; 4], arrow_degrees: 0.,
        });
        let world = app.world_mut();
        world.resource_mut::<SceneBrowserState>().select_only(Some(crate::types::SceneBrowserItem::Scene(scene_id.clone())));
        world.resource_mut::<EditorAuthoringSession>().draft = Some(draft);
        let panel = world.spawn((SceneEditorPortalSelectionPanel, Node::default())).id();
        world.spawn((SceneEditorCurrentPortalList, Node::default()));
        world.spawn((SceneEditorTargetPortalList, Node::default()));
        app.update();
        assert_eq!(app.world().get::<Node>(panel).unwrap().display, Display::Flex);
        let world = app.world_mut();
        let current = world.query::<(&SceneEditorCurrentPortalRow, &Node)>().single(world).unwrap();
        assert_eq!(current.0.portal_id.as_deref(), Some("portal"));
        assert_eq!(current.1.display, Display::Flex);
        let targets: Vec<_> = world.query::<&SceneEditorTargetPortalRow>().iter(world)
            .map(|row| (row.slot, row.target.clone())).collect();
        assert_eq!(targets.len(), 2);
        assert!(targets.contains(&(0, Some(ScenePortalTarget::default_spawn(scene_id.clone())))));
        assert!(targets.contains(&(1, Some(ScenePortalTarget::portal(scene_id, "portal".to_owned())))));
        // 同图未保存的删除必须在同一帧更新源点和落点。默认落点仍可选择。
        let mut session = world.resource_mut::<EditorAuthoringSession>();
        session.draft.as_mut().unwrap().portals.portals.clear();
        session.portal_revision += 1;
        app.update();
        let world = app.world_mut();
        assert_eq!(world.query::<&SceneEditorCurrentPortalRow>().iter(world).count(), 0);
        assert_eq!(world.query::<&SceneEditorTargetPortalRow>().single(world).unwrap().slot, 0);
        world.resource_mut::<SceneEditorState>().open = false;
        app.update();
        assert_eq!(app.world().get::<Node>(panel).unwrap().display, Display::None);
    }
}
