//! 清单读取原作者发布的快照，绝不根据队列标签、dirty 或任务消失猜测写盘成功。
use super::{snapshot, types::SaveTarget};
use crate::{authoring::save, ui::asset_preview::{animation, documents}};
use bevy::prelude::*;
use feathrise_editor_domain_api::project_save::{
    ProjectSaveReport, SaveDocument, SaveFile, SaveKind, SaveOwner, SavePlan, SavePlanRequest,
    SaveScope, SaveTargets, SaveWatch,
};
use feathrise_scene_content::{
    BUILDING_PRESET_CATALOG_ASSET_PATH, SURFACE_PRESET_CATALOG_ASSET_PATH,
    VEGETATION_PRESET_CATALOG_ASSET_PATH, WATER_PRESET_CATALOG_ASSET_PATH,
};

pub(super) fn planned(world: &World, target: &SaveTarget) -> std::sync::Arc<[SaveFile]> {
    use SaveTarget::*;
    let (id, name, relative, reason) = match target {
        Documents => return documents::project_close::planned_files(world, None).into(),
        Animation(path) => return animation::project_close::planned_files(world, Some(path)).into(),
        Scene(map) => return save::planned_files(world, Some(map)),
        GlobalEnvironment => return save::planned_files(world, None),
        Surface(id) => (id, "surface", SURFACE_PRESET_CATALOG_ASSET_PATH, "地表预设目录"),
        Vegetation(id) => (id, "vegetation", VEGETATION_PRESET_CATALOG_ASSET_PATH, "植被预设目录"),
        Water(id) => (id, "water", WATER_PRESET_CATALOG_ASSET_PATH, "水体预设目录"),
        Building(id) => (id, "building", BUILDING_PRESET_CATALOG_ASSET_PATH, "建筑预设目录"),
        Domain(domain, id) => return feathrise_editor_domain_api::project_save::author(world, domain)
            .ok().and_then(|author| author.files)
            .map_or_else(Vec::new, |files| (files.planned)(world, *id)).into(),
    };
    // 计划沿用每个预设作者原事务冻结的目录基线，标签编号只标识作者实例。
    let revision = match target {
        Surface(_) => world.get_resource::<feathrise_scene_content::SurfacePresetRegistry>().map(|r| r.revision),
        Vegetation(_) => world.get_resource::<feathrise_scene_content::VegetationPresetRegistry>().map(|r| r.revision),
        Water(_) => world.get_resource::<feathrise_scene_content::WaterPresetRegistry>().map(|r| r.revision),
        Building(_) => world.get_resource::<feathrise_scene_content::BuildingPresetRegistry>().map(|r| r.revision),
        _ => None,
    }.unwrap_or_default();
    let document = SaveDocument {
        kind: SaveKind::Preset(name), key: id.to_string().into(),
        owner: SaveOwner::Generation(*id), revision, ticket: 0,
    };
    std::sync::Arc::from([SaveFile::planned(document,
        feathrise_editor_core::workspace_asset_root().join(relative), reason)])
}

#[derive(Default)]
pub(super) struct Capture {
    text: SaveWatch,
    animation: SaveWatch,
    scene: SaveWatch,
    global: SaveWatch,
    presets: [SaveWatch; 4],
    authors: std::collections::HashMap<&'static str, SaveWatch>,
    open: bool,
    revision: u64,
    waiting: bool,
    inventory: bool,
    queue_active: bool,
}

