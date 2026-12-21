//! 真实编译后台任务的修订归属、保存基线和原子采用。

use std::sync::Arc;
use crate::authoring::test_support::vegetation_fixture;

#[test]
fn compilation_checks_active_strokes_revisions_and_saved_canvas_pixels() {
    use bevy::{prelude::*, ecs::system::RunSystemOnce};
    use crate::{authoring::{EditorAuthoringSession, VegetationBrushStroke, test_heightfield_draft}, resources::SceneEditorState};
    use super::{VegetationCompileState, start_vegetation_compile, poll_vegetation_compile};
    let _app = App::new().add_plugins(MinimalPlugins);
    #[derive(Clone, Copy, PartialEq)]
    enum Case { Stroke, ChangedSource, Undo, Reload(u8) }
    use Case::*;
    for case in [Stroke, ChangedSource, Undo, Reload(33), Reload(30)] {
        let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
        draft.vegetation = Some(vegetation_fixture(&draft));
        draft.vegetation_author_densities.insert("author".into(), Arc::new(vec![33; 16]));
        // 切换到已保存画布时，只有与正式 R8 不同的结果需要重新保存。
        if let Reload(saved) = case {
            draft.vegetation_densities.insert("grass".into(), Arc::new(vec![saved; 16]));
        }
        // 走真实插件装配，漏装编译器时不能靠测试手工插入函数表掩盖。
        let mut app = App::new();
        app.add_plugins(feathrise_editor_vegetation::VegetationEditorPlugin);
        let world = app.world_mut();
        world.insert_resource(EditorAuthoringSession { draft: Some(draft), vegetation_revision: 1, ..default() });
        world.insert_resource(SceneEditorState::default());
        world.insert_resource(VegetationBrushStroke { active: !matches!(case, Reload(_)), ..default() });
        world.insert_resource(VegetationCompileState::default());
        world.run_system_once(start_vegetation_compile).unwrap();
        assert!(world.resource::<VegetationCompileState>().task.is_some(), "按住也必须提交单飞编译");
        if !matches!(case, Reload(_)) {
            let mut session = world.resource_mut::<EditorAuthoringSession>();
            session.vegetation_revision = 2;
            session.draft.as_mut().unwrap().vegetation_author_densities.insert("author".into(), Arc::new(vec![200; 16]));
            if case == ChangedSource { session.vegetation_structure_revision += 1; }
        }
        if case == Undo { world.resource_mut::<VegetationBrushStroke>().active = false; } // 松笔后的撤销不允许采用旧像素。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while world.resource::<VegetationCompileState>().task.is_some() {
            world.run_system_once(poll_vegetation_compile).unwrap();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let session = world.resource::<EditorAuthoringSession>();
        if let Reload(saved) = case {
            assert_eq!(session.vegetation_compiled_revision, 1);
            let draft = session.draft.as_ref().unwrap();
            assert_eq!(draft.vegetation_dirty_layers.contains("grass"), saved != 33);
            assert_eq!(draft.vegetation_densities["grass"].as_slice(), &[33; 16]);
            continue;
        }
        assert_eq!(session.vegetation_compiled_revision, u64::from(case == Stroke));
        if case == Stroke { assert_eq!(session.draft.as_ref().unwrap().vegetation_densities["grass"].as_slice(), &[33; 16]); }
        assert_eq!(session.draft.as_ref().unwrap().vegetation_author_densities["author"].as_slice(), &[200; 16], "正式预览不得回写当前作者像素");
    }
}
