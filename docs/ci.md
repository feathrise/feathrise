# 编辑器 Windows CI

[Windows 工作流](../.github/workflows/windows-check.yml)使用 Bevy 0.20.1 和 Rust 1.97.1 或更新版本。每种 SDK 来源都对宿主和场景作者库运行 `cargo check --locked --tests`，分别检查默认特性和 `feathrise_host/validation`。

| 触发方式 | SDK 来源 |
| --- | --- |
| 分支推送、版本标签推送、Pull Request | 公开锁 `source` |
| 手动运行 | `sdk_source` 可选 `source`、`registry`、`both`，默认 `source` |

开发中的接口可能尚未发布到 crates.io。手动选择 `registry` 或 `both` 可检查已发布包。

## 独立源码检查

`source` 默认只检出编辑器，按[编辑器锁文件](../Cargo.lock)解析 SDK 和补丁的 Git 标签 `0.4.0`。[对应提交](开发与验收.md#依赖与本地源码)

仅未启用源码覆盖的 `source` 默认特性任务会额外检查[空工程模板](../templates/empty/)。Cargo 从仓库外运行，读取[模板锁文件](../templates/empty/Cargo.lock)。升级公开依赖时同步更新两份锁文件。

## 源码联调

在 **Settings → Secrets and variables → Actions → Variables** 设置下表任一变量，手动运行 `source` 或 `both` 即可启用三仓联调。

| 变量 | 值 |
| --- | --- |
| `FEATHRISE_SDK_REPOSITORY` | `feathrise/feathrise_runtime` |
| `FEATHRISE_SDK_REV` | 默认 `b831cc3e1aae2ab135c68133fffba5f38199e383` |
| `FEATHRISE_PATCH_REPOSITORY` | `feathrise/feathrise_patches` |
| `FEATHRISE_PATCH_REV` | 默认 `5ca1296316a95a607a3adbe161299d6a47774763` |

仓库名使用 `owner/repository`，修订号填写完整提交 ID。`source` 任务先检查格式，再核对检出提交和编辑器锁中的场景包版本，最后用临时 Cargo 路径覆盖生成联调锁并锁定编译。

`feathrise_runtime` 的包版本仍为 `0.2.0`，新增接口需编译验证。构建命令见 [README](../README.md#从源码启动) 和[开发与验收](开发与验收.md#本地源码覆盖)。

## crates.io 配方

`registry` 在独立检出中移除 SDK 的 Git 覆盖，重新解析依赖并确认 `feathrise_runtime` 来自 crates.io。已发布包需提供当前场景接口。历史配方见各版本的 Git 标签。[公开补丁配置](../.cargo/registry-sdk.toml)

## 跨运行缓存

Windows Runner 每次重新创建。工作流用固定提交的 `actions/cache` 保存两类缓存。

- 两种特性组合共用 `CARGO_HOME`（默认 `~/.cargo`）中的 registry 索引、crate 归档和 Git 依赖数据库。
- `feathrise/target` 按系统、架构、Rust 工具链、特性组合、依赖来源、锁文件、清单和工作流区分。缓存键不含编辑器提交 ID，仅改 Rust 源码时可复用依赖。

任务成功结束后才保存缓存。首次运行、缓存过期或淘汰、先前任务失败或取消、并行任务尚未保存缓存时，可能需要重新下载或编译。命中缓存仍执行完整检查。

在后续运行的 Actions 日志中查看 `Restore Cargo dependency downloads`、`Restore editor dependency build artifacts` 及对应的保存步骤，确认缓存的命中、恢复和上传情况。