pub(super) fn refresh(world: &mut World, mut capture: Local<Capture>) {
    // 只比较固定数量的 Arc，不遍历文档或重建清单。旧请求后续的采用更新原行。
    let mut events = Vec::new();
    let revision = world.resource_scope(|world, mut report: Mut<ProjectSaveReport>| {
        let before = report.revision();
        let projection = report.bypass_change_detection();
        let mut observe = |watch: &mut SaveWatch, scope, rows: &std::sync::Arc<[SaveFile]>| {
            events.extend(projection.observe(watch, scope, rows));
        };
        if let Some(rows) = documents::project_close::latest_files(world) {
            let scope = if documents::project_close::latest_is_batch(world) {
                SaveScope::Documents
            } else { SaveScope::Current };
            observe(&mut capture.text, scope, rows);
        }
        if let Some(rows) = animation::project_close::latest_files(world) {
            observe(&mut capture.animation, SaveScope::Current, rows);
        }
        if let Some(source) = world.get_resource::<save::SceneSaveReport>() {
            // 单独天体保存不等场景交接。先观察较早受理的一侧，迟到采用仍只替换原请求。
            let slots = &mut *capture;
            let mut channels = [
                (source.scene_files(), &mut slots.scene),
                (source.global_files(), &mut slots.global),
            ];
            channels.sort_unstable_by_key(|(latest, _)| latest.map(|(generation, _)| generation));
            for (latest, watch) in channels {
                if let Some((generation, rows)) = latest {
                    watch.bind_generation(generation);
                    observe(watch, SaveScope::Current, rows);
                }
            }
        }
        for (index, kind) in ["surface", "water", "vegetation", "building"].iter().enumerate() {
            if let Some(rows) = crate::ui::preset_workspace::files_for(world, kind) {
                observe(&mut capture.presets[index], SaveScope::Current, rows);
            }
        }
        if let Some(authors) = world.get_resource::<super::ProjectAuthorAdapters>() {
            for author in authors.entries() {
                if let Some(rows) = author.files.and_then(|files| (files.latest)(world)) {
                    observe(capture.authors.entry(author.domain).or_default(), SaveScope::Current, rows);
                }
            }
        }
        if report.revision() != before { report.set_changed(); }
        report.revision()
    });
    if !events.is_empty() { world.write_message_batch(events); }
    let request = world.resource::<SavePlanRequest>();
    let open = request.closing || request.details;
    let in_queue = world.resource::<ProjectSaveReport>().in_queue();
    let mut changed = capture.open != open || capture.revision != revision || capture.queue_active != in_queue;
    capture.queue_active = in_queue;
    capture.revision = revision;
    capture.open = open;
    // 工程队列从受理起独占同一预检槽。期间查看或收起详情不会取消它的计划。
    if in_queue {
        if open && changed { publish_plan(world, &mut capture, false); }
        return;
    }
    if !open {
        if world.contains_resource::<SavePlan>() || changed {
            save::request_plans(world, &[]);
            world.remove_resource::<SavePlan>();
        }
        if capture.waiting { capture.waiting = save::poll_plans(world); }
        return;
    }
    let current = request.current.as_ref();
    // 宿主可在不切标签时通知草稿变化。GLB 则沿用前一步按 draft_revision 更新的
    // 盘点，含临时姿态、撤销与同路径换代；分帧收集中只在完成后再发布。
    changed |= world.is_resource_changed::<SavePlanRequest>()
        || (!capture.inventory && world.is_resource_changed::<super::AnimationCloseInventory>())
        || world.get_resource::<SavePlan>().is_none_or(|plan|
            plan.current.as_ref() != current || plan.revision != request.revision);
    if capture.inventory {
        let mut snapshot = super::ProjectCloseSnapshot::default();
        animation::project_close::collect(world, &mut snapshot);
        changed |= !snapshot.animation_inventory_pending;
    }
    if capture.waiting {
        capture.waiting = save::poll_plans(world);
        if !capture.waiting && !changed {
            publish_plan(world, &mut capture, false);
            return;
        }
    }
    if changed { publish_plan(world, &mut capture, true); }
}

fn publish_plan(world: &mut World, capture: &mut Capture, request: bool) {
    let (snapshot, items) = snapshot::collect(world);
    if request {
        let maps = items.iter().filter_map(|item| match &item.target {
            SaveTarget::Scene(map) => Some(map.clone()),
            _ => None,
        }).collect::<Vec<_>>();
        save::request_plans(world, &maps);
        capture.waiting = save::poll_plans(world);
    }
    capture.inventory = snapshot.animation_inventory_pending;
    let mut plan = SavePlan {
        revision: world.resource::<SavePlanRequest>().revision,
        current: world.resource::<SavePlanRequest>().current.clone(),
        animation: snapshot.unsaved.animation().cloned(),
        pending: capture.inventory || if request { capture.waiting }
            else { world.resource::<ProjectSaveReport>().preparing() },
        blocked: snapshot.blocked.or(snapshot.pending),
        ..default()
    };
    // 文本表单也可能尚未提交。沿用文档的阻塞原因，不能将其标成计划写入。
    plan.before = documents::project_close::planned_files(world, None);
    if world.get_resource::<documents::DocumentState>().is_some_and(|state| state.rules_form_input.is_some()) {
        plan.other_drafts.push(documents::project_close::RULES_FORM.into());
    }
    // 同一队列的首张场景可能已保存全局，后续场景仍复用冻结的联合计划和关联文件。
    let mut global = !world.get_resource::<crate::authoring::GlobalEnvironmentAuthoringState>()
        .is_some_and(|state| state.dirty);
    for item in &items {
        if matches!(item.target, SaveTarget::Documents) { continue; }
        let targets = planned(world, &item.target);
        if targets.is_empty() && matches!(item.target, SaveTarget::Domain(..)) {
            plan.other_drafts.push(item.label.clone());
        }
        plan.after.push(SaveTargets::new(targets, &mut global));
    }
    world.insert_resource(plan);
}

#[test]
fn open_save_plan_tracks_an_unkeyed_pose_without_moving_history() {
    use feathrise_editor_animation_model::{
        data::tests::test_document, resources::{AnimationEditorState, Session}, types::PoseProperty,
    };
    let mut app = App::new();
    super::install(&mut app);
    let mut state = AnimationEditorState::default();
    let path = std::path::PathBuf::from("pose.glb");
    state.sessions.insert(path.clone(), Session::new(test_document()));
    app.insert_resource(state);
    app.world_mut().resource_mut::<SavePlanRequest>().details = true;
    app.update();
    assert!(app.world().resource::<SavePlan>().is_empty());
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.sessions.get_mut(&path).unwrap();
        assert!(session.set_pose(0, Transform::from_xyz(2., 0., 0.), PoseProperty::Translation));
        assert_eq!(session.cursor, 0);
    }
    app.update();
    let plan = app.world().resource::<SavePlan>();
    assert!(plan.blocked.is_some());
    assert_eq!(plan.get(0).unwrap().document.key, path);
    let page = crate::standalone::save_file_page(
        feathrise_editor_ui::localization::EditorLocale::English, Some(plan), None, 0, false);
    assert!(page.contains("The pose in pose.glb has no keyframe.") && page.contains("reset the pose before saving"), "{page}");
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.get_mut(&path).unwrap().pose = None;
    app.update();
    assert!(app.world().resource::<SavePlan>().is_empty());
}
