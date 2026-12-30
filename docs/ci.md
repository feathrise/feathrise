# 编辑器 Windows CI

[Windows 工作流](../.github/workflows/windows-check.yml)使用 Bevy 0.20.1，要求 Rust 1.97.1 或更新版本。对每种选定的 SDK 来源，宿主和场景作者库都执行 `cargo check --locked --tests`，分别检查默认特性和启用 `feathrise_host/validation` 的组合。

| 触发方式 | SDK 来源 |
| --- | --- |
| 分支推送、版本标签推送、Pull Request | 公开锁 `source` |
| 手动运行 | `sdk_source` 可选 `source`、`registry`、`both`，默认 `source` |

开发代码可能先于公开包增加接口。标签推送只验证锁定的源码组合。要检查已发布的 crates.io 包，请在 Actions 中手动选择 `registry` 或 `both`。

## 独立源码检查

普通 `source` 检查只检出编辑器，按[编辑器锁文件](../Cargo.lock)解析依赖。当前 SDK 和补丁均使用 Git 标签 `0.4.0`，对应提交见[依赖与本地源码](开发与验收.md#依赖与本地源码)。

只有未启用源码覆盖的 `source` 默认特性任务会额外检查[空工程模板](../templates/empty/)。它从仓库外运行 Cargo，使用[模板自己的锁文件](../templates/empty/Cargo.lock)。升级公开依赖时同步更新两份锁文件。

## 源码联调

在 GitHub 仓库的 **Settings → Secrets and variables → Actions → Variables** 中设置下表任一变量，手动运行 `source` 或 `both` 时的 `source` 任务就会启用三仓联调。工作流按指定提交检出 SDK 与补丁，与编辑器锁核对场景包版本，用临时 Cargo 路径覆盖解析联调锁，再进行锁定编译。

| 变量 | 值 |
| --- | --- |
| `FEATHRISE_SDK_REPOSITORY` | `feathrise/feathrise_runtime` |
| `FEATHRISE_SDK_REV` | 默认 `b831cc3e1aae2ab135c68133fffba5f38199e383` |
| `FEATHRISE_PATCH_REPOSITORY` | `feathrise/feathrise_patches` |
| `FEATHRISE_PATCH_REV` | 默认 `5ca1296316a95a607a3adbe161299d6a47774763` |

覆盖来源时使用 `owner/repository` 格式和对应的完整提交 ID。工作流在检出前检查格式，检出后核对实际提交。

`feathrise_runtime` 的 Cargo 包版本仍为 `0.2.0`，新增接口要通过实际编译验证。独立构建和本地联调命令见 [README](../README.md#从源码启动)与[开发与验收](开发与验收.md#本地源码覆盖)。

## crates.io 配方

显式 registry 检查在 Runner 的独占检出中移除 SDK 的 Git 覆盖，重新解析并确认 `feathrise_runtime` 来自 crates.io。编译要求已发布包具备当前场景所需接口。历史发行版的配方随各自 Git 标签保存。[公开补丁配置](../.cargo/registry-sdk.toml)

## 跨运行缓存

GitHub 托管的 Windows Runner 每次运行都会重新创建。工作流使用固定提交的官方 `actions/cache` 分别保存两类缓存。

- Cargo 下载内容位于 `CARGO_HOME`（默认 `~/.cargo`）。两个组合共用 registry 索引、crate 归档和 Git 依赖数据库缓存。
- 编译产物位于 `feathrise/target`。缓存键包含操作系统、架构、实际 Rust 工具链、检查组合、依赖来源、锁文件、清单和工作流。Cargo 根据实际输入决定需要重编译的部分。

缓存键不使用编辑器提交 ID，因此只修改 Rust 源码的后续推送可以复用依赖。缓存命中后仍完整执行 `cargo check --locked --tests`，保持原有工具链和依赖来源。

下载和编译缓存会在任务成功结束时保存。首次运行、此前任务失败或取消尚未保存缓存，以及 GitHub 缓存过期或被淘汰时，仍需重新下载或编译。并行任务无法使用其他任务尚未保存的缓存。

可在 Actions 日志的 `Restore Cargo dependency downloads`、`Restore editor dependency build artifacts` 及其任务结束后的保存步骤查看命中、恢复和上传情况。真正的跨运行加速需在首次成功保存后再次运行确认，本地 YAML 检查不能证明 GitHub 已命中缓存。
