//! 验证后台编辑、拖动重排与触发规则绑定，不替换真实工作台交互验收。
use super::model::*;
use super::{CinematicPlugin, DocumentContext, DocumentState, SceneEditorSystemSet, SceneInputs, TimelineViewInputSet};
use bevy::{input_focus::InputFocus, prelude::*};
use feathrise_cinematic::{CameraKey, Cinematic, RepeatPolicy};
use feathrise_editor_core::{PresetWorkspaceState, viewport::SceneEditorCamera};
use feathrise_editor_documents_model::session::{
    DocumentNotice, cinematic::{CinematicPreview, SceneCinematic, components::Action},
    history::validation_lengths, rules::StageBoundRule, testing::Fixture,
};
use feathrise_editor_scene_model::sidebars::SceneEditorSidebarState;
use feathrise_editor_ui::{
    EditorButtonClick, animation_timeline::panel::{Command as Input, Host, PanelInput, PanelState, RowId},
};
use feathrise_scene_content::SceneId;
use std::sync::Arc;

fn motion(lane: Lane, target: &str, time: &str, position: &str) -> Edit {
    Edit::Set {
        lane,
        kind: Kind::Pose,
        replace: None,
        camera: None,
        form: Form {
            target: target.into(),
            at: time.into(),
            position: position.into(),
            ..Default::default()
        },
    }
}

#[test]
fn author_edits_preserve_policy_identity_interpolation_and_disk_newlines() {
    let mut original = Cinematic::new("cut_gate", "门前相遇");
    original.repeat = RepeatPolicy::OncePerSave;
    let original: Arc<str> = serde_json::to_string(&original).unwrap().into();
    let first = prepare(
        original.clone(),
        Some(motion(Lane::Object, "gate", "0", "0, 1, 0")),
        true,
    )
    .unwrap();
    let (source, pages) = first.text.unwrap();
    assert!(pages.iter().any(|page| page.contains("\r\n")));
    let next = prepare(
        source.clone(),
        Some(motion(Lane::Object, "gate", "2", "4, 1, 0")),
        true,
    )
    .unwrap();
    let f = &next.timeline.film;
    assert_eq!(f.id, "cut_gate");
    assert!(matches!(f.repeat, RepeatPolicy::OncePerSave));
    assert_eq!(next.timeline.lanes[Lane::Object.index()].len(), 2);
    assert_eq!(
        f.sample(1.).objects[0].pose.unwrap().translation,
        [2., 1., 0.]
    );
    assert!(
        prepare(
            source.clone(),
            Some(motion(Lane::Object, "gate", "0", "7, 0, 0")),
            true
        )
        .is_err()
    );
    assert_eq!(
        Cinematic::from_slice(source.as_bytes()).unwrap().objects[0]
            .keys
            .len(),
        1
    );
    assert!(
        Cinematic::from_slice(original.as_bytes())
            .unwrap()
            .objects
            .is_empty()
    );
}

#[test]
fn moving_a_camera_key_selects_its_new_index_and_rejects_duplicate_time() {
    let mut film = Cinematic::new("cut_gate", "门前相遇");
    film.camera = [0., 2., 4.]
        .map(|time| CameraKey {
            time,
            pose: Default::default(),
            fov_y_degrees: 40. + time,
            smooth: false,
        })
        .to_vec();
    let source: Arc<str> = serde_json::to_string(&film).unwrap().into();
    let edit = |time| Some(Edit::Move { item: Item::Camera(2), time });
    let prepared = prepare(source.clone(), edit(1.), false).unwrap();

    assert_eq!(prepared.moved, Some((Lane::Camera, 1, Item::Camera(1))));
    let keys = &prepared.timeline.film.camera;
    assert_eq!(keys.iter().map(|key| key.time).collect::<Vec<_>>(), [0., 1., 2.]);
    assert_eq!(keys[1].fov_y_degrees, 44.);
    assert_eq!(decode(&prepared.text.unwrap().0).unwrap().camera[1].time, 1.);
    assert!(prepare(source, edit(2.), false).is_err());
}

#[test]
fn binding_uses_the_stable_id_preserves_existing_rules_and_prevents_duplicates() {
    let source = r#"{"version":1,"variables":{"count":{"default":0}},"rules":[{"id":"existing","when":{"event":"quest.completed"},"actions":[{"set":"count","value":1}]}]}"#;
    let pages = [Arc::from(source)];
    let saved = super::binding::insert(source, &pages, "location.entered", "east_gate", "cut_gate").unwrap();
    let result: serde_json::Value = serde_json::from_str(&saved.source).unwrap();
    assert_eq!(saved.index, 1);
    assert_eq!(result["variables"]["count"]["default"], 0);
    assert_eq!(result["rules"][0]["id"], "existing");
    assert_eq!(
        result["rules"][saved.index]["actions"][0]["target"],
        "cut_gate"
    );
    assert!(
        super::binding::insert(
            &saved.source,
            &saved.pages,
            "location.entered",
            "east_gate",
            "cut_gate"
        )
        .is_err()
    );
}

