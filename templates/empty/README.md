# 空工程

先[建一个场景](https://feathrise.github.io/docs/next/projects.html#第一次运行场景)，用工程自带的自由相机飞进去看看。

## 预览与运行

在「工程 3D」点「预览」试玩当前场景草稿，点「返回」继续编辑。在「编辑器 3D」点「启动」可独立运行已保存的工程。[启动与预览](https://feathrise.github.io/docs/next/projects.html#启动与预览)

编辑器以工程根目录为启动目录，和你在这里运行 `cargo run` 使用同一份资产。

分发时请保留[导出的完整目录](https://feathrise.github.io/docs/next/export.html#工程导出)，包括工程清单和启动配置。SDK 通过 EXE 同级的 `feathrise-export.json` 和 `feathrise.toml` 校验工程及资产根，移动整个包后仍从包内读取。

## 自由相机

`WASD` 前后左右移动，`Q` / `E` 降低或升高，按住右键移动鼠标环视。`M` 切换鼠标锁定，左 `Shift` 加速，滚轮调整移动速度。自由相机可以穿过地形和物件，方便检查场景。

工程清单的 `game_view` 提供斜向与俯视两种 3D 初始视角，进入后都可自由移动。`src/controller.rs` 安装 `FreeCameraPlugin`，只给场景的唯一主相机附加 `FreeCamera`。资源流送观察点随运行相机移动。「工程 3D」编辑时控制器暂停，编辑相机独立工作。返回编辑或窗口失焦会释放鼠标并清除移动惯性，重新进入时恢复运行相机姿态。

## SDK 与构建

本工程使用 Bevy 0.20.1。SDK 和补丁来源由工程的 `Cargo.toml` 和 `Cargo.lock` 决定。打开、保存或启动工程不会自动改写模板源码。要为后续新建的工程指定依赖，见 [SDK 来源](https://feathrise.github.io/docs/next/config.html#sdk-来源)。

沿用发行模板的锁文件时，可以离线创建和编辑工程。首次预览、启动或导出需要本机 Rust 工具链，Cargo 会按锁文件获取缺少的依赖。若所选来源改变了模板依赖，新建时会执行 `cargo fetch` 更新工程锁文件。本地源码使用 `--offline`。
