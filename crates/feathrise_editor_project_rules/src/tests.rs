//! 规则表单切换、历史重定位与演出回执的身份检查。
use super::*;
use feathrise_editor_documents_model::project_rules::RulesForm;

#[test]
fn binding_rechecks_both_document_generations_before_staging_the_rule() {
    use feathrise_editor_documents_model::{
        project_rules::{EMPTY, PATH},
        session::{cinematic::SceneCinematic, testing::Fixture},
    };
    let fixture = Fixture::new();
    let movie = "intro.cinematic.json";
    fixture.write_at(movie, "{}");
    fixture.write_at(PATH, EMPTY);
    let film = fixture.document_at(movie);
    let rules = fixture.document_at(PATH);
    let mut docs = DocumentState::default();
    docs.active = Some(movie.into());
    docs.cinematic = Some(SceneCinematic {
        path: movie.into(),
        scene: SceneId("intro".into()),
    });
    docs.sidebar_rules.path = Some(PATH.into());
    docs.documents.extend([film, rules]);
    let mut app = App::new();
    app.insert_resource(docs)
        .init_resource::<Studio>()
        .add_message::<StageBoundRule>()
        .add_message::<ShowBoundRule>()
        .add_message::<DocumentNotice>()
        .add_systems(Update, bind);
    let binding = |world: &World| {
        let docs = world.resource::<DocumentState>();
        StageBoundRule {
            film: cinematic::active(docs).unwrap(),
            target: Identity::of(docs.rules_sidebar_document().unwrap()),
            source: Arc::from("{}"),
            pages: vec![Arc::from("{}")],
            index: 0,
        }
    };
    for index in [0, 1] {
        let request = binding(app.world());
        app.world_mut().resource_mut::<DocumentState>().documents[index].generation += 1;
        app.world_mut().write_message(request);
        app.update();
        let doc = app
            .world()
            .resource::<DocumentState>()
            .rules_sidebar_document()
            .unwrap();
        assert!(!doc.dirty());
    }
    let request = binding(app.world());
    app.world_mut().write_message(request);
    app.update();
    let docs = app.world().resource::<DocumentState>();
    assert!(docs.rules_sidebar_document().unwrap().dirty());
    assert_eq!(docs.sidebar_rules.page.as_ref().unwrap().tab, Tab::Rules);
    assert_eq!(fixture.document_at(PATH).source.as_ref(), EMPTY);
}

fn variable_sheet(source: &str) -> Arc<Sheet> {
    Arc::new(Sheet::new(RulesForm::parse(source).unwrap()))
}

#[test]
fn parked_variable_keeps_its_original_scene_when_the_same_row_exists_elsewhere() {
    let mut studio = Studio {
        sheet: Some(variable_sheet(
            r#"{
            "version": 1,
            "variables": {"score": {"default": 0}},
            "scenes": {
                "alpha": {"variables": {"score": {"default": 1}}},
                "beta": {"variables": {"score": {"default": 2}}}
            }
        }"#,
        )),
        ..default()
    };
    let mut focus = InputFocus::default();
    let page = |scene: Option<&str>| SidebarPage {
        tab: Tab::Variables,
        scene: scene.map(|id| SceneId(id.into())),
    };
    studio.switch_page(page(Some("alpha")), &mut focus);
    studio.editing_item = true;
    studio.form.default_value = "9".into();
    studio.switch_page(page(Some("beta")), &mut focus);
    assert_eq!(studio.form.default_value, "2");
    assert!(!studio.editing_item);
    studio.switch_page(page(None), &mut focus);
    assert_eq!(studio.form.default_value, "0");
    studio.switch_page(page(Some("alpha")), &mut focus);
    assert!(studio.editing_item);
    assert_eq!(studio.form.default_value, "9");
}

#[test]
fn parked_rule_form_never_overwrites_a_neighbor_after_history_moves_its_row() {
    let mut s = Studio {
        sheet: Some(variable_sheet(
            r#"{"version":1,"variables":{"a":{"default":1},"b":{"default":2}}}"#,
        )),
        sel: Selection {
            item: Some(1),
            ..default()
        },
        editing_item: true,
        ..default()
    };
    let mut focus = InputFocus::default();
    s.hydrate();
    s.form.default_value = "3".into();
    let project = |tab| SidebarPage { tab, scene: None };
    s.switch_page(project(Tab::Rules), &mut focus);
    s.sheet = Some(variable_sheet(
        r#"{"version":1,"variables":{"b":{"default":2},"a":{"default":1}}}"#,
    ));
    s.switch_page(project(Tab::Variables), &mut focus);
    assert_eq!(s.sel.item, Some(0));
    assert_eq!((&*s.form.id, &*s.form.default_value), ("b", "3"));

    s.switch_page(project(Tab::Rules), &mut focus);
    s.sheet = Some(variable_sheet(
        r#"{"version":1,"variables":{"a":{"default":1}}}"#,
    ));
    s.switch_page(project(Tab::Variables), &mut focus);
    assert!(s.sel.item.is_none());
    assert_eq!((&*s.form.id, &*s.form.default_value), ("b", "3"));
    assert!(s.notice.contains("原条目已不存在"));
}
