# 编辑器 Windows CI

[Windows 工作流](../.github/workflows/windows-check.yml)检查 Bevy 0.20.1 的宿主、空工程模板和场景作者库，要求 Rust 1.97.1 或更新版本。每种选定来源均检查默认和 `validation` 两个组合。

| 触发方式 | SDK 来源 |
| --- | --- |
| 普通分支推送、Pull Request | 公开锁 `source` |
| 版本标签推送 | 公开锁 `source` 与 crates.io `registry` |
| 手动运行 | `sdk_source` 可选 `source`、`registry`、`both`，默认 `source` |

手动选择优先于当前分支或标签。开发代码可以先于公开包增加接口，因此日常源码检查通过只证明这组固定源码可编译；版本标签与显式 registry 检查仍核对实际已发布依赖，缺少接口时应失败。

## 独立源码检查

普通 `source` 检查只检出编辑器，按仓库的清单和公开锁运行宿主与场景作者库检查。当前锁固定的 SDK `0.3.0`（`fb5efca`）缺少使用中的场景环境接口，独立宿主编译的既有失败记录见[开发与验收](开发与验收.md#依赖与本地源码)。空模板使用自己的锁，默认特性已有独立检出的检查记录。升级公开依赖时一并提交新的锁，工作流继续分别检查默认与 `validation` 组合。

## 源码联调

手动运行 `source` 时，可以在 GitHub 仓库的 **Settings → Secrets and variables → Actions → Variables** 指定三仓覆盖。此时工作流按指定提交检出 SDK 与补丁，与编辑器锁核对场景包版本，用临时 Cargo 路径覆盖解析联调锁，再进行锁定编译。

| 变量 | 值 |
| --- | --- |
| `FEATHRISE_SDK_REPOSITORY` | `feathrise/feathrise_runtime` |
| `FEATHRISE_SDK_REV` | 可选，默认 `a0c47d5e8dfe719f411d64bc4e24dc3b7d1b2826` |
| `FEATHRISE_PATCH_REPOSITORY` | `feathrise/feathrise_patches` |
| `FEATHRISE_PATCH_REV` | 可选，默认 `7e03aee4a537d6c377d20144a2c18b1b730df8cc`，对应补丁标签 `0.3.0` |

覆盖来源时使用 `owner/repository` 格式和对应的完整提交 ID。工作流在检出前检查格式，检出后核对实际提交。

SDK 的源码版本仍为 `0.2.0`，新增接口要通过实际编译验证。联调配置随修订更新。独立构建和本地联调命令见 [README](../README.md#从源码启动)与[开发和验收说明](开发与验收.md#本地源码覆盖)。

## crates.io 配方

显式 registry 检查在 Runner 的独占检出中移除 SDK 的 Git 覆盖，重新解析并确认 `feathrise_runtime` 来自 crates.io。编译要求已发布包具备当前场景所需接口。历史发行版的配方随各自 Git 标签保存。[公开补丁配置](../.cargo/registry-sdk.toml)

## 跨运行缓存

GitHub 托管的 Windows Runner 每次运行都会重新创建。工作流使用固定提交的官方 `actions/cache` 分别保存两类缓存：

- Cargo 下载内容位于 `CARGO_HOME`（默认 `~/.cargo`）。两个组合共用 registry 索引、crate 归档和 Git 依赖数据库缓存。
- 编译产物位于 `feathrise/target`。缓存键绑定操作系统、架构、实际 Rust 工具链、检查组合、SDK 和补丁的固定修订，以及锁文件、清单和工作流。Cargo 根据实际输入决定需要重编译的部分。

缓存键不使用编辑器提交 ID，因此只修改 Rust 源码的后续推送可以复用依赖。缓存命中后仍完整执行原有 `cargo check --locked --tests`，不跳过检查，也不更换工具链或依赖来源。下载和编译缓存会在任务成功结束时保存；首次运行、此前任务失败或取消尚未保存缓存，以及 GitHub 缓存过期／淘汰时，仍需重新下载或编译。多个矩阵首次并行启动时可能都没有缓存，不能共享对方尚未保存的内容。

可在 Actions 日志的 `Restore Cargo dependency downloads`、`Restore editor dependency build artifacts` 及其任务结束后的保存步骤查看命中、恢复和上传情况。真正的跨运行加速需在首次成功保存后再次运行确认，本地 YAML 检查不能证明 GitHub 已命中缓存。
