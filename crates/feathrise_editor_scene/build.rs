//! 由本地 Cargo 配置启用 Bevy 补丁提供的实例映射接口。

fn main() {
    const MAPPING: &str = "FEATHRISE_LOCAL_WORLD_INSTANCE_MAPPING";
    println!("cargo::rerun-if-env-changed={MAPPING}");
    // 本地配置同时选择补丁和独立锁。未启用覆盖时仍可使用标准 Bevy 构建。
    if std::env::var(MAPPING).as_deref() == Ok("1") {
        println!("cargo::rustc-cfg=feathrise_world_instance_mapping");
    }
}
