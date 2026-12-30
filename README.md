# Feathrise（羽立）

**简体中文** · [English](README.en.md)

Feathrise 是基于 Bevy 的开源 3D 编辑器，可搭建场景、编辑 GLB、制作动画，并在自己的 Rust 工程中试玩。编辑器与工程共用 [Feathrise SDK](https://github.com/feathrise/feathrise_runtime) 加载场景。

[官网](https://feathrise.github.io/) · [下载 Windows 预览版](https://feathrise.github.io/download/) · [按版本查阅手册](https://feathrise.github.io/docs/) · [实战教程](https://feathrise.github.io/tutorials/) · [SDK 指南](https://feathrise.github.io/api/) · [从源码启动](#从源码启动)

## 快速开始

在开始页新建工程，打开「场景」并创建启动场景。在「场景树」右键主场景，新建立方体，按 `Ctrl+S` 保存。在「编辑器 3D」点「启动」，用 `WASD` 移动自由相机。首次运行工程需要[构建工具](#从源码启动)。

[开发版手册](https://feathrise.github.io/docs/next/)包含尚未发行的功能。预览版用户可按「关于」中的版本号[选择手册](https://feathrise.github.io/docs/)。历史安装包和发行说明见 [GitHub Releases](https://github.com/feathrise/feathrise/releases)。

## 场景制作、建模与角色

在场景树组织物件和子场景，直接编辑网格、UV 和材质。角色工具支持骨骼、蒙皮、动作编辑和状态机。[网格建模](https://feathrise.github.io/docs/next/modeling.html) · [角色制作](https://feathrise.github.io/docs/next/character.html) · [模型动作](https://feathrise.github.io/docs/next/animation.html)

### 场景动画

在时间轴记录物件变换，用区域触发片段，或把镜头、动画和对白编排成演出。[制作升降台](https://feathrise.github.io/tutorials/) · [导出短片](https://feathrise.github.io/tutorials/cinematic.html)

![《剑与侠客》工程中的场景动画与关键帧](docs/media/scene-animation-rendered.png)

### 工程 3D 预览

「编辑器 3D → 启动」运行已保存的工程。兼容工程可在「工程 3D」预览草稿，返回后继续编辑。预览和返回均不自动保存。[工程与视口](https://feathrise.github.io/docs/next/projects.html)

## 高性能地形、植被与水域

用笔刷雕刻地形和种植草木，绘制湖泊、河流和瀑布。[地形与水域手册](https://feathrise.github.io/docs/next/terrain.html)

![《剑与侠客》工程中的静水与岸边植被](docs/media/still-water-editing.jpg)

### 光追、DLSS 与 FSR

兼容设备可使用 Bevy Solari 混合光追。DLSS 和实验性 FSR 通过 Cargo 特性选用，实际支持取决于设备、驱动和厂商组件。[SDK 构建与运行条件](https://github.com/feathrise/feathrise_runtime#构建与运行前提)

## Bevy 版本对应表

当前源码和[空工程模板](templates/empty)使用 Bevy 0.20.1。

| Bevy 版本 | Feathrise 编辑器版本 | `feathrise_runtime` SDK |
| --- | --- | --- |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.4.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.4.0-preview.1) | [GitHub 标签 0.4.0](https://github.com/feathrise/feathrise_runtime/tree/0.4.0) |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.3.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.3.0-preview.1) | [GitHub 固定提交 fb5efca](https://github.com/feathrise/feathrise_runtime/tree/fb5efcabc23b4a48b42e7b7df23e9e63d328eb71) |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.2.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.2.0-preview.1) | [0.2.0](https://crates.io/crates/feathrise_runtime/0.2.0) · [GitHub Release](https://github.com/feathrise/feathrise_runtime/releases/tag/0.2.0) |
| [0.19.1](https://crates.io/crates/bevy/0.19.1) | [0.1.0-preview.2](https://github.com/feathrise/feathrise/releases/tag/0.1.0-preview.2)、[0.1.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.1.0-preview.1) | [0.1.0](https://crates.io/crates/feathrise_runtime/0.1.0) |

## 从源码启动

需要 Rust/Cargo 1.97.1 或更新版本。Windows 还需要 MSVC x64/x86 构建工具和 Windows SDK，链接器使用 Rust 工具链中的 `rust-lld`。

### 本地源码联调

将配套的编辑器、[SDK](https://github.com/feathrise/feathrise_runtime) 和[补丁](https://github.com/feathrise/feathrise_patches)检出到同一父目录下。

```text
feathrise/
feathrise_runtime/
feathrise_patches/
```

在 `feathrise/` 中运行。首次配置从[示例](.cargo/local-sdk.example.toml)创建本地覆盖，已有配置会保留。

```powershell
if (-not (Test-Path .cargo/local-dev.toml)) {
    Copy-Item .cargo/local-sdk.example.toml .cargo/local-dev.toml
}
cargo fetch
cargo check --locked -p feathrise_host
cargo run --locked
```

联调使用独立锁 `.local/sdk/Cargo.lock`。配置变更后，用 `cargo metadata --locked --format-version 1` 确认 SDK 和补丁的 `manifest_path` 指向同级源码。生成的编辑器位于 `target/debug/feathrise.exe`。

新建工程默认继承本地 SDK 和补丁路径。`sdk-source.toml` 只影响新工程，编辑器本身使用 Cargo 配置。单文件版内嵌工程模板和锁文件。[本地配置](docs/开发与验收.md#本地源码覆盖) · [SDK 来源](https://feathrise.github.io/docs/next/config.html#sdk-来源)

公开源码不含 Feathrise 正式 Logo。默认构建无需品牌文件。如需使用已获授权的素材，见[自有品牌构建](docs/开发与验收.md#可选自有品牌构建)。

## 开发文档

[作者插件与接口](docs/作者插件.md) · [开发与验收](docs/开发与验收.md) · [Windows CI](docs/ci.md) · [编辑器插件装配](crates/feathrise_editor_authoring/src/lib.rs)

`build.rs` 和 `build/` 参与构建。Git 跟踪 `Cargo.lock`，忽略构建缓存 `target/`、本地验收产物 `.local/` 和本机依赖覆盖。

自有源码、工具图标和测试素材采用 [MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE) 双许可，可任选其一。第三方归属见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

## 支持项目

如果你喜欢 Feathrise，欢迎在 GitHub 给项目点个 ⭐ Star。你的支持是我坚持更新的动力！ [前往 Feathrise 仓库](https://github.com/feathrise/feathrise)
