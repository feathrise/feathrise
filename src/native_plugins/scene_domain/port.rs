//! 每个应用绑定自己的原生作者。资产目录只用于校验，不能用来寻找正在运行的 DLL 实例。
use super::{Job, NativeScenes, NativeTools, close_scene, recover, start_history};
use bevy::prelude::World;
use feathrise_editor_domain_api::documents::{SceneDomainAdapter, SceneDomainDocument};
use feathrise_editor_native_domain::{NativeDomainPort, validate_snapshot};
use feathrise_plugin_api::{
    Request, Snapshot,
    scene_domain::{
        GROUND_PATCH_PREPARATION_PROTOCOL, SceneDomainCommand, SceneDomainIdentity,
        SceneDomainRequest,
    },
};
use feathrise_scene_content::SceneId;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

/// 只由后台调用，回包直接回到发起的IO任务，不依赖主线程处理Event。
pub(super) fn call(
    sender: &async_channel::Sender<Job>,
    request: SceneDomainRequest,
) -> Result<Snapshot, String> {
    request.validate()?;
    // 关闭后插件可以切换到别的场景，其他请求均须回显本次身份。先核对再读正文或准备地形。
    let expected =
        (!matches!(request.command, SceneDomainCommand::Close)).then(|| request.identity.clone());
    let (reply, receiver) = std::sync::mpsc::sync_channel(1);
    sender
        .send_blocking(Job {
            sequence: 0,
            request: Request::SceneDomain { request },
            activate: false,
            reply: Some(reply),
        })
        .map_err(|_| "场景原生作者线程已退出")?;
    let snapshot = receiver
        .recv_timeout(std::time::Duration::from_secs(120))
        .map_err(|_| "场景原生作者没有在120秒内返回，当前草稿保留")??;
    if let Some(error) = &snapshot.error {
        return Err(error.clone());
    }
    if let Some(expected) = expected
        && snapshot
            .scene_domain
            .as_ref()
            .and_then(|wire| wire.identity.as_ref())
            != Some(&expected)
    {
        return Err("场景原生作者回执与请求身份不匹配".into());
    }
    Ok(snapshot)
}

pub(super) fn establish(world: &mut World, scenes: &mut NativeScenes) -> Result<(), String> {
    if scenes.port.is_some() {
        return Ok(());
    }
    let state = world.resource::<NativeTools>();
    let mut matches = state
        .tools
        .iter()
        .filter(|(_, tool)| tool.snapshot.scene_domain.is_some());
    let Some((&index, tool)) = matches.next() else {
        return Ok(());
    };
    if matches.next().is_some() {
        return Err("当前工程安装了多个场景领域插件，请只保留一个场景正文作者".into());
    }
    if tool
        .snapshot
        .scene_domain
        .as_ref()
        .is_none_or(|wire| wire.ground_patch_preparation != GROUND_PATCH_PREPARATION_PROTOCOL)
    {
        return Err(
            "场景作者插件的缓存路径或地形准备协议版本不匹配，请用配套 SDK 重新构建并安装插件"
                .into(),
        );
    }
    let domain = tool.domain;
    let sender = tool.requests.clone();
    let port = Arc::new(NativeDomainPort {
        domain,
        project_root: scenes.project.clone(),
        asset_root: scenes.root.clone(),
        call: Arc::new(move |request| {
            call(&sender, request)?
                .scene_domain
                .ok_or_else(|| "场景原生作者缺少领域回执".into())
        }),
    });
    scenes.index = Some(index);
    scenes.port = Some(port.clone());
    world.insert_resource(adapter(port));
    Ok(())
}

fn adapter(port: Arc<NativeDomainPort>) -> SceneDomainAdapter {
    SceneDomainAdapter {
        // 排队的 IO 与已打开文档都持有原端口，最后一个所有者释放后由后台销毁租约。
        load: Arc::new(move |root, map| load(&port, root, map)),
        park: |_, _| {},
        restore: |world, _, _| world.resource_mut::<NativeScenes>().scene_id = None,
        close: close_scene,
        recover,
        history: start_history,
    }
}

fn load(
    port: &Arc<NativeDomainPort>,
    root: &Path,
    map: &SceneId,
) -> Result<SceneDomainDocument, String> {
    if root != port.asset_root {
        return Err("场景原生作者端口与当前资产目录不匹配".into());
    }
    let identity = SceneDomainIdentity {
        domain: port.domain.into(),
        scene_id: map.to_string(),
        generation: next_generation(),
        revision: 0,
        terrain_revision: 0,
        environment_revision: 0,
        ground_content: None,
    };
    let snapshot = (port.call)(SceneDomainRequest {
        identity,
        command: SceneDomainCommand::Open,
    })?;
    validate_snapshot(port.clone(), &snapshot)
}

pub(super) fn next_generation() -> u64 {
    static GENERATION: AtomicU64 = AtomicU64::new(1);
    GENERATION.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::App;

    #[test]
    fn delayed_open_keeps_its_application_even_with_the_same_asset_root() {
        let application = |owner: &'static str| {
            let mut app = App::new();
            app.insert_resource(adapter(Arc::new(NativeDomainPort {
                domain: "test",
                project_root: "project".into(),
                asset_root: "project/assets".into(),
                call: Arc::new(move |request| {
                    assert!(matches!(request.command, SceneDomainCommand::Open));
                    assert_eq!(request.identity.scene_id, "MAP-test");
                    Err(owner.into())
                }),
            })));
            app
        };
        let root = Path::new("project/assets");
        let map = SceneId::parse("MAP-test").unwrap();
        let first = application("first");
        let queued = first.world().resource::<SceneDomainAdapter>().load.clone();
        let second = application("second");
        let current = &second.world().resource::<SceneDomainAdapter>().load;
        assert_eq!(current(root, &map).err().as_deref(), Some("second"));
        drop(first);
        // 第一个应用退出后才开始执行其已排队的读取，不能改发给第二个应用。
        assert_eq!(queued(root, &map).err().as_deref(), Some("first"));
        assert_eq!(current(root, &map).err().as_deref(), Some("second"));
        let error = current(Path::new("other/assets"), &map).err().unwrap();
        assert!(error.contains("资产目录"));
    }

    #[test]
    fn open_rejects_a_reply_from_a_different_generation_before_reading_blobs() {
        let (sender, receiver) = async_channel::bounded::<Job>(1);
        let worker = std::thread::spawn(move || {
            let job = receiver.recv_blocking().unwrap();
            let Request::SceneDomain { mut request } = job.request else {
                panic!()
            };
            request.identity.generation += 1;
            let wire = serde_json::from_value(serde_json::json!({
                "domain": "test", "identity": request.identity,
                "ground_patch_preparation": GROUND_PATCH_PREPARATION_PROTOCOL,
                "tool": "", "continuous": false, "selection_ticket": 0, "edit_sequence": 0,
            }))
            .unwrap();
            let snapshot = Snapshot {
                scene_domain: Some(wire),
                ..Default::default()
            };
            job.reply.unwrap().send(Ok(snapshot)).unwrap();
        });
        let port = Arc::new(NativeDomainPort {
            domain: "test",
            project_root: "project".into(),
            asset_root: "project/assets".into(),
            call: Arc::new(move |request| Ok(call(&sender, request)?.scene_domain.unwrap())),
        });
        let error = load(
            &port,
            &port.asset_root,
            &SceneId::parse("MAP-test").unwrap(),
        )
        .err()
        .unwrap();
        drop(port);
        worker.join().unwrap();
        assert!(error.contains("请求身份"));
    }
}
