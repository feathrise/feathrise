//! 在场景会话中验证插件提供的图层操作和单笔历史。
use super::*;
use feathrise_editor_vegetation::test_support::{authoring, output};
use feathrise_scene_content::SceneVegetationKind;
use std::sync::Arc;

#[test] // Blade与Mesh共用R8作者事务，Clipmap不需要整图GLB高度缓存。
fn clipmap_blade_and_mesh_creation_work_without_height_cache() {
    // 真实作者事务回归。
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121])); // 复用完整场景夹具。
    draft.manifest.terrain.kind = feathrise_scene_content::SceneTerrainKind::SparseClipmap; // 稀疏场景不提供整图高度。
    draft.heights = None; // Blade创建不能再依赖派生GLB缓存。
    draft.vegetation = Some(feathrise_scene_content::SceneVegetationAsset {
        schema_version: feathrise_scene_content::SCENE_SCHEMA_VERSION,
        scene_id: draft.scene_id.clone(),
        layers: vec![output()],
        authoring: Some(authoring()),
    }); // 有效正式层与一对一作者图。
    draft
        .vegetation_author_densities
        .insert("base-grass".to_owned(), Arc::new(vec![0; 4])); // 最小R8作者画布。
    let mut session = EditorAuthoringSession {
        draft: Some(draft),
        ..Default::default()
    }; // 未处于保存状态。
    let mut editor = SceneEditorState::default(); // 未选择预设时应沿用选中作者层。
    assert_eq!(
        vegetation_blank_layer_pixel_count(&editor, &session, None, &feathrise_editor_vegetation::VEGETATION_LAYERS).unwrap(),
        4
    ); // Blade后台分配入口可用。
    apply_vegetation_authoring_action(EditorAction::VegetationAddLayer, &mut editor, &mut session, None, Some(NewLayerCanvas::Blank(vec![0; 4])), Some(&feathrise_editor_vegetation::VEGETATION_LAYERS))
        .unwrap(); // 完整创建并记录撤销。
    let count = session
        .draft
        .as_ref()
        .unwrap()
        .vegetation
        .as_ref()
        .unwrap()
        .authoring
        .as_ref()
        .unwrap()
        .layers
        .len(); // 记录切换正式输出类别前结构。
    let output = &mut session
        .draft
        .as_mut()
        .unwrap()
        .vegetation
        .as_mut()
        .unwrap()
        .layers[0]; // 模拟目录解析后的正式树木输出。
    output.kind = SceneVegetationKind::Mesh;
    output.runtime_profile = Some("hn01_tree".to_owned());
    output.prototype_id = Some(1);
    assert_eq!(
        vegetation_blank_layer_pixel_count(&editor, &session, None, &feathrise_editor_vegetation::VEGETATION_LAYERS).unwrap(),
        4
    ); // Mesh同样只在后台分配R8。
    apply_vegetation_authoring_action(EditorAction::VegetationAddLayer, &mut editor, &mut session, None, Some(NewLayerCanvas::Blank(vec![0; 4])), Some(&feathrise_editor_vegetation::VEGETATION_LAYERS))
        .expect("Clipmap应允许新建Mesh作者层");
    apply_vegetation_authoring_action(
        EditorAction::VegetationDuplicateLayer,
        &mut editor,
        &mut session,
        None,
        None,
        Some(&feathrise_editor_vegetation::VEGETATION_LAYERS),
    )
    .expect("Clipmap应允许复制Mesh作者层");
    assert_eq!(
        session
            .draft
            .as_ref()
            .unwrap()
            .vegetation
            .as_ref()
            .unwrap()
            .authoring
            .as_ref()
            .unwrap()
            .layers
            .len(),
        count + 2
    ); // 两次Mesh事务都完整采用。
    assert_eq!(session.undo.len(), 3); // Blade新建、Mesh新建和Mesh复制分别可撤销。
} // GLB场景能力另由既有用例保持。
