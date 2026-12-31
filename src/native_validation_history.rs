//! F5/F6 的独占场景。父进程以首次打开前的记录为基线，独立回读保存与新进程采用的结果。

use super::fixture;
use feathrise_scene_content::{
    MeshLodMode, MeshLodPolicy, SceneId, SparseHeightDocument, SparseHeightSave, TerrainId,
};
use serde_json::json;
use std::{path::Path, sync::Arc};

fn ground(assets: &Path) -> Result<SparseHeightDocument, String> {
    let mut document = SparseHeightDocument::load_for_terrain(
        assets, &SceneId::parse("M1-SAMPLE")?, Some(&TerrainId::parse("starter-ground")?),
    )?;
    if document.manifest().spec.cells != [32, 32] {
        return Err("历史验收需要原样例的 32 × 32 格地面".into());
    }
    let keys: Vec<_> = document.manifest().tiles.iter().map(|tile| tile.key).collect();
    for key in keys { document.load_tile(key)?; }
    Ok(document)
}

pub(super) fn prepare(assets: &Path) -> Result<(), String> {
    let mut scene = fixture::read_sample_placements(assets)?;
    let [house] = scene.placements.as_mut_slice() else { return Err("历史夹具缺少唯一示例建筑".into()); };
    Arc::make_mut(&mut house.editor).name = "民居".into();
    let prototype = house.clone();
    for (index, coins) in [10, 50, 90].into_iter().enumerate() {
        let mut chest = prototype.clone();
        chest.id = format!("chest-{index}");
        chest.building_preset_id = None;
        chest.translation = [-6. + 5. * index as f32, 0., -8.];
        let editor = Arc::make_mut(&mut chest.editor);
        editor.name = format!("宝箱 {}", index + 1);
        editor.locked = index == 2;
        editor.components.insert("validation.chest".into(), json!({"coins":coins}));
        // 两个可写实例的显示和碰撞均不同，锁定项也会被错误的整批写入检出。
        if index == 1 {
            chest.mesh_lod = Some(MeshLodPolicy {
                display: MeshLodMode::Override(Default::default()),
                collision: MeshLodMode::Disabled,
            });
        }
        scene.placements.push(chest);
    }
    fixture::write_sample_scene_glb(assets, &scene, None)?;
    fixture::write_root_water(assets, Vec::new())?;
    // 新落点 (8,0) 旁边抬高一格，原房屋仍在平地。全平地只会生成普通移动历史。
    let mut document = ground(assets)?;
    document.set_grid_height(20, 15, 1.)?;
    document.save_dirty()?;
    Ok(())
}

