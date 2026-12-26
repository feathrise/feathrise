# Feathrise（羽立）

**简体中文** · [English](README.en.md)

**Feathrise 是一款基于 Bevy 的开源 3D 编辑器。** 在同一个工作台里搭建场景、编辑 GLB、制作角色动画，再用自己的 Rust 工程试玩。编辑器和工程共用 [Feathrise SDK](https://github.com/feathrise/feathrise_runtime) 加载场景。

[**下载 Windows 预览版**](https://github.com/feathrise/feathrise/releases) · [快速开始](#快速开始) · [网格编辑](#三种网格编辑入口) · [工程预览](#工程-3d-预览) · [从源码启动](#从源码启动) · [使用说明](docs/使用说明.md)

本文介绍当前源码的功能。使用已发布的预览版时，请对照[版本表](#bevy-版本对应表)和对应版本的发行说明。

## 快速开始

1. 打开 Windows x86_64 预览版，或[从源码启动](#从源码启动)。新建一个空工程。已有工程可以直接打开工程目录或 `feathrise.toml`。
2. 在左侧「场景」中新建场景，选择「当前场景设为启动场景」。切到「场景树」，右键「主场景 · scene.glb」，选择「新建 → 立方体」。
3. 选中立方体，按 `Tab` 进入网格编辑，按 `3` 切到面模式，点选一个面并拖动手柄调整形状。再按 `Tab` 返回对象模式，保存场景。
4. 在「编辑器 3D」点击「启动」。空工程的自由相机支持 `WASD` 移动、`Q` / `E` 升降和按住右键环视。想先试玩未保存的修改，可切到[工程 3D](#工程-3d-预览)。

构建工程需要 Rust/Cargo、MSVC 构建工具和 Windows SDK。首次构建时 Cargo 会获取缺少的依赖。可在顶栏的构建菜单中选择「检查构建环境」，在工程日志查看结果。

## 高性能地形、植被与水域

- **Geometry Clipmap 地形 LOD。** 相机附近保留精细地形，远处使用更粗的环带。稀疏高度页按需加载，显示与碰撞可分别设置 LOD。
- **局部体素地形（预览）。** 用三维笔刷挖掘、填充和平滑，制作洞穴、洞道与悬挑地形。密度数据分块存储，雕刻后只重建受影响的区域，近处显示精细网格，远处使用简化网格。
- **GPU 植被。** 用密度笔刷绘制草地和作物。草叶采用 GPU 实例化和四级 LOD，植被预设可配置随风摆动。
- **大规模树木与灌木。** 林带实例共享网格和材质，按距离切换模型细节。树位随相机移动保持稳定，近处实例可按预设启用碰撞。
- **动态水域。** 刷绘湖泊和池塘，用三维样条制作河流、急流和瀑布。水面几何在后台生成并分块上传，静水按地形裁出岸线，GPU 渲染波浪和交互波纹。

![《剑与侠客》工程中的静水编辑，视口显示水面和岸边植被，右侧属性面板显示水位](docs/media/still-water-editing.jpg)

*《剑与侠客》工程实拍。可从场景树选中静水，在属性面板调整水位或从地形取水位。*

## 场景制作、建模与角色

在「场景树」空白处右键，点击「选择已有 GLB」即可摆放工程模型。右键模型可在文件窗口定位源 GLB。

要复用一整组布景，在「场景」中选中另一个场景，点击「添加为子场景」。要独立修改一份布景，可用「复制为新场景…」。副本有自己的场景数据和动画，仍与原场景共享外部模型和贴图。[场景复制说明](docs/使用说明.md#复制场景)

### 三种网格编辑入口

选中可编辑网格后按 `Tab`。三个入口共用点、边、面工具，按 `1` / `2` / `3` 切换，按 `G` / `R` / `S` 移动、旋转或缩放。按 `Esc` 取消当前操作。各标签分别保留视角和编辑状态。[选择、变换与保存](docs/使用说明.md#编辑网格与保存修改)

| 从哪里进入 | 修改与保存范围 |
| --- | --- |
| 场景中的立方体、平面等内置网格 | 首次确认有效修改后转成可编辑网格，随当前场景保存到 `scene.glb`。撤销这次修改可恢复创建参数。 |
| 场景中引用的 GLB | 选中源节点编辑几何。拖动时预览当前实例，确认后同场景中引用这个节点的其他实例陆续更新。保存场景时写回源 GLB。 |
| 从「文件」单独打开 GLB | 在文件标签内编辑和撤销，保存到该 GLB。适合制作可供多个场景引用的模型。 |

**只想移动一棵树时，选中整件摆放。** 如果进入树干的源节点修改形状，所有引用该节点的树都会受影响。右侧「属性」显示当前写入范围，切换「源 GLB」「当前场景」或「世界」只改变变换数值的参考系。

### 建模、UV 与材质

- **调整形状和布线。** 用 X 对称同步编辑两侧，挤出选面、滑移或桥接边环、按距离合并顶点、将相邻三角面转为四边面。可用雕刻笔刷调整表面，通过「网格检查」定位问题，再按需修复法线。[建模工具](docs/使用说明.md#角色建模工具)
- **精确定位和组合对象。** 输入位移、角度和各轴缩放，设置旋转枢轴或对象原点，把选区吸附到点、边或面。可将选面分离为新对象，合并两个网格，或用封闭实体做并集、差集和交集。[精确建模](docs/使用说明.md#精确定位设置原点和吸附) · [用立方体开槽](docs/使用说明.md#合并分离和布尔运算)
- **保留基础网格。** 组合镜像、实体化、多段倒角、细分和阵列修改器，切回「编辑基础」继续调整。需要把结果固化为几何时再点「应用」。[修改器](docs/使用说明.md#保留可编辑的基础网格)
- **展开 UV 和绘制贴图。** 打开「UV 与材质 → UV 编辑器」，标记接缝、按缝展开、排列 UV 岛并检查重叠和拉伸。回到三维视口可给选面分配颜色或图片材质、直接绘制贴图，也可用材质节点组合颜色。[UV 操作步骤](docs/使用说明.md#编辑-uv-岛和接缝) · [材质与贴图](docs/使用说明.md#给选面上色和绘制贴图)
- **检查模型细节。** 分别设置显示与碰撞 LOD，在同一机位对照原始网格、当前档位、三角线和面数。需要外部建模时，可[用 Blender 编辑单个网格](docs/使用说明.md#在-blender-编辑单个网格)，保存后在原位置查看结果。

### 角色制作

在独立 GLB 标签的「GLB树」中右键文件根节点，选择「新建 → 基础人形」，从 T 或 A 姿势开始建模。保存后可用内置标准人形或工程中的兼容骨架绑骨。使用 Blender 绑骨时需提供参考文件。已蒙皮模型支持刷权重、平滑和镜像，可在同一动作帧对照修改前后的变形。

在兼容的已绑骨人形 GLB 中选择「新建 → 基础动作」，可生成待机、行走和奔跑片段，再在时间轴调整关键帧。行走和奔跑是原地动作，角色在场景中的位移由工程控制。[创建人形与基础动作](docs/使用说明.md#创建人形与基础动作)

手动编辑骨架时可为整条分支改名、在骨链中间插骨、调整局部滚转，或溶解关节、将权重并入父骨。制作动作时可给手腕创建控制器，用双骨 IK 指定手和肘的方向，再把约束结果烘焙为新片段，保留原动作。[骨架与蒙皮](docs/使用说明.md#手动搭骨架和修正蒙皮) · [控制器与烘焙](docs/使用说明.md#用控制器驱动骨骼并烘焙动作)

在角色之间复用资源时，可以校正人形骨骼映射、批量转入同一来源的多段动作，或将对齐的服装绑定到身体骨架。用 XYZ 曲线调整旋转，用骨骼遮罩组合动作，再为新片段标记事件。状态机可用一维混合空间在走、跑之间过渡。[模型动作和动画状态机](docs/使用说明.md#模型动作和动画状态机) · [添加事件和组合动作](docs/使用说明.md#添加事件和组合动作)

### 场景动画

在场景树右键「主场景 · scene.glb」，选择「新建 → 动画」。用视口手柄或属性栏数值调整当前帧的姿势，再为位置、旋转和缩放轨道插入关键帧。一个主场景 GLB 可以保存多个片段，支持改名、复制、删除，以及单次、循环和往返播放。

同一片段可以同时控制内置网格和外部 GLB 的整件摆放。在时间轴里展开对象可查看各条轨道，切换对象时播放头保持在当前帧。[用关键帧制作升降台](docs/使用说明.md#制作场景动画)

![渲染模式下使用移动手柄编辑立方体的场景动画，底部显示位置、旋转和缩放轨道](docs/media/scene-animation-rendered.png)

*《剑与侠客》工程实拍。在第 24 帧调整立方体的位置，右侧属性栏显示当前姿势。*

还可在实体和线框模式下检查动画。

![实体模式下的场景动画，视口显示灰模、参考网格和缩放手柄](docs/media/scene-animation-solid.png)

![线框模式下的场景动画，视口显示网格边线和选中对象的缩放手柄](docs/media/scene-animation-wireframe.png)

## 光追、DLSS 与 FSR

场景可切换动态天空和天空盒，并分别调整漫反射补光和镜面反射强度。

- **Bevy Solari 混合光追。** 在兼容的 Vulkan 设备上，为接入的地形和静态几何提供实时光照，并与光栅画面合成。
- **NVIDIA DLSS。** 通过可选特性接入超分辨率、光线重建（Ray Reconstruction）和 2× 帧生成。
- **AMD FSR（实验）。** FSR 3 超分辨率与 FSR 3.1 帧生成可分别启用。

Windows 单文件预览版编入 `raytracing`。DLSS 与 FSR 通过 Cargo 特性按需构建，实际可用性取决于显卡、驱动和对应的厂商组件。 [SDK 构建与运行条件](https://github.com/feathrise/feathrise_runtime#构建与运行前提)

## 剧情演出

右键场景根节点，选择「新建 → 剧情演出」。在时间轴上编排镜头、角色动作、物件移动、字幕和 Yarn 对白。「场景动画」轨还能控制已保存的场景片段，安排播放、暂停或继续。用工程触发规则播放过场，也可用同一份演出通过 FFmpeg 导出 H.264 视频。[制作剧情演出](docs/使用说明.md#制作剧情演出) · [导出视频](docs/使用说明.md#导出宣传片)

## 更高效的 Rust 开发方式

### 工程 3D 预览

| 想查看的内容 | 操作 | 运行时使用的内容 |
| --- | --- | --- |
| 保存后的工程 | 「编辑器 3D → 启动」 | 独立进程读取已保存的工程与场景数据。 |
| 正在编辑的场景 | 等兼容工程的「工程 3D」就绪，点击「预览」 | 常驻工程使用进入预览时的场景草稿，保留原有的运行世界。 |

工程 SDK 支持 `scene-tree-v1` 时，「工程 3D」的场景树还可查看只读的窗口相机、命名灯光和工程对象。

预览在独立窗口中运行，可切换网格和碰撞网格显示。编辑器仍可继续修改，点击「返回」后再将新草稿同步到工程。预览和返回都不会自动保存。

![《剑与侠客》的工程 3D 预览画面，角色位于树林和草地之间](docs/media/rpg-scene-runtime.png)

### 工程工具

- **自定义组件。** 工程 3D 连接后，在属性栏为同一模型的不同摆放分别配置工程注册的组件，随场景保存。[给两个宝箱设置不同奖励](docs/使用说明.md#给单个摆放添加自定义组件)
- **交互与规则。** 在「交互」中定义地点、工程变量和触发规则。例如进入指定区域时播放一段演出。当前场景的变量和触发规则从「场景树 → 场景配置」编辑。[规则示例](docs/使用说明.md#工程变量与触发规则)
- **界面布局。** 在「文件」中新建界面布局，使用画布或源码编辑原生 Bevy `bsn!`，保存为工程可直接引用的 Rust 模块。[制作界面布局](docs/使用说明.md#制作界面布局)
- **扩展与导出。** 使用[作者插件](docs/作者插件.md)扩展工作台。Windows 下可将已保存的工程[导出为独立运行目录](docs/使用说明.md#工程导出)。

### 构建配置与工程特性

在顶栏选择 `Debug` 或 `Release`，并选择 `DX` 或 `Cargo`。「特性」菜单读取当前工程的 `Cargo.toml`，勾选后点击「应用」，由 `default` 启用的条目会标明来源。

| 构建配置 | 工程 Cargo 特性 |
| --- | --- |
| ![工程 3D 顶栏的构建配置菜单，当前选择 Debug 和 Cargo](docs/media/project-3d-build-menu.png) | ![工程 3D 的特性菜单，raytracing 标记为由 default 启用](docs/media/project-3d-cargo-features.png) |

- **保存源码，后台编译。** 开启自动编译后，在工作台或外部 IDE 保存代码即可触发 DX（Dioxus CLI）或原生 Cargo 构建。点击诊断可跳转到源码行列，构建成功后由开发者确认应用新版本。模型和贴图改动走资源热重载。
- **保留运行状态调参数。** 兼容的 Debug 工程使用 DX 时，可在编辑态为显式登记的无参纯数值函数应用函数体补丁，保留当前运行状态。结构或依赖改动走完整构建，确认应用后重启工程预览。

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

使用这份配置启动编辑器后，新建工程默认继承本地 SDK 和补丁路径。`sdk-source.toml` 可单独指定新工程的依赖来源，编辑器本身仍使用 Cargo 配置。单文件版自带打包时的工程模板与锁文件。[本地配置说明](docs/开发与验收.md#本地源码覆盖) · [SDK 来源](docs/使用说明.md#sdk-来源)

当前公开源码不提供 Feathrise 正式 Logo，默认构建无需品牌文件。需要使用自己有权使用的品牌素材时，见[可选自有品牌构建](docs/开发与验收.md#可选自有品牌构建)。

## 使用与开发

[使用说明](docs/使用说明.md) · [作者插件与接口](docs/作者插件.md) · [开发与验收](docs/开发与验收.md) · [Windows CI](docs/ci.md)

## 源码结构

[`EditorAuthoringPlugins`](crates/feathrise_editor_authoring/src/lib.rs) 统一装配编辑工具。[场景库](crates/feathrise_editor_scene/src/lib.rs)协调场景会话，[网格会话](crates/feathrise_editor_mesh_session/src/lib.rs)和[投影](crates/feathrise_editor_mesh_projection/src/lib.rs)供三个网格入口共用。[工程预览插件](crates/feathrise_editor_embedded_preview/src/lib.rs)负责草稿显示和试玩切换，工程进程由宿主管理。

```text
src/                宿主、工程管理、作者装配与运行进程生命周期
crates/             场景、视口、建模、环境、工程管理和插件接入
assets/             内嵌工具图标与链接代理源码
templates/empty/    空工程源码、Cargo 清单和锁
build/              运行资源清单
tests/fixtures/     中性测试素材
docs/               使用、开发与 CI 文档
```

`build.rs` 与 `build/` 是编译输入。`Cargo.lock` 随编辑器源码维护。构建缓存 `target/`、本地验收产物 `.local/` 和本机依赖覆盖均已忽略。

自有源码、工具图标和测试素材采用 [MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE) 双许可，可任选其一。品牌使用条件与第三方归属见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

## 支持项目

如果你喜欢 Feathrise，欢迎在 GitHub 给项目点个 ⭐ Star。你的支持是我坚持更新的动力！ [前往 Feathrise 仓库](https://github.com/feathrise/feathrise)
