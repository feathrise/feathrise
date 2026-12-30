# Feathrise（羽立）

**简体中文** · [English](README.en.md)

**Feathrise 是一款基于 Bevy 的开源 3D 编辑器。** 你可以在同一个工作台里搭建场景、编辑 GLB 模型、制作动画，再用自己的 Rust 工程试玩。编辑器和工程共用 [Feathrise SDK](https://github.com/feathrise/feathrise_runtime) 加载场景。

[**下载 Windows 预览版**](https://feathrise.github.io/download/) · [官网](https://feathrise.github.io/) · [使用手册](https://feathrise.github.io/docs/) · [实战教程](https://feathrise.github.io/tutorials/) · [SDK 指南](https://feathrise.github.io/api/) · [从源码启动](#从源码启动)

## 快速开始

1. 在开始页新建工程。打开「场景」，新建场景，点「当前场景设为启动场景」。
2. 在「场景树」中右键主场景，选择「新建 → 立方体」，按 `Ctrl+S` 保存。
3. 在「编辑器 3D」点「启动」，用 `WASD` 移动自由相机。首次运行工程需要[构建工具](#从源码启动)。

### 场景动画

试着把刚才的立方体做成一座[升降台](https://feathrise.github.io/tutorials/)。在时间轴上记录两个高度，再画出触发区域。你一靠近，平台就升起来，离开后又落回原处。还可以编排镜头、动画和对白，[把这段演出拍成短片](https://feathrise.github.io/tutorials/cinematic.html)。

![《剑与侠客》工程中的场景动画与关键帧](docs/media/scene-animation-rendered.png)

### 工程 3D 预览

在兼容工程中，切到「工程 3D」就能试玩尚未保存的场景草稿，点「返回」接着改。预览和返回都不会自动保存。「编辑器 3D → 启动」运行已保存的工程。[工程与视口](https://feathrise.github.io/docs/next/projects.html)

## 场景制作、建模与角色

在场景树里组织物件和子场景，直接编辑网格、UV 和材质。给角色绑骨、刷蒙皮权重，编辑动作，再用状态机衔接走路和奔跑。[网格建模](https://feathrise.github.io/docs/next/modeling.html) · [角色制作](https://feathrise.github.io/docs/next/character.html) · [模型动作](https://feathrise.github.io/docs/next/animation.html)

## 高性能地形、植被与水域

用笔刷雕出山坡，画出湖泊、河流和瀑布，再沿岸种上草木。地形按距离切换细节层级，草叶由 GPU 批量绘制。[地形与水域手册](https://feathrise.github.io/docs/next/terrain.html)

![《剑与侠客》工程中的静水与岸边植被](docs/media/still-water-editing.jpg)

### 光追、DLSS 与 FSR

兼容设备可使用 Bevy Solari 混合光追。DLSS 和实验性 FSR 通过 Cargo 特性选用，实际支持取决于设备、驱动和厂商组件。[SDK 构建与运行条件](https://github.com/feathrise/feathrise_runtime#构建与运行前提)

## Bevy 版本对应表

当前源码和[空工程模板](templates/empty)使用 Bevy 0.20.1。[开发版手册](https://feathrise.github.io/docs/next/)包含尚未发行的功能。使用预览版时，按「关于」里的版本号选择手册。[历史版本与发行说明](https://github.com/feathrise/feathrise/releases)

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

新建工程默认继承本地 SDK 和补丁路径。`sdk-source.toml` 只影响新工程，编辑器本身使用 Cargo 配置。[本地配置](docs/开发与验收.md#本地源码覆盖) · [SDK 来源](https://feathrise.github.io/docs/next/config.html#sdk-来源)

## 开发文档

[作者插件与接口](docs/作者插件.md) · [开发与验收](docs/开发与验收.md) · [Windows CI](docs/ci.md) · [编辑器插件装配](crates/feathrise_editor_authoring/src/lib.rs)

源码许可　[MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE) · [第三方与资源说明](THIRD_PARTY_NOTICES.md)

## 支持项目

如果你喜欢 Feathrise，欢迎在 GitHub 给项目点个 ⭐ Star。你的支持是我坚持更新的动力！ [前往 Feathrise 仓库](https://github.com/feathrise/feathrise)
