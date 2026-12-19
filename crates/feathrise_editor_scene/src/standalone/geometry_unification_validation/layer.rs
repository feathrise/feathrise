//! 自有夹具经原预设检查、保存、热采用及建层按钮准备独立Blade输出，不注入目录或就绪状态。
use super::{resources::GeometryFixture, types::{Domain, Phase}};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState, types::EditorAction,
    standalone::validation_fixture::press_preset_save,
    ui::vegetation_preset_editor::{PresetEditorAction, PresetEditorButton, VegetationPresetEditorState}};
use bevy::prelude::*;
use feathrise_scene_content::{SceneVegetationKind, VegetationPresetDescriptor, VegetationPresetRegistry};
use std::time::Duration;

fn excluded_output(world: &World, state: &GeometryFixture) -> Result<(Option<String>, Option<String>), String> {
    if state.domain != Domain::VoxelUnderside { return Ok((None, None)); }
    let output = state.proof.vegetation_output_layer.as_ref().ok_or("底面缺少已完成上表面的正式图层身份")?;
    let profile = world.resource::<EditorAuthoringSession>().draft.as_ref()
        .and_then(|draft| draft.vegetation.as_ref())
        .and_then(|vegetation| vegetation.layers.iter().find(|layer| &layer.id == output))
        .and_then(|layer| layer.runtime_profile.clone()).ok_or("上表面的正式图层或预设已失效")?;
    Ok((Some(profile), Some(output.clone())))
}

fn independent_blade<'a>(registry: &'a VegetationPresetRegistry, profile: Option<&str>, output: Option<&str>)
    -> Option<&'a VegetationPresetDescriptor> {
    if registry.revision == 0 { return None; }
    registry.presets().iter().find(|preset| preset.runtime.kind() == SceneVegetationKind::Blade
        && profile != Some(preset.id.as_str()) && output != Some(preset.output_id.as_str())
        && registry.resolve(&preset.id).is_some())
}

fn pulse(world: &mut World, action: PresetEditorAction) -> Entity {
    world.spawn((PresetEditorButton(action), feathrise_editor_ui::EditorButtonClick::triggered())).id()
}

fn create_preset(world: &mut World, state: &mut GeometryFixture, source: String,
    revision: u64) -> Result<(), String> {
    let editor = world.resource::<VegetationPresetEditorState>();
    if !editor.tabs.is_empty() { return Err("几何夹具创建独立Blade前仍有未关闭的原预设标签".into()); }
    if editor.exit_blocker().is_some() { return Ok(()); }
    state.layer_preset_source = Some(source.clone()); state.layer_preset_revision = revision;
    world.resource_mut::<SceneEditorState>().selected_asset = Some(source);
    state.pulse = Some(pulse(world, PresetEditorAction::CreateBlade)); state.advance(Phase::WaitLayerPreset);
    Ok(())
}

