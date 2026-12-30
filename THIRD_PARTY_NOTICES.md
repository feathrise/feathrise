# Feathrise 第三方与资源说明

Feathrise 自有源码、模板源码、工具图标和测试素材采用 [MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE) 双许可，可任选其一。模板授权不替使用者选择其工程全部代码和素材的许可证。

公开源码不包含 Feathrise 正式 Logo。Logo 单独适用下文的品牌使用条件，不在源码双许可范围内。

## 工具图标与测试素材

以下自有资源递归适用 [MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE)，使用者可任选其一：

| 源码路径 | 内容 |
| --- | --- |
| [assets/icons/editor/](assets/icons/editor/) | 41 张工具、目录树及网格状态 PNG 图标 |
| [tests/fixtures/](tests/fixtures/) | 模型、贴图、资产引用和动画工作区测试文件及说明 |
| [crates/feathrise_editor_scene/tests/fixtures/](crates/feathrise_editor_scene/tests/fixtures/) | 植被模型，以及建筑、院落、地表、植被、水域和笔刷测试参数 |
| [crates/feathrise_editor_animation/tests/fixtures/](crates/feathrise_editor_animation/tests/fixtures/) | 动画与蒙皮测试模型及说明 |
| [crates/feathrise_editor_animation_controller/tests/fixtures/](crates/feathrise_editor_animation_controller/tests/fixtures/) | 动画混合测试模型和控制器配置 |

本项目使用这些素材进行测试，普通新建工程不会复制它们；这项使用方式不限制使用者按双许可复用素材。

## Feathrise 品牌使用条件

- 可以在项目启动画面、致谢页或网站上展示 Feathrise Logo，以表明项目使用了 Feathrise。
- 请勿将 Feathrise Logo 用作自己项目的标识，也不要暗示项目获得 Feathrise 官方认可或背书。
- 缩放 Logo 或图标时，请保持原始宽高比。

## 第三方组件

- 默认中文字体通过 [feathrise_runtime](https://github.com/feathrise/feathrise_runtime) 的 [feathrise_font](https://crates.io/crates/feathrise_font) 提供。字体为未修改的 Noto Sans CJK SC 可变字体，遵循 OFL-1.1；字体包的原 OFL 保留 Adobe 版权及 Reserved Font Name 声明。发行含该字体的编辑器时仍须附带这份许可。
- 编辑器使用 Bevy、公共 SDK 及 Cargo 声明的其他依赖。Cargo 获取的依赖遵循各自原许可；源码使用与程序发行应按实际提供的组件保留对应声明和原文。
- 修改版 Rust 依赖和 FidelityFX 原生补丁材料位于独立 [feathrise_patches](https://github.com/feathrise/feathrise_patches/tree/3c251d3530980b66e49b4748769db36ae9c6bd5a) 仓，保留各组件原许可与修改说明。SDK 的 [第三方说明](https://github.com/feathrise/feathrise_runtime/blob/a476d2374cdc0383efe25129e0003c8fd2733f01/THIRD_PARTY_NOTICES.md) 和 FSR 原生包锁定清单说明对应身份；使用原生包时，须保留其随包许可和修改说明。
- NVIDIA、Microsoft 等外部运行库按实际分发版本处理，Rust 封装的许可不覆盖这些厂商二进制。

本仓不保存开发仓库的全特性依赖审计快照。发行维护流程会提供适用的许可原文及逐包归属表；源码授权和来源说明不代替最终二进制分发范围的核对。
