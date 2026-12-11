//! 实际设备可运行 compute 但不能绑定 storage 时，原生 PBR 统一选择 CPU 预处理。

use bevy::{
    pbr::{PreprocessPipelines, RenderMeshInstances},
    render::{
        RenderApp,
        batching::gpu_preprocessing::{GpuPreprocessingMode, GpuPreprocessingSupport},
        renderer::RenderDevice,
        settings::WgpuLimits,
    },
};

use super::{assert_wide_joint_pixels, matrix_limits, native_skin_pass_pixels,
    setup_fixture, start_app, wait_for_native_passes};

#[test]
#[ignore = "真实离屏设备；保留 compute，只有 storage binding 被禁用，须用本地 PBR 补丁"]
fn native_skin_without_storage_uses_cpu_even_when_compute_is_available() {
    let mut limits = matrix_limits();
    let adapter_compute = WgpuLimits::unlimited();
    limits.max_compute_workgroup_storage_size = adapter_compute.max_compute_workgroup_storage_size;
    limits.max_compute_invocations_per_workgroup = adapter_compute.max_compute_invocations_per_workgroup;
    limits.max_compute_workgroup_size_x = adapter_compute.max_compute_workgroup_size_x;
    limits.max_compute_workgroup_size_y = adapter_compute.max_compute_workgroup_size_y;
    limits.max_compute_workgroup_size_z = adapter_compute.max_compute_workgroup_size_z;
    limits.max_compute_workgroups_per_dimension = adapter_compute.max_compute_workgroups_per_dimension;
    let mut app = start_app(Some(limits));
    let fixture = setup_fixture(app.world_mut(), 70_000);
    wait_for_native_passes(&mut app);

    let render = app.sub_app(RenderApp).world();
    let limits = render.resource::<RenderDevice>().limits();
    assert_eq!((limits.max_storage_buffers_per_shader_stage, limits.max_storage_textures_per_shader_stage), (0, 0));
    assert!(limits.max_compute_workgroup_size_x > 0 && limits.max_compute_invocations_per_workgroup > 0);
    assert!(render.resource::<GpuPreprocessingSupport>().max_supported_mode == GpuPreprocessingMode::None);
    assert!(matches!(render.resource::<RenderMeshInstances>(), RenderMeshInstances::CpuBuilding(_)));
    assert!(!render.contains_resource::<PreprocessPipelines>());
    native_skin_pass_pixels::wait_for_live_textures(&mut app, &fixture.drawables);
    assert_wide_joint_pixels(&mut app, &fixture);
}
