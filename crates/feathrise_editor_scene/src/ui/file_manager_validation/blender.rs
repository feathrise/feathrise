//! 独占文件夹具的 Blender 右键专项；只核验并结束本轮编辑器创建的子进程。

use super::{Run, visible};
use crate::ui::file_manager::FileRow;
use bevy::{prelude::*, tasks::{IoTaskPool, Task as IoTask, futures::check_ready}};
use serde_json::{Value, json};
use std::{fs, path::{Path, PathBuf}, sync::{Mutex, mpsc}, time::{Duration, Instant}};

pub(super) struct Task {
    receiver: Mutex<mpsc::Receiver<Value>>,
    proof: Option<Value>,
    stop: Option<IoTask<Result<u32, String>>>,
}

pub(super) fn enabled() -> bool {
    std::env::var("FEATHRISE_FILE_MANAGER_BLENDER_PROBE").as_deref() == Ok("1")
}

pub(super) fn open(world: &mut World, run: &mut Run, window: Entity, source: u64) -> Result<bool, String> {
    let target = run.source.join("move-me.glb");
    let row = visible(world, |row: &FileRow| row.window == source && row.path.as_deref() == Some(target.as_path()));
    super::click_file_menu_item(world, run, window, row, "用 Blender 打开", Some("files-blender-menu.png"))
}

pub(super) fn poll(world: &mut World, run: &mut Run) -> Result<Option<Value>, String> {
    if run.blender.is_none() {
        let (sender, receiver) = mpsc::sync_channel(1);
        run.blender = Some(Task { receiver: Mutex::new(receiver), proof: None, stop: None });
        let target = run.source.join("move-me.glb");
        let work = run.work.clone();
        let owner = std::process::id();
        // 日志扫描在后台完成，不能阻塞编辑器帧。
        IoTaskPool::get().spawn(async move {
            let _ = sender.send(check_import(owner, &target, &work));
        }).detach();
        return Ok(None);
    }
    let task = run.blender.as_mut().expect("已创建 Blender 验收任务");
    if task.proof.is_none() {
        match task.receiver.get_mut().map_err(|error| error.to_string())?.try_recv() {
            Ok(proof) => task.proof = Some(proof),
            Err(mpsc::TryRecvError::Empty) => return Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => return Err("Blender 验收后台任务未返回".into()),
        }
    }
    let proof = task.proof.as_mut().expect("已取得 Blender 导入证据");
    if let Some(directory) = proof["session"].as_str() {
        if task.stop.is_none() {
            // 目录还必须与当前编辑器实际持有的 Child 对应，不能凭进程名结束窗口。
            task.stop = crate::authoring::blender_mesh::stop_validation_file(world, Path::new(directory));
        }
        if task.stop.is_none() && run.stage_started.elapsed() > Duration::from_secs(32) {
            proof["cleanup_error"] = json!("未找到与会话目录完全匹配的在运行 Child，未关闭任何 Blender");
            let proof = task.proof.take().expect("已取得 Blender 导入证据");
            run.steps.insert("blender_file_import".into(), proof.clone());
            return Err(format!("Blender 文件导入验收失败：{proof}"));
        }
        if let Some(result) = task.stop.as_mut().and_then(check_ready) {
            match result {
                Ok(pid) => { proof["child_closed"] = json!(true); proof["child_pid"] = json!(pid); }
                Err(error) => { proof["cleanup_error"] = json!(error); }
            }
        } else {
            return Ok(None);
        }
    }
    let proof = task.proof.take().expect("已取得 Blender 导入证据");
    run.steps.insert("blender_file_import".into(), proof.clone());
    if proof["imported"] != true || proof["child_closed"] != true || proof["log_written"] != true {
        return Err(format!("Blender 文件导入验收失败：{proof}"));
    }
    Ok(Some(proof))
}

fn check_import(owner: u32, target: &Path, work: &Path) -> Value {
    let root = std::env::temp_dir().join("feathrise/blender-glb-v2");
    let prefix = format!("session-{owner}-");
    let expected = fs::canonicalize(target).ok();
    let started = Instant::now();
    let mut directory: Option<PathBuf> = None;
    let mut imported = false;
    let mut stdout = String::new();
    while started.elapsed() < Duration::from_secs(20) {
        let candidates = fs::read_dir(&root).ok().into_iter().flatten().flatten()
            .map(|entry| entry.path()).filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&prefix)))
            .collect::<Vec<_>>();
        if candidates.len() > 1 {
            return json!({"imported":false,"child_closed":false,"reason":"当前验收进程创建了多个 Blender 会话，无法确认唯一子进程"});
        }
        if let Some(candidate) = candidates.into_iter().next() {
            stdout = fs::read_to_string(candidate.join("stdout.log")).unwrap_or_default();
            imported = stdout.lines().filter_map(|line| line.split_once("已导入 GLB：").map(|(_, path)| path.trim()))
                .any(|path| fs::canonicalize(path).ok().as_ref() == expected.as_ref() && expected.is_some());
            directory = Some(candidate);
            if imported { break; }
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    let Some(directory) = directory else {
        return json!({"imported":false,"child_closed":false,"reason":"未找到本轮编辑器 PID 的 Blender 会话目录"});
    };
    // 保留原始真实进程日志，不能把发起启动当作导入成功。
    let log_written = fs::write(work.join("blender-import.log"), &stdout).is_ok();
    json!({"target":target,"session":directory,"imported":imported,"child_closed":false,
        "log_written":log_written,"log":"blender-import.log","input":"GLB 行右键与菜单左键 WindowEvent"})
}
