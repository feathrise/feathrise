//! 使用独占工作进程核对 Blender 任务的取消和回收，不依赖本机安装路径。

use super::*;
use std::{env, sync::atomic::Ordering, thread, time::Instant};

const READY_PATH: &str = "FEATHRISE_RIG_TEST_WORKER_READY";

#[test]
#[ignore = "由父测试启动，用于提供已进入工作的子进程"]
fn blender_worker_fixture() {
    if let Some(ready) = env::var_os(READY_PATH) {
        fs::write(ready, b"ready").unwrap();
        thread::sleep(Duration::from_secs(20));
    }
}

fn fixture_child(ready: &Path) -> Child {
    let name = concat!(module_path!(), "::blender_worker_fixture");
    let name = name.split_once("::").unwrap().1;
    let mut command = Command::new(env::current_exe().unwrap());
    command
        .args(["--ignored", "--exact", name])
        .env(READY_PATH, ready)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command.spawn().unwrap()
}

fn fixture_started(ready: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.is_file() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    ready.is_file()
}

#[test]
fn blender_wait_cancels_and_reaps_the_running_worker() {
    let stage = Stage::new(&env::temp_dir().join("assets")).unwrap();
    let ready = stage.path("worker.started");
    let mut child = fixture_child(&ready);
    let cancel = AtomicBool::new(false);
    let (result, started) = thread::scope(|scope| {
        let signal = scope.spawn(|| {
            let started = fixture_started(&ready);
            cancel.store(true, Ordering::Release);
            started
        });
        let result = wait_for_worker(&mut child, &cancel);
        (result, signal.join().unwrap())
    });
    assert!(started, "子进程必须在请求取消前启动");
    assert_eq!(result.unwrap_err(), "已取消人形绑骨任务");
    assert!(!child.try_wait().unwrap().expect("子进程尚未回收").success());
}

#[test]
fn blender_termination_retries_after_a_failed_kill() {
    let stage = Stage::new(&env::temp_dir().join("assets")).unwrap();
    let ready = stage.path("worker.started");
    let mut child = fixture_child(&ready);
    let started = fixture_started(&ready);
    let mut attempts = 0;
    // 注入首轮终止失败，随后由生产回收流程操作同一个真实 Child。
    let reason = terminate(&mut child, "已取消人形绑骨任务", |child| {
        attempts += 1;
        if attempts == 1 {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        } else {
            child.kill()
        }
    });
    assert!(started, "子进程必须在尝试终止前启动");
    assert_eq!(attempts, 2);
    assert!(reason.contains("Blender 已回收，重试前的错误"));
    assert!(!child.try_wait().unwrap().expect("子进程尚未回收").success());
}