#[test]
fn binding_preserves_mixed_newlines_and_unedited_rule_lexemes_across_pages() {
    let first = "{\r\n  \"version\":1,\n  \"variables\":{\"z\":{\"default\":1.000e+0}},\r\n";
    let second = "  \"rules\":[]\n}\r\n";
    let source = format!("{first}{second}").replace("\r\n", "\n");
    let pages = [Arc::from(first), Arc::from(second)];
    let saved = super::binding::insert(&source, &pages, "quest.completed", "", "cut_gate").unwrap();
    let disk = &saved.pages[0];
    assert!(disk.starts_with(first) && disk.ends_with("\n}\r\n"));
    assert_eq!(&*saved.source, disk.replace("\r\n", "\n"));
    assert!(super::binding::insert(&saved.source, &saved.pages, "quest.completed", "", "cut_gate").is_err());
}

const FILM: &str = "开场.cinematic.json";

/// 真实文件、演出插件和时间轴消息。无窗口夹具只省略指针命中和 GPU 回读。
fn workbench(fixture: &Fixture) -> (App, Entity) {
    let scene = SceneId::parse("M1-SAMPLE").unwrap();
    let mut film = Cinematic::new("opening", "开场");
    film.camera = [0., 3.].map(|time| CameraKey {
        time,
        pose: feathrise_cinematic::Pose { translation: [time, 0., 0.], ..default() },
        fov_y_degrees: 40.,
        smooth: false,
    }).to_vec();
    fixture.write_at(FILM, serde_json::to_vec(&film).unwrap());
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), CinematicPlugin))
        .init_resource::<InputFocus>()
        .init_resource::<PresetWorkspaceState>()
        .init_resource::<SceneEditorSidebarState>()
        .add_message::<DocumentNotice>()
        .add_message::<StageBoundRule>()
        .add_message::<PanelInput>()
        .insert_resource(DocumentContext { open: true, selected_scene_id: Some(scene.clone()), ..default() })
        .insert_resource(DocumentState {
            root: fixture.root.clone(), active: Some(FILM.into()),
            cinematic: Some(SceneCinematic { scene, path: FILM.into() }),
            documents: vec![fixture.document_at(FILM)], ..default()
        })
        .configure_sets(Update, (SceneEditorSystemSet::Input, SceneEditorSystemSet::Tasks,
            SceneEditorSystemSet::Presentation).chain())
        .configure_sets(Update, (TimelineViewInputSet::Prepare, TimelineViewInputSet::Apply).chain());
    let panel = app.world_mut().spawn((Host::Cinematic, PanelState::default())).id();
    wait(&mut app, |world| world.get::<PanelState>(panel).unwrap().editable);
    (app, panel)
}

fn wait(app: &mut App, ready: impl Fn(&World) -> bool) {
    let started = std::time::Instant::now();
    loop {
        app.update();
        if ready(app.world()) { return; }
        assert!(started.elapsed().as_secs() < 10, "等待演出后台回执超时");
        std::thread::yield_now();
    }
}

#[test]
fn timeline_drag_uses_one_history_entry_and_rejects_stale_input() {
    let fixture = Fixture::new();
    let (mut app, panel) = workbench(&fixture);
    let file = fixture.root.join(FILM);
    let original = std::fs::read(&file).unwrap();
    let identity = app.world().get::<PanelState>(panel).unwrap().identity.unwrap();
    let input = |command| PanelInput { host: Host::Cinematic, identity, command };
    app.world_mut().write_message(input(Input::PickKey {
        row: RowId::Track(Lane::Camera.index()), index: 1, time: 3., additive: false,
    }));
    app.world_mut().write_message(input(Input::PreviewMove(Some(-1.))));
    app.update();
    assert_eq!(app.world().get::<PanelState>(panel).unwrap().position, 2.);
    assert!(!app.world().resource::<DocumentState>().current().unwrap().dirty());

    app.world_mut().write_message(input(Input::MoveKeys(-1.)));
    wait(&mut app, |world| world.get::<PanelState>(panel).unwrap().identity.is_some_and(|id| id != identity));
    let mut docs = app.world_mut().resource_mut::<DocumentState>();
    let doc = docs.current_mut().unwrap();
    assert_eq!(decode(&doc.source).unwrap().camera[1].time, 2.);
    assert_eq!(validation_lengths(&doc.history), (1, 0));
    assert!(doc.travel(false).is_some() && !doc.dirty());
    assert_eq!(doc.source.as_bytes(), original);
    assert!(doc.travel(true).is_some() && doc.dirty());
    assert_eq!(decode(&doc.source).unwrap().camera[1].time, 2.);
    assert_eq!(std::fs::read(file).unwrap(), original);

    wait(&mut app, |world| world.get::<PanelState>(panel).unwrap().editable);
    let before = app.world().get::<PanelState>(panel).unwrap().position;
    app.world_mut().write_message(input(Input::Seek(4.)));
    app.update();
    assert_eq!(app.world().get::<PanelState>(panel).unwrap().position, before);
}

