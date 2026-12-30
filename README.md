# Feathrise（羽立）

**简体中文** · [English](README.en.md)

Feathrise 是基于 Bevy 的开源 3D 编辑器。你可以搭建场景、编辑 GLB、制作动画，并用自己的 Rust 工程试玩。编辑器和工程共用 [Feathrise SDK](https://github.com/feathrise/feathrise_runtime) 加载场景。

[官网](https://feathrise.github.io/) · [下载 Windows 预览版](https://feathrise.github.io/download/) · [按版本查阅手册](https://feathrise.github.io/docs/) · [实战教程](https://feathrise.github.io/tutorials/) · [SDK 指南](https://feathrise.github.io/api/) · [从源码启动](#从源码启动)

## 快速开始

在开始页新建工程，打开「场景」并创建启动场景。在「场景树」右键主场景，新建立方体，按 `Ctrl+S` 保存。在「编辑器 3D」点「启动」，用 `WASD` 移动自由相机。首次运行工程需要[构建工具](#从源码启动)。

[开发版手册](https://feathrise.github.io/docs/next/)跟随源码更新，包含尚未发行的功能。使用预览版时，请按「关于」中的版本号[选择手册](https://feathrise.github.io/docs/)。历史安装包和发行说明见 [GitHub Releases](https://github.com/feathrise/feathrise/releases)。

## 场景制作、建模与角色

在场景树组织物件和子场景，直接编辑网格、UV 和材质。角色工具支持骨骼、蒙皮、动作编辑和状态机。[网格建模](https://feathrise.github.io/docs/next/modeling.html) · [角色制作](https://feathrise.github.io/docs/next/character.html) · [模型动作](https://feathrise.github.io/docs/next/animation.html)

### 场景动画

在时间轴记录物件变换，用区域触发片段，或把镜头、动画和对白编排成演出。[制作升降台](https://feathrise.github.io/tutorials/) · [导出短片](https://feathrise.github.io/tutorials/cinematic.html)

![《剑与侠客》工程中的场景动画与关键帧](docs/media/scene-animation-rendered.png)

### 工程 3D 预览

「编辑器 3D → 启动」运行已保存的工程。兼容工程可在「工程 3D」预览当前场景草稿，返回后继续编辑。预览和返回都不会自动保存。[工程与视口](https://feathrise.github.io/docs/next/projects.html)

## 高性能地形、植被与水域

用笔刷雕刻地形和种植草木，绘制湖泊、河流和瀑布。[地形与水域手册](https://feathrise.github.io/docs/next/terrain.html)

![《剑与侠客》工程中的静水与岸边植被](docs/media/still-water-editing.jpg)

### 光追、DLSS 与 FSR

兼容设备可使用 Bevy Solari 混合光追。DLSS 和实验性 FSR 通过 Cargo 特性选用，实际支持取决于设备、驱动和厂商组件。[SDK 构建与运行条件](https://github.com/feathrise/feathrise_runtime#构建与运行前提)

## Bevy 版本对应表

当前源码和[空工程模板](templates/empty)使用 Bevy 0.20.1。下表列出各预览版配套的 SDK。

| Bevy 版本 | Feathrise 编辑器版本 | `feathrise_runtime` SDK |
| --- | --- | --- |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.4.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.4.0-preview.1) | [GitHub 标签 0.4.0](https://github.com/feathrise/feathrise_runtime/tree/0.4.0) |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.3.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.3.0-preview.1) | [GitHub 固定提交 fb5efca](https://github.com/feathrise/feathrise_runtime/tree/fb5efcabc23b4a48b42e7b7df23e9e63d328eb71) |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.2.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.2.0-preview.1) | [0.2.0](https://crates.io/crates/feathrise_runtime/0.2.0) · [GitHub Release](https://github.com/feathrise/feathrise_runtime/releases/tag/0.2.0) |
| [0.19.1](https://crates.io/crates/bevy/0.19.1) | [0.1.0-preview.2](https://github.com/feathrise/feathrise/releases/tag/0.1.0-preview.2)、[0.1.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.1.0-preview.1) | [0.1.0](https://crates.io/crates/feathrise_runtime/0.1.0) |

## 从源码启动

需要 Rust/Cargo 1.97.1 或更新版本。Windows 还需要 MSVC x64/x86 构建工具和 Windows SDK，链接器使用 Rust 工具链中的 `rust-lld`。

### 本地源码联调

在本机开发时，使用版本配套的编辑器、[SDK](https://github.com/feathrise/feathrise_runtime) 和[补丁](https://github.com/feathrise/feathrise_patches)。三个工作树放在同一父目录下。

```text
feathrise/
feathrise_runtime/
feathrise_patches/
```

在 `feathrise/` 中执行以下命令。首次配置时从[示例](.cargo/local-sdk.example.toml)创建本地覆盖，已有配置会保留。

```powershell
if (-not (Test-Path .cargo/local-dev.toml)) {
    Copy-Item .cargo/local-sdk.example.toml .cargo/local-dev.toml
}
cargo fetch
cargo check --locked -p feathrise_host
cargo run --locked
```

本地覆盖使用独立锁 `.local/sdk/Cargo.lock`。调整配置后，用 `cargo metadata --locked --format-version 1` 检查 SDK 和补丁的 `manifest_path` 是否指向同级源码。编辑器可执行文件位于 `target/debug/feathrise.exe`。

使用这份配置启动编辑器后，新建工程默认继承本地 SDK 和补丁路径。`sdk-source.toml` 可单独指定新工程的依赖来源，编辑器本身仍使用 Cargo 配置。单文件版自带打包时的工程模板与锁文件。[本地配置说明](docs/开发与验收.md#本地源码覆盖) · [SDK 来源](https://feathrise.github.io/docs/next/config.html#sdk-来源)

当前公开源码不提供 Feathrise 正式 Logo，默认构建无需品牌文件。需要使用自己有权使用的品牌素材时，见[可选自有品牌构建](docs/开发与验收.md#可选自有品牌构建)。

## 开发文档

[作者插件与接口](docs/作者插件.md) · [开发与验收](docs/开发与验收.md) · [Windows CI](docs/ci.md) · [编辑器插件装配](crates/feathrise_editor_authoring/src/lib.rs)

`build.rs` 与 `build/` 是编译输入。`Cargo.lock` 随编辑器源码维护。构建缓存 `target/`、本地验收产物 `.local/` 和本机依赖覆盖均已忽略。

自有源码、工具图标和测试素材采用 [MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE) 双许可，可任选其一。第三方归属见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

## 支持项目

如果你喜欢 Feathrise，欢迎在 GitHub 给项目点个 ⭐ Star。你的支持是我坚持更新的动力！ [前往 Feathrise 仓库](https://github.com/feathrise/feathrise)
