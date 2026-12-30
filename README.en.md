# Feathrise (羽立)

[简体中文](README.md) · **English**

**Feathrise is an open-source 3D editor built on Bevy.** Build scenes, edit GLB models and animate them in one workspace, then playtest in your own Rust project. The editor and your project load scenes with the same [Feathrise SDK](https://github.com/feathrise/feathrise_runtime).

[**Download the Windows preview**](https://feathrise.github.io/en/download/) · [Website](https://feathrise.github.io/en/) · [Manuals](https://feathrise.github.io/en/docs/) · [Tutorials](https://feathrise.github.io/en/tutorials/) · [SDK guide](https://feathrise.github.io/en/api/) · [Run from source](#run-from-source)

## Quick Start

1. Create a project on the start page. Open **Scenes**, create a scene and choose **Use Current Scene as Startup Scene**.
2. In **Scene Tree**, right-click the main scene, choose **New → Cube** and press `Ctrl+S` to save.
3. Click **Run** in **Editor 3D** and use `WASD` to move the free camera. The first run requires the [build tools](#run-from-source).

### Scene Animation

Turn the cube you just made into a [working lift](https://feathrise.github.io/en/tutorials/). Keyframe two heights and draw a trigger region. The platform rises as you approach and sinks back down when you leave. Combine camera shots, animation and dialogue to [make a short film](https://feathrise.github.io/en/tutorials/cinematic.html).

![Scene animation and keyframes in the 剑与侠客 project](docs/media/scene-animation-rendered.png)

### Project 3D Preview

In compatible projects, switch to **Project 3D** to playtest unsaved changes, then click **Return** to keep editing. Neither action saves automatically. **Editor 3D → Run** starts the saved project. [Projects and viewports](https://feathrise.github.io/en/docs/next/projects.html)

## Scene Authoring, Modeling, and Rigging

Organize objects and subscenes in the scene tree and edit meshes, UVs and materials in place. Rig a character, paint skin weights, edit animations and use a state machine to switch between walking and running. [Modeling](https://feathrise.github.io/en/docs/next/modeling.html) · [Characters](https://feathrise.github.io/en/docs/next/character.html) · [Animation](https://feathrise.github.io/en/docs/next/animation.html)

## High-Performance Terrain, Vegetation, and Water

Sculpt hills, draw lakes, rivers and waterfalls, then paint vegetation along the banks. Terrain detail scales with distance, and GPU instancing draws grass in batches. [Terrain and water guide](https://feathrise.github.io/en/docs/next/terrain.html)

![Editing a lake and its shoreline in the 剑与侠客 project](docs/media/still-water-editing.jpg)

### Ray Tracing, DLSS, and FSR

Bevy Solari provides hybrid ray tracing on compatible devices. Enable DLSS or experimental FSR using Cargo features. Availability depends on hardware, drivers and vendor components. [SDK requirements](https://github.com/feathrise/feathrise_runtime/blob/main/README.en.md#build-and-runtime-requirements)

## Bevy Version Compatibility

The current source and [empty project template](templates/empty) use Bevy 0.20.1. The [development manual](https://feathrise.github.io/en/docs/next/) includes unreleased features. For preview builds, choose the manual that matches the version in **About**. [Older downloads and release notes](https://github.com/feathrise/feathrise/releases)

| Bevy version | Feathrise editor version | `feathrise_runtime` SDK |
| --- | --- | --- |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.4.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.4.0-preview.1) | [GitHub tag 0.4.0](https://github.com/feathrise/feathrise_runtime/tree/0.4.0) |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.3.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.3.0-preview.1) | [Pinned GitHub commit fb5efca](https://github.com/feathrise/feathrise_runtime/tree/fb5efcabc23b4a48b42e7b7df23e9e63d328eb71) |
| [0.20.1](https://crates.io/crates/bevy/0.20.1) | [0.2.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.2.0-preview.1) | [0.2.0](https://crates.io/crates/feathrise_runtime/0.2.0) · [GitHub Release](https://github.com/feathrise/feathrise_runtime/releases/tag/0.2.0) |
| [0.19.1](https://crates.io/crates/bevy/0.19.1) | [0.1.0-preview.2](https://github.com/feathrise/feathrise/releases/tag/0.1.0-preview.2), [0.1.0-preview.1](https://github.com/feathrise/feathrise/releases/tag/0.1.0-preview.1) | [0.1.0](https://crates.io/crates/feathrise_runtime/0.1.0) |

## Run from Source

Install Rust/Cargo 1.97.1 or later. Windows requires the MSVC x64/x86 build tools and Windows SDK, and uses Rust’s `rust-lld` linker.

### Local Development Across Repositories

Check out matching revisions of the editor, [SDK](https://github.com/feathrise/feathrise_runtime) and [patches](https://github.com/feathrise/feathrise_patches) under one parent directory.

```text
feathrise/
feathrise_runtime/
feathrise_patches/
```

Run in `feathrise/`. The script copies the [example](.cargo/local-sdk.example.toml) only if the local configuration is missing.

```powershell
if (-not (Test-Path .cargo/local-dev.toml)) {
    Copy-Item .cargo/local-sdk.example.toml .cargo/local-dev.toml
}
cargo fetch
cargo check --locked -p feathrise_host
cargo run --locked
```

Local builds use `.local/sdk/Cargo.lock`. After configuration changes, use `cargo metadata --locked --format-version 1` to confirm the SDK and patch `manifest_path` values point to the sibling checkouts. The executable is `target/debug/feathrise.exe`.

New projects inherit the local SDK and patch paths. `sdk-source.toml` overrides them only for new projects. Cargo configures the editor build. [Local configuration](docs/开发与验收.md#本地源码覆盖) · [SDK sources](https://feathrise.github.io/en/docs/next/config.html#sdk-sources)

## Developer Documentation

[Authoring plugins and ABI](docs/作者插件.md) · [Development and validation](docs/开发与验收.md) · [Windows CI](docs/ci.md) · [Editor plugins](crates/feathrise_editor_authoring/src/lib.rs)

Source license · [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) · [Third-party notices and assets](THIRD_PARTY_NOTICES.md)

## Support Feathrise

If you like Feathrise, please consider giving it a star on GitHub. Your support motivates me to keep improving the project! [⭐ Visit the Feathrise repository](https://github.com/feathrise/feathrise)