/// 独立核对原按钮身份、两种语言的标题与说明，以及同一只读行收到的两次鼠标边沿。
#[cfg(any(windows, test))]
fn verify_interaction(proof: &serde_json::Value) -> Result<(), String> {
    use feathrise_editor_ui::localization::EditorLocale;

    let tips = &proof["tips"];
    let undo = tips["undo"]["button"].as_u64().ok_or("缺少原撤销按钮")?;
    let redo = tips["redo"]["button"].as_u64().ok_or("缺少原重做按钮")?;
    if undo == redo { return Err("撤销与重做复用了同一按钮身份".into()); }
    // 启动语言可由系统决定。两组截图必须互为另一种语言，同一原按钮在宽窄窗和切换语言后都不换身份。
    let mut languages = [
        ("zh", EditorLocale::Chinese, "移动 · 民居 + 整平地基"),
        ("en", EditorLocale::English, "Move · 民居 + level foundation"),
    ];
    if tips["undo"]["locale"] == "en" { languages.reverse(); }
    for (suffix, (lang, locale, description)) in ["", "-alt"].into_iter().zip(languages) {
        for (kind, entity) in [("undo", undo), ("menu-undo", undo), ("redo", redo)] {
            let name = format!("{kind}{suffix}");
            let tip = &tips[&name];
            let action = locale.text(if kind == "redo" { "label.redo" } else { "label.undo" });
            let menu_target = json!((kind == "menu-undo").then_some(undo));
            if tip["locale"] != lang || tip["button"] != entity || tip.get("menu_undo") != Some(&menu_target)
                || tip["title"].as_str().and_then(|s| s.split(" · ").next()) != Some(action)
                || proof[&name].as_str().is_none_or(|text| !text.contains(description)) {
                return Err(format!("历史提示 {name} 的语言、原按钮、菜单归属、标题或影响范围不符：{tip}"));
            }
        }
    }
    let hit = &proof["read_only_hit"];
    for name in ["press", "release"] {
        let edge = &hit[name];
        let point: [f32; 2] = serde_json::from_value(edge["cursor"].clone()).map_err(|e| e.to_string())?;
        let [min, max]: [[f32; 2]; 2] = serde_json::from_value(edge["glyphs"].clone()).map_err(|e| e.to_string())?;
        if edge["row"].as_u64().is_none() || edge["row"] != hit["press"]["row"]
            || edge["panel"].as_u64().is_none() || edge["panel"] != hit["press"]["panel"]
            || edge["receiver"] != edge["panel"] || edge["left_down"] != (name == "press")
            || !(0..2).all(|i| min[i] < max[i] && (min[i]..=max[i]).contains(&point[i])) {
            return Err(format!("只读行 {name} 未落在同一行或原历史浮窗：{edge}"));
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn history_proof_rejects_wrong_titles_menu_ownership_and_misdirected_clicks() {
    let mut proof = json!({});
    for (suffix, locale, description, undo, redo) in [
        ("", "zh", "移动 · 民居 + 整平地基", "撤销 · Ctrl+Z", "重做 · Ctrl+Y"),
        ("-alt", "en", "Move · 民居 + level foundation", "Undo · Ctrl+Z", "Redo · Ctrl+Y"),
    ] {
        for (kind, title, button) in [("undo", undo, 10), ("menu-undo", undo, 10), ("redo", redo, 11)] {
            let key = format!("{kind}{suffix}");
            proof[&key] = json!(description);
            proof["tips"][&key] = json!({"locale":locale,"title":title,"button":button,
                "menu_undo":(kind == "menu-undo").then_some(button)});
        }
    }
    for name in ["press", "release"] {
        proof["read_only_hit"][name] = json!({"row":8, "panel":4, "receiver":4, "left_down":name=="press",
            "cursor":[45,42], "glyphs":[[40,40],[100,52]]});
    }
    verify_interaction(&proof).unwrap();
    let mut english_first = proof.clone();
    for kind in ["undo", "menu-undo", "redo"] {
        let alt = format!("{kind}-alt");
        english_first[kind] = proof[&alt].clone();
        english_first[&alt] = proof[kind].clone();
        english_first["tips"][kind] = proof["tips"][&alt].clone();
        english_first["tips"][&alt] = proof["tips"][kind].clone();
    }
    verify_interaction(&english_first).unwrap();
    for (path, bad) in [
        ("/tips/undo/title", json!("重做")), ("/tips/redo-alt/title", json!("Undo")),
        ("/tips/redo/button", json!(10)), ("/tips/undo-alt/button", json!(11)),
        ("/tips/menu-undo-alt/locale", json!("zh")), ("/redo-alt", json!("移动 · 民居 + 整平地基")),
        ("/tips/menu-undo/menu_undo", json!(11)), ("/read_only_hit/press/receiver", json!(5)),
        ("/read_only_hit/release/cursor", json!([51,54])), ("/read_only_hit/release/row", json!(9)),
        ("/read_only_hit/release/left_down", json!(true)),
    ] {
        let mut wrong = proof.clone();
        *wrong.pointer_mut(path).unwrap() = bad;
        assert!(verify_interaction(&wrong).is_err(), "{path}");
    }
    // 同时伪造菜单归属和被悬停的按钮，单独比较这两项仍相等。必须由宽窗原按钮识破。
    for key in ["menu-undo", "menu-undo-alt"] {
        proof["tips"][key]["button"] = json!(11);
        proof["tips"][key]["menu_undo"] = json!(11);
    }
    assert!(verify_interaction(&proof).is_err());
}

#[cfg(windows)]
pub(super) fn run(
    root: &Path, work: &Path, target: &Path, control: &super::BuildControl, steps: &mut Vec<serde_json::Value>,
) -> Result<(), String> {
    use feathrise_scene_content::{ScenePlacementRecord, SceneTerrainBinding, TerrainObjectTransform, read_scene_placements};
    use std::fs;

    let assets = root.join("assets");
    let relative = fixture::SAMPLE_SCENE_GLB;
    let scene = assets.join(relative);
    let source = assets.join("scene/probe.glb");
    let read = |path: &Path| fs::read(path).map_err(|error| error.to_string());
    let original = read(&source)?;
    let mut expected = read_scene_placements(&read(&scene)?, relative)?.placements;
    let mut height = ground(&assets)?;
    let output = work.join("editor-1");
    let (_, observed) = super::save_scene_tree(root, target, &output, control, "history")?;
    let proof = &observed["author_save"]["scene_tree"]["startup"]["history"];
    let save = &observed["author_save"];
    if proof["baseline_sequence"].as_u64().is_none()
        || proof["baseline_sequence"] != save["final_save_sequence_before"]
        || save["successful_save_sequence"].as_u64().zip(proof["baseline_sequence"].as_u64())
            .is_none_or(|(after, before)| after != before.wrapping_add(1))
        || proof["stacks"] != json!([[0,0],[1,0],[0,1],[1,0],[2,0],[1,1],[2,0]])
        || proof["cancelled_drag"] != true || proof["rejected_drag"] != true
        || proof["asset_isolated"] != true || proof["returned_to_saved"] != true || proof["read_only"] != true
        || proof["menu_width"].as_f64().is_none_or(|width| width >= 1060.) {
        return Err(format!("历史、跨标签、取消或保存点回执不完整：{proof}"));
    }
    verify_interaction(proof)?;
    let moved: ScenePlacementRecord = serde_json::from_value(proof["moved"].clone()).map_err(|e| e.to_string())?;
    for record in &mut expected {
        match record.id.as_str() {
            "sample-model" => {
                record.translation = [8., 1., 0.];
                record.terrain_binding = Some(SceneTerrainBinding::capture(
                    TerrainId::parse("starter-ground")?, TerrainObjectTransform::default(),
                    TerrainObjectTransform { translation: record.translation, ..Default::default() },
                )?);
                if *record != moved { return Err("民居实际移动修改了姿态和承托之外的字段".into()); }
            }
            "chest-0" | "chest-1" => record.mesh_lod.get_or_insert_default().display = MeshLodMode::Disabled,
            _ => {}
        }
    }
    let saved = read(&scene)?;
    if read_scene_placements(&saved, relative)?.placements != expected || read(&source)? != original {
        return Err("保存改动超出民居与两只宝箱的显示 LOD，或覆盖了共享源 GLB".into());
    }
    // 在父进程用初始格点逐一验证联合历史，不接受空差分、重复格点或保存了额外高度的情况。
    let changes: Vec<(u64, u64, u32, u32)> = serde_json::from_value(proof["heights"].clone()).map_err(|e| e.to_string())?;
    let mut seen = std::collections::BTreeSet::new();
    for (x, z, before, after) in changes {
        if !seen.insert((x, z)) || height.sample_grid_encoded(x, z)? != Some(before) || before == after {
            return Err(format!("联合整平的格点差分无效 ({x}, {z})"));
        }
        height.set_grid_encoded(x, z, after)?;
    }
    if !seen.contains(&(20, 16)) || height.sample_grid(20, 16)? != Some(1.) {
        return Err("民居落点没有从 0 米整平到 1 米".into());
    }
    let check_ground = || -> Result<(), String> {
        let actual = ground(&assets)?;
        for z in 0..=32 {
            for x in 0..=32 {
                if actual.sample_grid_encoded(x, z)? != height.sample_grid_encoded(x, z)? {
                    return Err(format!("落盘地基与历史不符 ({x}, {z})"));
                }
            }
        }
        Ok(())
    };
    check_ground()?;
    let mut screenshots = Vec::new();
    for stem in ["history", "chests"] {
        for lang in ["zh", "en"] {
            let mut wide = 0;
            for size in ["wide", "narrow"] {
                let name = format!("{stem}-{lang}-{size}.png");
                let image = super::read_author_screenshot(&output.join(&name))?;
                let width = image["width"].as_u64().ok_or("截图没有宽度")?;
                if size == "wide" { wide = width; }
                let frame = &proof["layouts"][&name];
                if (size == "narrow" && width >= wide) || frame["width"] != width || frame["height"] != image["height"]
                    || frame["logical_width"].as_f64().is_none_or(|width| (size == "narrow") != (width < 1060.))
                    || frame["text"].as_str().is_none_or(str::is_empty) {
                    return Err(format!("核对窗口尺寸和正式文字失败：{name}，{frame}"));
                }
                screenshots.push(image);
            }
        }
    }
    let original_tips = screenshots.len();
    for name in ["history-undo.png", "history-menu-undo.png", "history-redo.png", "history-asset.png"] {
        screenshots.push(super::read_author_screenshot(&output.join(name))?);
    }
    for (i, name) in ["history-undo-alt.png", "history-menu-undo-alt.png", "history-redo-alt.png"].iter().enumerate() {
        let other = super::read_author_screenshot(&output.join(name))?;
        let first = &screenshots[original_tips + i];
        if other["width"] != first["width"] || other["height"] != first["height"] || other["sha256"] == first["sha256"] {
            return Err(format!("切换语言后提示截图尺寸变化或仍为相同画面：{name}"));
        }
        screenshots.push(other);
    }
    steps.push(json!({"stage":"history_and_batch_lod","passed":true,"report":observed,
        "screenshots":screenshots,"ground_samples":33*33,"changed_samples":seen.len(),"source_sha256":super::digest(&original)}));
    let reopened = super::reopen_tree(root, target, &work.join("editor-2"), control, Some("history"))?;
    let document = &reopened["current_author_document"];
    if reopened["author_save_requested"] != false || document["placements"] != json!(expected)
        || document["reopened_source_node"] != json!({"height":1.0,"instances":4,"undo":0,"redo":0,"saved_start":true})
        || read(&scene)? != saved || read(&source)? != original {
        return Err(format!("新进程没有恢复已保存的摆放、地基和全新历史，或改写了文件：{document}"));
    }
    check_ground()?;
    steps.push(json!({"stage":"reopen_history_and_batch_lod","passed":true,"report":reopened}));
    Ok(())
}