pub(super) fn advance(world: &mut World, state: &mut GeometryFixture) -> Result<(), String> {
    if state.phase != Phase::CreateLayer && state.phase_started.elapsed() > Duration::from_secs(30) {
        return Err(format!("原独立Blade预设业务等待超时：{}；目录错误={:?}",
            world.resource::<SceneEditorState>().status, world.resource::<VegetationPresetRegistry>().last_error));
    }
    match state.phase {
        Phase::CreateLayer => {
            let (profile, output) = excluded_output(world, state)?;
            let registry = world.resource::<VegetationPresetRegistry>();
            if registry.revision == 0 { return Ok(()); }
            if let Some(preset) = independent_blade(registry, profile.as_deref(), output.as_deref()).map(|preset| preset.id.clone()) {
                state.author_count = world.resource::<EditorAuthoringSession>().draft.as_ref().unwrap().vegetation.as_ref()
                    .and_then(|vegetation| vegetation.authoring.as_ref()).map_or(0, |author| author.layers.len());
                world.resource_mut::<SceneEditorState>().vegetation_selected_preset_id = Some(preset);
                state.pulse = Some(super::pulse(world, EditorAction::VegetationAddLayer)); state.advance(Phase::WaitLayer);
            } else {
                // 从本轮空白工程的真实样本开始。上、下表面分别通过原预设流程生成独立输出。
                if registry.presets().len() != state.blades.len() ||
                    state.blades.iter().any(|blade| registry.resolve(&blade.id) != Some(blade)) {
                    return Err("地形几何夹具需要空白预设库或本轮已完成的草叶预设".into());
                }
                create_preset(world, state, "scene/probe.glb".into(), registry.revision)?;
            }
        }
        Phase::WaitLayerPreset => {
            let editor = world.resource::<VegetationPresetEditorState>();
            if let Some(tab) = editor.tabs.first() {
                if editor.tabs.len() != 1 { return Err("原Blade创建必须恰好新增一个独立预设标签".into()); }
                state.layer_preset_tab = Some(tab.id); state.advance(Phase::SaveLayerPreset);
            }
        }
        Phase::SaveLayerPreset => {
            if press_preset_save(world) { state.advance(Phase::WaitLayerPresetSave); }
        }
        Phase::WaitLayerPresetSave => {
            let editor = world.resource::<VegetationPresetEditorState>();
            let registry = world.resource::<VegetationPresetRegistry>();
            if editor.saved_play_pending() || editor.exit_blocker().is_some() || registry.revision <= state.layer_preset_revision {
                return Ok(());
            }
            let mut added = registry.presets().iter().filter(|preset| !state.blades.iter().any(|known| known.id == preset.id));
            let Some(preset) = added.next() else { return Ok(()); };
            if added.next().is_some() { return Err("原独立Blade保存意外新增多个目录成员".into()); }
            let (profile, output) = excluded_output(world, state)?;
            if !blade_uses_source(preset,
                    state.layer_preset_source.as_deref().unwrap_or_default())
                || state.blades.iter().any(|before| registry.resolve(&before.id) != Some(before))
                || independent_blade(registry, profile.as_deref(), output.as_deref()).map(|value| &value.id) != Some(&preset.id) {
                return Err("原独立Blade保存没有采用不同的完整正式输出".into());
            }
            // 仅真实保存与目录热采用共同通过后冻结完整描述，后续夹具不能靠数量或同路径冒认归属。
            state.blades.push(preset.clone());
            state.advance(Phase::CloseLayerPreset);
        }
        Phase::CloseLayerPreset => {
            state.pulse = Some(pulse(world, PresetEditorAction::ClosePresetTab(state.layer_preset_tab.ok_or("独立Blade标签身份丢失")?)));
            state.advance(Phase::WaitLayerPresetClose);
        }
        Phase::WaitLayerPresetClose => {
            if !world.resource::<VegetationPresetEditorState>().has_tab(state.layer_preset_tab.ok_or("独立Blade标签身份丢失")?) {
                state.layer_preset_tab = None; state.advance(Phase::CreateLayer);
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn blade_uses_source(preset: &VegetationPresetDescriptor, source: &str) -> bool {
    let feathrise_scene_content::VegetationPresetRuntime::Blade { lods, .. } = &preset.runtime else { return false; };
    !source.is_empty() && preset.author_asset_path == source && !lods.is_empty() &&
        lods.iter().all(|lod| lod.mesh_path.split_once('#').is_some_and(|(path, label)| path == source && !label.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_scene_content::{ResolvedVegetationPresetCatalog, VegetationPresetCatalogAsset, VEGETATION_PRESET_SCHEMA_VERSION};

    fn presets() -> Vec<VegetationPresetDescriptor> {
        serde_json::from_str::<VegetationPresetCatalogAsset>(include_str!(concat!(env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/vegetation_presets.vegetation_presets.json"))).unwrap().presets
    }
    fn registry(presets: Vec<VegetationPresetDescriptor>) -> VegetationPresetRegistry {
        let catalog = VegetationPresetCatalogAsset { schema_version: VEGETATION_PRESET_SCHEMA_VERSION, presets };
        VegetationPresetRegistry { catalog: Handle::default(), revision: 1,
            resolved: ResolvedVegetationPresetCatalog::build(&catalog).unwrap(), last_error: None }
    }

    #[test]
    fn underside_requires_a_second_real_blade_and_an_independent_output() {
        let sources = presets();
        let blade = sources.iter().find(|preset| preset.runtime.kind() == SceneVegetationKind::Blade).unwrap().clone();
        let mesh = sources.iter().find(|preset| preset.runtime.kind() == SceneVegetationKind::Mesh).unwrap().clone();
        let original = registry(vec![blade.clone(), mesh.clone()]);
        assert!(independent_blade(&original, None, None).is_some());
        let output = blade.output_id.clone();
        assert!(independent_blade(&original, Some(&blade.id), Some(&output)).is_none(), "Mesh不能冒充第二个Blade");
        assert!(independent_blade(&original, None, Some(&output)).is_none(), "另一选择路径也不能复用原正式输出");
        let mut second = blade.clone(); second.id = "underside-blade".into(); second.output_id = "underside-output".into(); second.aliases.clear();
        let complete = registry(vec![blade.clone(), mesh, second]);
        assert_eq!(independent_blade(&complete, Some(&blade.id), Some(&output)).unwrap().id, "underside-blade");
        let mut unready = complete; unready.revision = 0;
        assert!(independent_blade(&unready, Some(&blade.id), Some(&output)).is_none());
    }

    #[test]
    fn missing_second_blade_emits_original_creation_then_waits_for_a_real_tab() {
        let mut world = World::new(); world.init_resource::<SceneEditorState>(); world.init_resource::<VegetationPresetEditorState>();
        let mut state = GeometryFixture::default(); state.phase = Phase::CreateLayer; state.domain = Domain::VoxelUnderside;
        create_preset(&mut world, &mut state, "scene/probe.glb".into(), 7).unwrap();
        assert_eq!(state.phase, Phase::WaitLayerPreset);
        assert_eq!(world.get::<PresetEditorButton>(state.pulse.unwrap()).unwrap().0, PresetEditorAction::CreateBlade);
        assert_eq!(world.resource::<SceneEditorState>().selected_asset.as_deref(), Some("scene/probe.glb"));
        advance(&mut world, &mut state).unwrap();
        assert_eq!(state.phase, Phase::WaitLayerPreset, "不能把已发送检查请求冒充真实预设标签或成功");
        assert!(!state.proof.complete);
    }

    #[test]
    fn blade_requires_all_lods_from_the_fixture() {
        let mut blade = presets().into_iter().find(|preset| preset.kind() == SceneVegetationKind::Blade).unwrap();
        let path = "scene/probe.glb";
        blade.author_asset_path = path.into();
        if let feathrise_scene_content::VegetationPresetRuntime::Blade { lods, .. } = &mut blade.runtime {
            for lod in lods { lod.mesh_path = format!("{path}#Mesh0/Primitive0"); }
        }
        assert!(blade_uses_source(&blade, path));
        if let feathrise_scene_content::VegetationPresetRuntime::Blade { lods, .. } = &mut blade.runtime {
            lods.last_mut().unwrap().mesh_path = "scene/other.glb#Mesh0/Primitive0".into();
        }
        assert!(!blade_uses_source(&blade, path));
    }
}
