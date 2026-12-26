# Feathrise (羽立)

[简体中文](README.md) · **English**

Feathrise is an open-source 3D editor built on Bevy. Build scenes, edit GLB models, animate objects and playtest in your own Rust project. The editor and your project load scenes through the same [Feathrise SDK](https://github.com/feathrise/feathrise_runtime).

[Website](https://feathrise.github.io/en/) · [Download for Windows](https://feathrise.github.io/en/download/) · [Manuals by version](https://feathrise.github.io/en/docs/) · [Tutorials](https://feathrise.github.io/en/tutorials/) · [SDK guide](https://feathrise.github.io/en/api/) · [Run from source](#run-from-source)

## Quick Start

Create a project, open **Scenes** and create a startup scene. In **Scene Tree**, right-click the main scene and add a cube. Press `Ctrl+S` to save. Click **Run** in **Editor 3D** and use `WASD` to move the free camera. Running a project requires the [build tools](#run-from-source).

The [development manual](https://feathrise.github.io/en/docs/next/) follows the source tree and includes unreleased features. For a preview, match the manual to the version in **About**. Find older downloads and release notes on [GitHub Releases](https://github.com/feathrise/feathrise/releases).

## Scene Authoring, Modeling, and Rigging

Organize objects and subscenes in the scene tree. Edit meshes, UVs and materials, then rig and animate characters. [Modeling](https://feathrise.github.io/en/docs/next/modeling.html) · [Characters](https://feathrise.github.io/en/docs/next/character.html) · [Animation and state machines](https://feathrise.github.io/en/docs/next/animation.html)

### Scene Animation

Keyframe transforms, trigger clips from a region and combine camera shots, animation and dialogue. [Build a lift](https://feathrise.github.io/en/tutorials/) · [Export a movie](https://feathrise.github.io/en/tutorials/cinematic.html)

![Scene animation and keyframes in the 剑与侠客 project](docs/media/scene-animation-rendered.png)

### Project 3D Preview

**Editor 3D → Run** launches the saved project. In compatible projects, **Project 3D** previews the current draft. Return to keep editing. Neither action saves automatically. [Projects and viewport modes](https://feathrise.github.io/en/docs/next/projects.html)

## High-Performance Terrain, Vegetation, and Water

Sculpt terrain, paint vegetation and lay out lakes, rivers and waterfalls. [Terrain and water guide](https://feathrise.github.io/en/docs/next/terrain.html)

![Editing a lake and its shoreline in the 剑与侠客 project](docs/media/still-water-editing.jpg)

### Ray Tracing, DLSS, and FSR

Bevy Solari provides hybrid ray tracing on compatible devices. Enable DLSS or experimental FSR using Cargo features. Availability depends on hardware, drivers and vendor components. [SDK requirements](https://github.com/feathrise/feathrise_runtime#构建与运行前提)

## Bevy Version Compatibility

The current source and [empty project template](templates/empty) use Bevy 0.20.1. The table lists the SDK paired with each preview release.

| Bevy version | Feathrise editor version | `feathrise_runtime` SDK |
| --- | --- | --- |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.4.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.4.0-preview.1) | [GitHub tag 0.4.0](https://github.com/feathrise/feathrise_runtime/tree/0.4.0) |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.3.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.3.0-preview.1) | [Pinned GitHub commit fb5efca](https://github.com/feathrise/feathrise_runtime/tree/fb5efcabc23b4a48b42e7b7df23e9e63d328eb71) |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.2.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.2.0-preview.1) | [0.2.0](https://crates.io/crates/feathrise_runtime/0.2.0) · [GitHub Release](https://github.com/feathrise/feathrise_runtime/releases/tag/0.2.0) |
| [0.19.1](https://crates.io/crates/bevy/0.19.1) | [0.1.0-preview.2](https://github.com/feathrise/feathrise/releases/tag/0.1.0-preview.2), [0.1.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.1.0-preview.1) | [0.1.0](https://crates.io/crates/feathrise_runtime/0.1.0) |

## Run from Source

Install Rust/Cargo 1.97.1 or later. Windows builds also require the MSVC x64/x86 build tools and the Windows SDK. The linker is `rust-lld` from the Rust toolchain.

### Local Development Across Repositories

Use matching development revisions of the editor, [SDK](https://github.com/feathrise/feathrise_runtime), and [patches](https://github.com/feathrise/feathrise_patches). Place all three source trees under the same parent directory.

```text
feathrise/
feathrise_runtime/
feathrise_patches/
```

Run these commands in `feathrise/`. They create a local override from the [example](.cargo/local-sdk.example.toml) on first use and keep any existing configuration.

```powershell
if (-not (Test-Path .cargo/local-dev.toml)) {
    Copy-Item .cargo/local-sdk.example.toml .cargo/local-dev.toml
}
cargo fetch
cargo check --locked -p feathrise_host
cargo run --locked
```

Local development uses a separate lockfile at `.local/sdk/Cargo.lock`. After changing the configuration, run `cargo metadata --locked --format-version 1` and check that the SDK and patch packages' `manifest_path` values point to the sibling source trees. The editor executable is `target/debug/feathrise.exe`.

With this configuration, new projects inherit the local SDK and patch paths by default. Use `sdk-source.toml` to select a different source for new projects. Cargo configuration controls the editor build itself. The single-file distribution includes its own project template and lockfile. [Local configuration](docs/开发与验收.md#本地源码覆盖) · [SDK sources](https://feathrise.github.io/en/docs/next/config.html#sdk-sources)

The public source ships without the official Feathrise logo. The default build requires no branding assets. To build with branding assets you have permission to use, see [optional custom branding](docs/开发与验收.md#可选自有品牌构建).

## Developer Documentation

[Authoring plugins and ABI](docs/作者插件.md) · [Development and validation](docs/开发与验收.md) · [Windows CI](docs/ci.md) · [Editor plugins](crates/feathrise_editor_authoring/src/lib.rs)

`build.rs` and `build/` are build inputs. The editor repository tracks `Cargo.lock` and ignores the `target/` build cache, `.local/` validation artifacts, and machine-local dependency overrides.

First-party source code, tool icons, and test assets are dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. The official Feathrise logo has separate branding terms. [Branding terms and third-party notices](THIRD_PARTY_NOTICES.md)

## Support Feathrise

If you like Feathrise, please consider giving it a star on GitHub. Your support motivates me to keep improving the project! [⭐ Visit the Feathrise repository](https://github.com/feathrise/feathrise)
