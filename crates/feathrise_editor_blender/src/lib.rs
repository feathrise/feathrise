//! Blender 进程及文件协议。启动和轮询只由持有文件租约的后台任务发起。
use bevy::{prelude::*, tasks::IoTaskPool};
use feathrise_editor_file_access::blender::{BlenderIo, Finished, Launch, LaunchSource};

mod files;

pub struct BlenderPlugin;

/// 场景、文件窗口和隔离验收使用相同的进程工厂，子进程从创建到清理都由这个库持有。
pub const BLENDER_IO: BlenderIo = BlenderIo(|request| IoTaskPool::get().spawn(async move {
    let Launch { source, version, executable, handoff, lease: _permit } = request;
    let exe = executable.as_deref();
    let result = match source {
        LaunchSource::Placement { root, folder, record } =>
            files::BlenderProcess::start(root, folder, &record, &version, exe, handoff.clone())
                .map(|p| Finished::Placement(Box::new(p))),
        LaunchSource::Scene { root, id, relative } =>
            files::MainSceneProcess::start(&root, &id, &relative, &version, exe, handoff.clone())
                .map(|p| Finished::Direct(Box::new(p))),
        LaunchSource::File(path) => files::MainSceneProcess::start_file(&path, &version, exe, handoff.clone())
            .map(|p| Finished::Direct(Box::new(p))),
    };
    result.unwrap_or_else(|error| {
        if let Some(gate) = handoff { gate.fail(error.clone()); }
        Finished::Failed(error)
    })
}));

impl Plugin for BlenderPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(BLENDER_IO);
    }
}

#[cfg(test)]
mod tests {
    use feathrise_editor_file_access::blender::PreparedLaunch;

    #[test]
    fn import_requires_acceptance_and_abandoned_launch_cancels() {
        let (launch, gate) = PreparedLaunch::new();
        assert_eq!(launch.poll(), None);
        gate.imported();
        assert_eq!(launch.poll(), Some(Ok(())));
        assert_eq!(gate.choice(), None);
        launch.accept();
        assert_eq!(gate.choice(), Some(true));

        let (abandoned, gate) = PreparedLaunch::new();
        drop(abandoned);
        gate.imported();
        assert_eq!(gate.choice(), Some(false));
    }

    #[test]
    fn process_failure_takes_precedence_over_initial_import() {
        let (launch, gate) = PreparedLaunch::new();
        gate.imported();
        gate.fail("工作副本已退出".into());
        assert_eq!(launch.poll(), Some(Err("工作副本已退出".into())));
        drop(launch);
        assert_eq!(gate.choice(), Some(false));
    }
}
