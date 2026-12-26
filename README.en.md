# Feathrise (羽立)

[简体中文](README.md) · **English**

**Feathrise is an open-source 3D editor built on Bevy.** Build scenes, edit GLB models, animate characters, and playtest in your own Rust project. Both the editor and the project load scenes through the [Feathrise SDK](https://github.com/feathrise/feathrise_runtime).

[**Download the Windows Preview**](https://github.com/feathrise/feathrise/releases) · [Quick Start](#quick-start) · [Mesh Editing](#where-mesh-edits-are-saved) · [Project 3D Preview](#project-3d-preview) · [Run from Source](#run-from-source) · [User Guide](docs/使用说明.en.md)

This guide covers the current source tree. For a published preview, see the [compatibility table](#bevy-version-compatibility) and the release notes for that build.

## Quick Start

1. Open the Windows x86_64 preview or [run from source](#run-from-source). Create an empty project. To open an existing project, select its directory or `feathrise.toml`.
2. Create a scene in **Scenes** and choose **Use Current Scene as Startup Scene**. In the **Scene Tree**, right-click **Main Scene · scene.glb** and choose **New → Cube**.
3. Select the cube and press `Tab` to edit the mesh. Press `3` for face mode, select a face, and drag the move gizmo. Press `Tab` again to return to object mode and save the scene.
4. Click **Run** in **Editor 3D**. Use `WASD` to move the template's free camera, `Q` / `E` to descend or ascend, and hold the right mouse button to look around. To try unsaved edits, switch to [Project 3D](#project-3d-preview).

Building a project requires Rust/Cargo, the MSVC build tools, and the Windows SDK. Cargo fetches missing dependencies on the first build. Choose **Check Build Environment** in the top-bar build menu and review the results in the project log.

## High-Performance Terrain, Vegetation, and Water

- **Geometry Clipmap terrain LOD.** Terrain stays detailed near the camera and uses coarser rings in the distance. Sparse height pages load on demand, and rendering and collision have separate LOD controls.
- **Local voxel terrain (preview).** Carve, fill, and smooth with 3D brushes to create caves, tunnels, and overhangs. Density data is stored in chunks, and sculpting rebuilds only the affected regions. Nearby meshes retain more detail, while distant meshes use simplified geometry.
- **GPU vegetation.** Paint grass and crops with a density brush. Grass uses GPU instancing and four levels of detail. Vegetation presets support configurable wind motion.
- **Large-scale tree and shrub placement.** Woodland instances share meshes and materials and switch detail levels with distance. Trees stay in place as the camera moves, and presets can enable collision for nearby instances.
- **Dynamic water.** Paint lakes and ponds, and use 3D splines to build rivers, rapids, and waterfalls. Surface geometry is generated in the background and uploaded in chunks. Terrain defines the shoreline for still water, while the GPU renders waves and interactive ripples.

![Still-water editing in the 剑与侠客 project, with water and shoreline vegetation in the viewport and the water level in the right-hand properties panel](docs/media/still-water-editing.jpg)

*In the 剑与侠客 project, select a still-water body in the Scene Tree to adjust its water level in the properties panel or sample the level from the terrain.*

## Scene Authoring, Modeling, and Rigging

Right-click an empty area in the **Scene Tree** and choose **Select Existing GLB** to place a model. Right-click the model to locate its source GLB in the file browser.

To reuse a whole set of objects, select another scene in **Scenes** and choose **Add as Subscene**. For a separate copy, choose **Duplicate as New Scene**. The copy owns its scene data and animations and shares external models and textures with the original. [Duplicating a scene](docs/使用说明.en.md#duplicate-a-scene)

### Where Mesh Edits Are Saved

Select an editable mesh and press `Tab`. All three entry points use the same tools. Press `1` / `2` / `3` for vertices, edges, or faces and `G` / `R` / `S` to move, rotate, or scale. Press `Esc` to cancel the current operation. Each tab keeps its own view and editing state. [Selecting, transforming, and saving](docs/使用说明.en.md#edit-and-save-meshes)

| Where you start | What changes when you edit and save |
| --- | --- |
| A built-in object such as a cube or plane | The first confirmed change converts the shape into an editable mesh stored in the scene's `scene.glb`. Undoing that change restores the creation parameters. |
| A GLB referenced by the scene | Edit the source node's geometry. During a drag, the current instance previews the change. After confirmation, other instances of that node in the scene update over subsequent frames. Saving the scene writes the source GLB. |
| A GLB opened from **Files** | Edit and undo within the file tab. Saving writes that GLB. Use this workflow for models shared across scenes. |

**To move one tree, select the whole instance.** Editing the trunk's source mesh affects every reference to that node. The **Properties** panel shows what will change. Switching coordinate systems only changes how the transform values are expressed.

### Modeling, UVs, and Materials

- **Shape the mesh.** Use X symmetry to edit both sides together. Extrude faces, slide or bridge edge loops, merge vertices by distance, and join adjacent triangles into quads. Shape the surface with sculpt brushes, then inspect topology and repair normals as needed. [Modeling tools](docs/使用说明.en.md#character-modeling-tools)
- **Position and combine objects.** Enter distances, angles, and per-axis scale factors. Set a pivot or origin and snap to vertices, edges, or faces. Separate faces into a new object, join two meshes, or use union, difference, and intersection on closed solids. [Precision tools](docs/使用说明.en.md#precise-transforms-origins-and-snapping) · [Cutting a recess](docs/使用说明.en.md#join-separate-and-boolean-operations)
- **Keep the base mesh editable.** Combine mirror, solidify, multi-segment bevel, subdivision, and array modifiers. Switch back to **Edit Base** to refine the original. Choose **Apply** to turn the result into editable geometry. [Modifiers](docs/使用说明.en.md#keep-the-base-mesh-editable)
- **Unwrap and paint.** Open **UV & Materials → UV Editor** to mark seams, unwrap faces, pack islands, and check for overlap or stretching. In 3D, assign colors or images to faces, paint textures on the model, or combine colors using material nodes. [UV workflow](docs/使用说明.en.md#edit-uv-islands-and-seams) · [Materials and texture painting](docs/使用说明.en.md#materials-and-texture-painting)
- **Inspect model detail.** Set display and collision LOD independently. Compare the active level, triangle edges, and triangle count with the original mesh from the same viewpoint. You can also [edit a single mesh in Blender](docs/使用说明.en.md#edit-a-mesh-in-blender) and save to see the result in place.

### Character Creation

Open a GLB in its own tab, right-click the file root in the GLB tree, and choose **New → Base Humanoid** to start from a T or A pose. Save the model, then rig it using the built-in humanoid skeleton or a compatible project skeleton. The Blender rigging option requires a reference file. Paint, smooth, or mirror skin weights and compare deformations at the same animation frame.

On a compatible rigged humanoid, choose **New → Basic Motions** to generate idle, walk, and run clips. Refine their keyframes on the timeline. Walk and run clips play in place, leaving movement through the scene to your project. [Creating a humanoid and basic motions](docs/使用说明.en.md#create-a-humanoid-and-basic-motions)

Rename a branch, insert a joint, adjust roll, dissolve joints, or transfer weights to a parent. In a clip, create a wrist control, guide the arm and elbow with two-bone IK, and bake the result to a new clip while keeping the source. [Skeletons and weights](docs/使用说明.en.md#build-a-skeleton-and-fix-skin-weights) · [Controls and baking](docs/使用说明.en.md#drive-bones-with-controls-and-bake-a-clip)

Map humanoid bones to retarget several clips from one source, or bind aligned clothing to a character's skeleton. Edit rotation curves on all three axes, layer clips with bone masks, and add events to the baked clip. A 1D blend space can blend walking and running by speed. [Model animation and state machines](docs/使用说明.en.md#model-animation-and-state-machines) · [Events and layers](docs/使用说明.en.md#add-events-and-combine-clips)

### Scene Animation

Right-click **Main Scene · scene.glb** in the Scene Tree and choose **New → Animation**. Adjust the pose at the current frame with the viewport gizmos or by entering values in the properties panel, then insert keyframes on the position, rotation, and scale tracks. A main scene GLB can store multiple clips. You can rename, duplicate, or delete clips and set them to play once, loop, or play back and forth.

A clip can animate both built-in meshes and whole instances of external GLBs. Expand an object on the timeline to see its tracks. Switching objects keeps the playhead at the current frame. [Animate a moving platform](docs/使用说明.en.md#animate-scene-objects)

![Scene animation in Rendered mode, with the move gizmo on the cube and position, rotation, and scale tracks below the viewport](docs/media/scene-animation-rendered.png)

*In the 剑与侠客 project, the cube is being repositioned at frame 24. The properties panel on the right shows its current pose.*

Check the animation in Solid and Wireframe modes as well.

![Scene animation in Solid mode, with gray models, the reference grid, and the scale gizmo in the viewport](docs/media/scene-animation-solid.png)

![Scene animation in Wireframe mode, with mesh edges and the selected object's scale gizmo in the viewport](docs/media/scene-animation-wireframe.png)

## Ray Tracing, DLSS, and FSR

Switch between a dynamic sky and a skybox, with separate controls for diffuse environment lighting and specular reflections.

- **Bevy Solari hybrid ray tracing.** On compatible Vulkan devices, Solari provides real-time lighting for supported terrain and static geometry and composites it with the rasterized scene.
- **NVIDIA DLSS.** Optional features enable Super Resolution, Ray Reconstruction, and 2× Frame Generation.
- **AMD FSR (experimental).** FSR 3 Upscaling and FSR 3.1 Frame Generation can be enabled independently.

The single-file Windows preview includes `raytracing`. DLSS and FSR are optional Cargo features and depend on the GPU, drivers, and vendor components. [SDK build and runtime requirements](https://github.com/feathrise/feathrise_runtime#构建与运行前提)

## Cinematics

Right-click the scene root and choose **New → Cinematic**. Arrange shots, character actions, object motion, subtitles, and Yarn dialogue on the timeline. Use the **Scene Animation** track to play, pause, or resume a saved scene clip. Trigger a cutscene through a project rule or export the same timeline as H.264 video using FFmpeg. [Create a cinematic](docs/使用说明.en.md#create-a-cinematic) · [Export a video](docs/使用说明.en.md#export-a-video)

## Rust Development Workflow

### Project 3D Preview

| Goal | Action | What runs |
| --- | --- | --- |
| Run saved content | **Editor 3D → Run** | A separate process loads the saved project and scene data. |
| Try the current scene draft | Wait for **Project 3D** in a compatible project, then click **Preview**. | The running project adopts the draft as it was when preview began and reuses its Bevy world. |

With an SDK that supports `scene-tree-v1`, the **Project 3D** scene tree also shows a read-only hierarchy of window cameras, named lights, and project objects.

Preview opens in a separate window with mesh and collision overlays. You can keep editing in the workspace. Click **Return** to synchronize subsequent edits with the project. Your changes remain unsaved until you explicitly save.

![Project 3D preview of 剑与侠客, with the player between trees and tall grass](docs/media/rpg-scene-runtime.png)

### Project Tools

- **Custom components.** Connect Project 3D and use the Inspector to configure project components per placement. Save their values with the scene. [Set different rewards for two chests](docs/使用说明.en.md#add-a-custom-component-to-one-placement)
- **Interaction and rules.** Define locations, project variables, and triggers under **Interact**. For example, entering a region can start a cutscene. Use **Scene Tree → Scene Settings** for scene-specific variables and rules. [Rule examples](docs/使用说明.en.md#project-variables-and-trigger-rules)
- **UI layouts.** Create a layout in **Files**, edit native Bevy `bsn!` on the canvas or in source, and save it as a Rust module your project can import. [UI layout guide](docs/使用说明.en.md#design-ui-layouts)
- **Extensions and export.** Add tools with [authoring plugins](docs/作者插件.md). On Windows, [export the saved project](docs/使用说明.en.md#export-a-project) to a standalone runtime directory.

### Build Configuration and Project Features

Use the top-bar build menu to choose `Debug` or `Release`, and `DX` or `Cargo`. The **Features** menu reads the current project's `Cargo.toml`. Select the features you want and click **Apply**. The menu indicates which features are enabled by `default`.

| Build configuration | Project Cargo features |
| --- | --- |
| ![Project 3D build menu with Debug and Cargo selected](docs/media/project-3d-build-menu.png) | ![Project 3D Features menu showing that raytracing is enabled by default](docs/media/project-3d-cargo-features.png) |

- **Build in the background when you save.** When automatic builds are enabled, saving source in the workspace or an external IDE triggers a build through DX (the Dioxus CLI) or directly through Cargo. Click a diagnostic to jump to its line and column. Once the build succeeds, you can choose to apply it. Model and texture changes use asset hot reloading.
- **Tune parameters while preserving runtime state.** With DX, compatible debug builds can patch the bodies of explicitly registered pure, zero-argument numeric functions in edit mode. Changes to structure or dependencies require a full rebuild. Applying that build restarts the project preview after confirmation.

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

With this configuration, new projects inherit the local SDK and patch paths by default. Use `sdk-source.toml` to select a different source for new projects. Cargo configuration controls the editor build itself. The single-file distribution includes its own project template and lockfile. [Local configuration](docs/开发与验收.md#本地源码覆盖) · [SDK sources](docs/使用说明.en.md#sdk-sources)

The public source ships without the official Feathrise logo. The default build requires no branding assets. To build with branding assets you have permission to use, see [optional custom branding](docs/开发与验收.md#可选自有品牌构建).

## User and Developer Documentation

[User Guide](docs/使用说明.en.md) · [Authoring Plugins and ABI](docs/作者插件.md) · [Development and Validation](docs/开发与验收.md) · [Windows CI](docs/ci.md)

## Repository Layout

[`EditorAuthoringPlugins`](crates/feathrise_editor_authoring/src/lib.rs) assembles the authoring tools. The [scene crate](crates/feathrise_editor_scene/src/lib.rs) coordinates scene sessions. All three mesh entry points share [editing sessions](crates/feathrise_editor_mesh_session/src/lib.rs) and [viewport updates](crates/feathrise_editor_mesh_projection/src/lib.rs). The [project preview plugin](crates/feathrise_editor_embedded_preview/src/lib.rs) displays drafts and manages transitions to play mode. The host manages the project process.

```text
src/                Host, project management, authoring setup, and runtime process lifecycle
crates/             Scenes, viewports, modeling, environment, projects, and plugins
assets/             Embedded tool icons and proxy linker source
templates/empty/    Empty project source, Cargo manifest, and lockfile
build/              Runtime resource manifests
tests/fixtures/     Project-independent test assets
docs/               User, development, and CI documentation
```

`build.rs` and `build/` are build inputs. The editor repository tracks `Cargo.lock` and ignores the `target/` build cache, `.local/` validation artifacts, and machine-local dependency overrides.

First-party source code, tool icons, and test assets are dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. The official Feathrise logo has separate branding terms. [Branding terms and third-party notices](THIRD_PARTY_NOTICES.md)

## Support Feathrise

If you like Feathrise, please consider giving it a star on GitHub. Your support motivates me to keep improving the project! [⭐ Visit the Feathrise repository](https://github.com/feathrise/feathrise)
