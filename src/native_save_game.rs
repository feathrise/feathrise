//! 保存前退出专项。只观察本轮工程的独立游戏，在生产场景和 GPU 回执都到达后中断该进程。
//! 作者只读最后的收口回执，文件核验与进程操作复用原构建后台槽。

use crate::{native_play_recovery_validation, native_process::JobProcess, project::Project};
use serde_json::{Value, json};
use std::{
    ffi::{OsStr, OsString},
    fs,
    os::windows::{ffi::OsStringExt, io::AsRawHandle},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::Threading::{GetProcessId, GetProcessTimes, QueryFullProcessImageNameW, TerminateProcess},
};

const TOKEN: &str = "FEATHRISE_VALIDATION_GAME_INTERRUPT";
const SCENE: &str = "M1-SAMPLE";
// 区分本次主动故障、游戏正常退出和 Job 取消／异常清理的退出码 1。
pub(crate) const EXIT_CODE: u32 = 0x5631;

struct Plan {
    project: Project,
    directory: PathBuf,
    nonce: String,
}

// 每轮独立作者进程仅受理一次，重开或其他验收不会继承故障许可。
static PLAN: OnceLock<Plan> = OnceLock::new();
static RECEIPT: OnceLock<Result<Value, String>> = OnceLock::new();

impl Plan {
    fn check_owner(&self) -> Result<(), String> {
        let current = crate::embedded_viewport::validation::code_iteration_owner(&self.project.root)?;
        native_play_recovery_validation::check_owner(&current)?;
        let output = self.directory.parent().ok_or("缺少本轮作者输出目录")?;
        if !self.project.same_session(&current) || output.parent() != current.root.parent()
            || output == current.root || output.canonicalize().map_err(|e| e.to_string())? != output
        {
            return Err("游戏故障夹具与本轮独占工程或作者输出不匹配".into());
        }
        Ok(())
    }
}

pub(crate) fn arm(project: &Project, output: &Path, nonce: &str) -> Result<(), String> {
    if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')) {
        return Err("游戏故障夹具缺少本轮随机身份".into());
    }
    let plan = Plan { project: project.clone(), directory: output.join("game"), nonce: nonce.into() };
    plan.check_owner()?;
    PLAN.set(plan).map_err(|_| "当前作者进程已经登记过游戏故障验收".into())
}

pub(crate) fn proof() -> Result<Value, String> {
    RECEIPT.get().cloned().ok_or("没有独立游戏异常退出与进程树收口回执")?
}

/// 只在原 run_prepared 已确认构建来源后标记游戏命令，不给 Cargo 或其他子进程注入许可。
pub(crate) fn configure(game: &mut Command, project: &Project, scene: Option<&str>) -> Result<(), String> {
    let Some(plan) = PLAN.get() else { return Ok(()); };
    if !project.same_session(&plan.project) || scene != Some(SCENE) {
        return Err("本轮游戏请求未指向原夹具场景".into());
    }
    plan.check_owner()?;
    fs::create_dir(&plan.directory).map_err(|e| format!("游戏证据目录必须为本轮独占：{e}"))?;
    game.env("NEW_EDITOR_GAME_SMOKE_DIR", &plan.directory).env(TOKEN, &plan.nonce);
    Ok(())
}

pub(super) struct Witness {
    plan: &'static Plan,
    launch: Result<Value, String>,
    interrupted: bool,
}

pub(super) fn observe(command: &Command, process: &JobProcess) -> Option<Witness> {
    let plan = PLAN.get()?;
    if !command.get_envs().any(|(key, value)| key == TOKEN && value == Some(OsStr::new(&plan.nonce))) {
        return None;
    }
    Some(Witness { plan, launch: record_launch(plan, command, process), interrupted: false })
}

fn record_launch(plan: &Plan, command: &Command, process: &JobProcess) -> Result<Value, String> {
    let handle = process.validation_root()?.as_raw_handle();
    let mut image = vec![0u16; 32768];
    let mut length = image.len() as u32;
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY：原宿主持有 CreateProcessW 返回的句柄，调用期内借用有效，输出均有专属缓冲区。
    if unsafe {
        GetProcessId(handle) != process.pid()
            || GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) == 0
            || QueryFullProcessImageNameW(handle, 0, image.as_mut_ptr(), &mut length) == 0
    } {
        return Err(format!("无法核对本轮游戏进程身份：{}", std::io::Error::last_os_error()));
    }
    let executable = PathBuf::from(OsString::from_wide(&image[..length as usize]))
        .canonicalize().map_err(|e| e.to_string())?;
    if command.get_current_dir() != Some(plan.project.root.as_path())
        || executable != Path::new(command.get_program()).canonicalize().map_err(|e| e.to_string())?
    {
        return Err("本轮游戏实际映像或工作目录不匹配".into());
    }
    let created = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    let record = json!({
        "parent_pid":std::process::id(), "pid":process.pid(), "created_filetime":created,
        "executable":executable, "project_id":plan.project.id, "project_root":plan.project.root,
        "nonce":plan.nonce, "scene_id":SCENE,
    });
    let file = fs::File::create_new(plan.directory.join("launch.json")).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(file, &record).map_err(|e| e.to_string())?;
    Ok(record)
}

