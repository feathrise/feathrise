# 正式作者验收夹具

`scene/probe.glb` 与 `scene/albedo.png` 从原 `feathrise/guest/assets/scene/` 原样迁入。`--native-report` 将模型与贴图复制到自建验收工程，检查模型、材质和贴图的加载与热更新。动画编辑测试也使用这两份素材，`--project-browser-report` 还会复用其中的贴图。普通新建工程不会复制这些测试文件。

本目录自有测试素材采用 [MIT](../../LICENSE-MIT) 或 [Apache-2.0](../../LICENSE-APACHE)，由使用者任选其一；许可覆盖本目录及其子目录。