#[test]
fn seeking_preserves_free_camera_and_leaving_preview_restores_it() {
    let fixture = Fixture::new();
    let (mut app, panel) = workbench(&fixture);
    let original = Transform::from_xyz(11., 2., 3.);
    let camera = app.world_mut().spawn((SceneEditorCamera, original, Projection::Perspective(default()))).id();
    app.world_mut().resource_mut::<SceneInputs>().camera = Some(camera);
    let identity = app.world().get::<PanelState>(panel).unwrap().identity.unwrap();
    app.world_mut().write_message(PanelInput { host: Host::Cinematic, identity, command: Input::Seek(3.) });
    wait(&mut app, |world| world.resource::<CinematicPreview>().sample.as_ref().is_some_and(|s| s.time == 3.));
    assert_eq!(*app.world().get::<Transform>(camera).unwrap(), original);
    assert!(app.world().resource::<CinematicPreview>().active.is_none());
    app.world_mut().spawn((Action::PreviewFrame, EditorButtonClick::triggered()));
    app.update();
    assert_eq!(app.world().get::<Transform>(camera).unwrap().translation.x, 3.);
    assert_eq!(app.world().resource::<CinematicPreview>().active.as_ref().unwrap().time, 3.);
    app.world_mut().spawn((Action::Stop, EditorButtonClick::triggered()));
    app.update();
    assert_eq!(*app.world().get::<Transform>(camera).unwrap(), original);
    assert!(app.world().resource::<CinematicPreview>().sample.is_none());
}

#[test]
fn binding_passes_two_document_versions_without_saving_or_replacing_the_rule_draft() {
    use bevy::text::EditableText;
    use feathrise_editor_documents_model::{
        project_rules::{EMPTY, PATH},
        session::cinematic::components::{Bind, BindingField},
    };
    let fixture = Fixture::new();
    let (mut app, _) = workbench(&fixture);
    fixture.write_at(PATH, EMPTY);
    let mut docs = app.world_mut().resource_mut::<DocumentState>();
    docs.project_root = Some(fixture.root.clone());
    docs.documents.push(fixture.document_at(PATH));
    // 无窗口夹具没有文本系统消费 EditableText::new 排队的光标移动。提供已完成输入的原生文本框。
    for (kind, value) in [(BindingField::Event, "location.entered"), (BindingField::Target, "east_gate")] {
        let mut text = EditableText::default();
        text.editor_mut().set_text(value);
        app.world_mut().spawn((kind, text));
    }
    app.world_mut().spawn((Bind, EditorButtonClick::triggered()));
    wait(&mut app, |world| {
        let notices = world.resource::<Messages<DocumentNotice>>();
        if let Some(error) = notices.iter_current_update_messages().next() {
            panic!("绑定触发规则失败，{}", error.0);
        }
        !world.resource::<Messages<StageBoundRule>>().is_empty()
    });

    let request = app.world_mut().resource_mut::<Messages<StageBoundRule>>().drain().next().unwrap();
    let docs = app.world().resource::<DocumentState>();
    let draft = docs.rules_sidebar_document().unwrap();
    assert!(request.film.matches(docs.current().unwrap()) && request.target.matches(draft));
    let candidate: serde_json::Value = serde_json::from_str(&request.source).unwrap();
    let rule = &candidate["rules"][request.index];
    assert_eq!(rule["when"]["target"], "east_gate");
    assert_eq!(rule["actions"][0]["target"], "opening");
    assert_eq!(draft.source_text(), EMPTY);
    assert_eq!(std::fs::read_to_string(fixture.root.join(PATH)).unwrap(), EMPTY);
}