impl Witness {
    pub(super) fn poll(&mut self, process: &JobProcess, control: &super::BuildControl) {
        if self.interrupted || self.launch.is_err() || !self.plan.directory.join("game.json").exists() {
            return;
        }
        // 归属变化或报告拒绝时不注入，等待游戏自己的有限验收超时退出，并保留具体失败。
        match self.interrupt(process, control) {
            Ok(()) => self.interrupted = true,
            Err(error) => self.launch = Err(error),
        }
    }

    fn interrupt(&self, process: &JobProcess, control: &super::BuildControl) -> Result<(), String> {
        let plan = self.plan;
        if plan.directory.canonicalize().map_err(|e| e.to_string())? != plan.directory {
            return Err("游戏证据目录已被替换".into());
        }
        let report = crate::native_validation::verify_game(&plan.project.root, &plan.directory)?;
        check_ready(&report, self.launch.as_ref().map_err(Clone::clone)?, process.pid())?;
        plan.check_owner()?;
        control.check()?;
        // Windows 可能把无窗口控制台宿主计入 Job。用原句柄核对成员身份，计数仅用于确认存活和清退。
        let root = process.validation_root()?;
        let active = process.active_processes()?;
        if active == 0 { return Err("游戏专用 Job 已空，拒绝注入".into()); }
        if process.try_exit()?.is_some() { return Err("游戏根进程已退出，拒绝注入".into()); }
        // SAFETY：只结束启动时持有、经自有场景就绪回执确认的根句柄，不用 PID 重开进程。
        if unsafe { TerminateProcess(root.as_raw_handle(), EXIT_CODE) } == 0 {
            return Err(format!("本轮游戏终止失败：{}", std::io::Error::last_os_error()));
        }
        eprintln!("保存核验：已核对专用 Job 内的原游戏句柄，根 PID {}，中断前活动进程数 {active}", process.pid());
        Ok(())
    }

    /// run_owned 已确认根句柄有退出码、Job 归零且两个日志线程全部收口。
    pub(super) fn finish(self, code: u32, active: u32) {
        let result = self.launch.and_then(|record| exit_proof(record, self.interrupted, code, active));
        let _ = RECEIPT.set(result);
    }
}

fn exit_proof(mut record: Value, interrupted: bool, code: u32, active: u32) -> Result<Value, String> {
    if !interrupted || code != EXIT_CODE || active != 0 {
        return Err(format!("未确认本轮游戏异常退出，退出码 {code}，剩余 {active} 个进程"));
    }
    record["exit_code"] = json!(code);
    record["active_processes"] = json!(active);
    Ok(record)
}

fn check_ready(report: &Value, launch: &Value, pid: u32) -> Result<(), String> {
    if report["scene_id"] != SCENE || report["interrupt"] != *launch || launch["pid"] != pid {
        return Err("游戏就绪回执不属于本轮场景和进程".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_must_match_the_game_and_this_launch() {
        let launch = json!({"pid":42,"nonce":"current","created_filetime":1,"executable":"current.exe"});
        let mut report = json!({"scene_id":SCENE,"interrupt":launch});
        assert!(check_ready(&report, &launch, 42).is_ok());
        assert!(check_ready(&report, &launch, 43).is_err());
        for field in ["nonce", "created_filetime", "executable"] {
            let mut stale = report.clone();
            stale["interrupt"][field] = json!("earlier");
            assert!(check_ready(&stale, &launch, 42).is_err());
        }
        report["scene_id"] = json!("other");
        assert!(check_ready(&report, &launch, 42).is_err());
    }

    #[test]
    fn normal_exit_cleanup_or_live_descendants_are_not_an_owned_interruption() {
        for (requested, code, active) in [(true, 0, 0), (true, 1, 0), (false, EXIT_CODE, 0), (true, EXIT_CODE, 1)] {
            assert!(exit_proof(json!({}), requested, code, active).is_err());
        }
        let proof = exit_proof(json!({"pid":42}), true, EXIT_CODE, 0).unwrap();
        assert_eq!(proof, json!({"pid":42, "exit_code":EXIT_CODE, "active_processes":0}));
    }
}
