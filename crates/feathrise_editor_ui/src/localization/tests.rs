//! 校验随 EXE 编译的词表和现有文字节点的实时切换。

use super::*;
use std::collections::BTreeSet;

fn placeholders(text: &str) -> BTreeSet<&str> {
    text.split('{').skip(1).filter_map(|part| part.split_once('}').map(|(name, _)| name)).collect()
}

#[test]
fn scene_deletion_preserves_the_name_id_and_failure_reason() {
    let en = EditorLocale::English;
    for (mode, expected) in [("直接删除", "Permanent deletion"), ("放入回收站", "Move to Trash")] {
        let status = format!("已确认{mode} · 场景“1 副本” [S-1] 正在等待安全校验");
        assert_eq!(en.editor_notice(&status), format!("{expected} confirmed for “1 副本” [S-1]. Waiting for safety checks."));
    }
    assert_eq!(en.editor_notice("删除场景失败：assets/1 #2"), "Could not delete scene: assets/1 #2");
    assert_eq!(en.editor_notice("场景“1” [S-1]的文件夹已不存在；已清理场景目录和归类记录"),
        "The folder for “1” [S-1] was already missing. Removed its catalog and group entries.");
}

#[test]
fn building_history_notices_keep_the_preset_name_and_point_count() {
    let en = EditorLocale::English;
    let source = "已完成“民居”单栋整平与建筑摆放 · 44个基础格点；可共同撤销";
    assert_eq!(en.editor_notice(source), "Placed + leveled 44 pts (1 undo) · 民居");
    assert_eq!(EditorLocale::Chinese.editor_notice(source), source);
    assert_eq!(en.editor_notice("已共同撤销建筑与稀疏平台"), "Undid building placement and leveling");
    assert_eq!(en.editor_notice("已共同重做建筑与稀疏平台"), "Redid building placement and leveling");
}

#[test]
fn save_file_details_translate_product_text_and_preserve_external_messages() {
    let en = EditorLocale::English;
    for source in [
        "已保存完整文档", "原文件已写入，当前会话已变化，未采用本次结果",
        "磁盘文档已被外部修改，保存已停止。草稿已保留，重新载入前请从编辑区复制需要的内容。",
        "请先插入或重置未提交姿态，再保存动画", "GLB 已写入，当前动画会话或草稿已变化",
    ] {
        assert!(en.editor_notice(source).is_ascii(), "{source}");
    }
    for phase in ["可修正后重新保存", "正在确认磁盘旧版本已完整恢复到正式运行时", "正式文件状态尚未证明完整，请直接重试保存"] {
        for close in ["", "本次关闭已取消，"] {
            let raw = format!("场景保存失败，{close}{phase}：目录/东门 {{x}}.glb (os error 5)");
            let notice = en.editor_notice(&raw);
            assert!(notice.starts_with("Scene save failed."));
            assert_eq!(notice.contains("Close canceled."), !close.is_empty());
            assert!(notice.ends_with("目录/东门 {x}.glb (os error 5)"));
        }
    }
    let applied = "场景 M1-SAMPLE 已保存，摆放已生效";
    assert_eq!(en.editor_notice(applied), "Saved M1-SAMPLE. Placements applied.");
    assert_eq!(EditorLocale::Chinese.editor_notice(applied), applied);
    let detail = "已写入，重开验证失败，草稿保留：东门.glb (os error 5)";
    assert!(en.editor_notice(detail).ends_with("kept. 东门.glb (os error 5)"));
    assert_eq!(EditorLocale::Chinese.editor_notice(detail), detail);
}

#[test]
fn scene_tree_translates_editor_labels_without_interpreting_folder_names() {
    let en = EditorLocale::English;
    let heading = LocalizedText::label("场景配置");
    assert_eq!(heading.render(en), "Scene Settings");
    assert_eq!(heading.render(EditorLocale::Chinese), "场景配置");
    assert_eq!(en.editor_notice("正在按实际内容计算全图范围…"), "Calculating scene bounds…");
    let args = [("name", "场景配置（2项）{count}".into()), ("count", "0".into())];
    assert_eq!(en.format("scene.tree.folder_count", &args), "场景配置（2项）{count} (0)");
    assert_eq!(EditorLocale::Chinese.format("scene.tree.folder_count", &args), "场景配置（2项）{count}（0项）");
}

#[test]
fn editor_catalog_has_both_locales_and_matching_parameters() {
    let mut keys = BTreeSet::new();
    for line in CATALOG.lines().filter(|line| !line.is_empty() && !line.starts_with('#')) {
        assert_eq!(line.split('\t').count(), 3, "{line}");
    }
    for Entry { key, zh, en } in entries() {
        assert!(keys.insert(key), "duplicate editor message: {key}");
        assert!(!key.is_empty() && !zh.trim().is_empty() && !en.trim().is_empty(), "{key}");
        assert_eq!(placeholders(&zh), placeholders(&en), "{key}");
    }
    assert_eq!(
        EditorLocale::English.format("project.close.unsaved", &[("count", "{path}".into())]),
        "Save {path} unsaved changes before closing?"
    );
}

#[test]
fn language_refreshes_current_and_late_labels_with_user_content_untouched() {
    let mut app = App::new();
    install(&mut app);
    app.init_resource::<EditorSettings>();
    let label = app.world_mut().spawn(LocalizedText::new("project.open")).id();
    let user_value = app.world_mut().spawn(Text::new("打开工程")).id();
    app.update();
    assert_eq!(app.world().get::<Text>(label).unwrap().0, "打开工程");
    app.world_mut().resource_mut::<EditorSettings>().ui_locale = EditorLocalePreference::English;
    app.update();
    assert_eq!(app.world().get::<Text>(label).unwrap().0, "Open Project");
    assert_eq!(app.world().get::<Text>(user_value).unwrap().0, "打开工程");
    let late = app.world_mut().spawn(editor_label("设置")).id();
    app.update();
    assert_eq!(app.world().get::<Text>(late).unwrap().0, "Settings");
    app.world_mut().resource_mut::<EditorSettings>().ui_locale = EditorLocalePreference::Chinese;
    app.update();
    assert_eq!(app.world().get::<Text>(late).unwrap().0, "设置");
}
