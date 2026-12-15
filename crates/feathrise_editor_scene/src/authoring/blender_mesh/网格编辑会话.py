# Feathrise 单对象与主场景 Blender 会话。保存均使用项目原自动导出插件。
# 用法：blender --disable-autoexec --python-exit-code 1 --python bridge.py -- <会话目录> <输入GLB> <导出脚本路径> [main_scene <场景ID> <源摘要>]
# 依赖：Blender 4.0+ 内置 glTF 和由编辑器准备的导出脚本。

import hashlib
import json
import os
import runpy
import shutil
import struct
import sys
import uuid
from pathlib import Path

import bpy

PolygonSession = runpy.run_path(str(Path(__file__).with_name("多边面往返.py")))["PolygonSession"]


def load_exporter(path):
    plugin = runpy.run_path(str(path))
    export = plugin.get("_export_glb_after_save")
    saved_path = plugin.get("_saved_blend_path")
    owns_handler = plugin.get("_is_project_export_handler")
    if (not callable(export) or getattr(export, "_bevy_learn5_glb_handler_api", None) != 2
            or not callable(saved_path) or not callable(owns_handler)):
        raise RuntimeError("请使用支持同目录导出的项目 Blender 插件（1.1.1 或兼容版本）。")
    # 只接管项目导出回调。保留正常启动已启用的第三方插件和用户偏好。
    handlers = bpy.app.handlers.save_post
    handlers[:] = [handler for handler in handlers if not owns_handler(handler)]
    set_target = plugin.get("set_glb_export_path_override")
    clear_target = plugin.get("clear_glb_export_path_override")
    if not callable(set_target) or not callable(clear_target):
        raise RuntimeError("项目 Blender 插件缺少受检导出入口。")

    def export_candidate(candidate, args, polygons, restore=None):
        # 插件会捕获内部错误。只向本次独占候选导出，核对实际图元后再随动画一起发布。
        try:
            set_target(candidate)
            with polygons.active("Export"):
                export(*args)
        finally:
            clear_target()
        check_export(candidate)
        document, offset = read_glb_json(candidate)
        changed = restore(document) if restore else False
        if polygons.finish(candidate, document, offset) or changed:
            write_glb_json(candidate, document, offset)
    return export_candidate, saved_path


def import_model(source, builtin_seed, require_mesh=True, original=None):
    for obj in tuple(bpy.context.scene.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    polygons = PolygonSession(source, *(original or read_glb_json(source)))
    with polygons.active("Import"):
        if "FINISHED" not in bpy.ops.import_scene.gltf(filepath=str(source)):
            raise RuntimeError(f"Blender 无法导入 GLB：{source}")
    if not polygons.used and any(obj.type == "MESH" for obj in bpy.context.scene.objects):
        raise RuntimeError("Blender 官方导入器未执行网格钩子，无法安全交接。")
    if builtin_seed:
        # 内置种子由场景写入器生成。只取实际模型，去掉该种子的场景标记与编辑配方。
        for obj in tuple(bpy.context.scene.objects):
            if obj.type == "EMPTY":
                bpy.data.objects.remove(obj, do_unlink=True)
            elif obj.type == "MESH":
                for key in tuple(obj.keys()):
                    if key.startswith("feathrise_"):
                        del obj[key]
    view_layer = bpy.context.view_layer
    view_layer.update()  # 刷新移除场景标记后的活动对象列表。
    meshes = [obj for obj in view_layer.objects if obj.type == "MESH" and obj.visible_get()]
    if not meshes:
        if require_mesh:
            raise RuntimeError("输入 GLB 没有可建模的网格。")
        return None, polygons
    # 读取启动文件后可能还没有区域上下文，直接通过已刷新的视图层读写选择。
    for obj in view_layer.objects:
        if obj.select_get(view_layer=view_layer):
            obj.select_set(False, view_layer=view_layer)
    for obj in meshes:
        obj.select_set(True, view_layer=view_layer)
    view_layer.objects.active = meshes[0]
    return max(obj.dimensions.length for obj in meshes), polygons


def frame_model(span):
    if bpy.app.background:
        return
    # 从空白启动文件返回时当前窗口可能尚未设进上下文，沿用实际的主窗口聚焦网格。
    window = bpy.context.window or next(iter(bpy.context.window_manager.windows), None)
    if window is None or window.screen is None:
        return
    for area in window.screen.areas:
        if area.type == "VIEW_3D":
            region = next(region for region in area.regions if region.type == "WINDOW")
            view = area.spaces.active
            view.clip_start = min(view.clip_start, max(0.000001, span * 0.01))
            view.clip_end = max(view.clip_end, span * 10)
            with bpy.context.temp_override(window=window, area=area, region=region):
                bpy.ops.view3d.view_selected()


def check_export(path):
    if not path.is_file() or path.stat().st_size < 20:
        raise RuntimeError(f"保存后未生成新的 GLB：{path}")
    with path.open("rb") as file:
        header = struct.unpack("<4sII", file.read(12))
    if header != (b"glTF", 2, path.stat().st_size):
        raise RuntimeError(f"导出的 GLB 无效：{path}")


def initial_digest(path):
    digest = hashlib.sha256()
    with path.open("rb") as file:
        while chunk := file.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def publish_receipt(directory, revision, state, baseline, detail=""):
    # 就绪回执最后替换；Feathrise 依据它区分未保存、完整出件和导出失败。
    temporary = directory / ".save.version.tmp"
    temporary.write_text(f"{revision}\n{state}\n{baseline}\n{detail}", encoding="utf-8")
    os.replace(temporary, directory / "save.version")


def read_glb_json(path):
    with path.open("rb") as stream:
        stream.seek(12)
        size, kind = struct.unpack("<I4s", stream.read(8))
        if kind != b"JSON":
            raise RuntimeError("主场景 GLB 缺少 JSON 块。")
        return json.loads(stream.read(size)), 20 + size


def main_scene_extras(data, scene_id):
    # 完整场景保存必须保留目录登记的根标记，否则禁止覆盖可用的游戏场景。
    nodes = data["nodes"]
    roots = data["scenes"][data.get("scene", 0)]["nodes"]
    extras = [nodes[index].get("extras") or {} for index in roots]
    markers = [values for values in extras if "feathrise_scene_id" in values]
    if len(markers) != 1 or markers[0]["feathrise_scene_id"] != scene_id:
        raise RuntimeError(f"主场景根标记丢失或不属于 {scene_id}。")
    return markers[0]


def action_bindings():
    for obj in bpy.context.scene.objects:
        animation = obj.animation_data
        if animation is None:
            continue
        if animation.action is not None:
            yield None, animation.action
        for track in animation.nla_tracks:
            for strip in track.strips:
                if strip.action is not None:
                    yield track.name, strip.action


def tag_scene_animations(source_count, metadata, marker):
    tracks = getattr(bpy.context.scene, "gltf2_animation_tracks", ())
    if len(tracks) != source_count:
        return set()
    # Blender 的导入页签顺序对应原 GLB。动作携带真实来源，即使之后在 Blender 改名。
    identities = {tracks[index].name: index for index in metadata}
    tagged = set()
    for name, action in action_bindings():
        if name in identities:
            index = identities[name]
            action[marker] = index
            tagged.add(index)
    return tagged


def clip_signature(document, clip):
    # 仅对可核对到稳定摆放的通道按名称匹配，避免把播放设置赋给同名新动作。
    name = clip.get("name")
    if not name:
        return None
    channels = []
    for channel in clip["channels"]:
        target = channel["target"]
        if "node" not in target:
            return None
        node = document["nodes"][target["node"]]
        identity = (node.get("extras") or {}).get("feathrise_id")
        if not identity:
            return None
        channels.append((identity, target["path"]))
    return name, tuple(sorted(channels))


def restore_scene_animations(signatures, result, metadata, marker, tagged):
    if not metadata:
        return False
    live = {action.get(marker) for _, action in action_bindings()}
    expected = metadata.keys() - (tagged - live)
    matched = set()
    changed = False
    for clip in result.get("animations", ()):
        extras = clip.get("extras") or {}
        index = extras.pop(marker, None)
        if index is None:
            candidates = signatures.get(clip_signature(result, clip), [])
            if len(candidates) != 1 or candidates[0] not in expected:
                continue
            index = candidates[0]
        if index not in expected or index in matched:
            raise RuntimeError("无法唯一验证主场景动画片段，原 GLB 已保留。")
        matched.add(index)
        extras.update(metadata[index])
        clip["extras"] = extras
        changed = True
    if expected != matched:
        raise RuntimeError("导出缺少仍在使用的主场景动画，原 GLB 已保留。")
    return changed


def restore_scene_animation_draft(draft, root, animations):
    if draft is None:
        return False
    owner = "feathrise_scene_animation"
    key = "feathrise_scene_animation_draft"
    owner_changed = root.get(owner) is not True
    root[owner] = True
    # Blender 新增的普通片段保留各自的身份。只有明确拥有的实际通道才接替空草稿。
    if any(clip.get("channels") and (clip.get("extras") or {}).get(owner) is True for clip in animations):
        return (root.pop(key, None) is not None) or owner_changed
    if root.get(key) == draft:
        return owner_changed
    root[key] = draft
    return True


def write_glb_json(path, data, old_header_size):
    # 只写已验证的暂存 GLB 的 JSON，BIN 和其它块逐字节复制，原采样器无需换算。
    encoded = json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    encoded += b" " * (-len(encoded) % 4)
    trailing_size = path.stat().st_size - old_header_size
    temporary = path.with_name(f".{uuid.uuid4().hex}.glb")
    try:
        with path.open("rb") as source, temporary.open("xb") as output:
            output.write(struct.pack("<4sIII4s", b"glTF", 2, 20 + len(encoded) + trailing_size, len(encoded), b"JSON"))
            output.write(encoded)
            source.seek(old_header_size)
            shutil.copyfileobj(source, output, 1024 * 1024)
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def restore_mode(active, mode):
    # 原导出器可能退出编辑模式。保留用户当前 Blender 建模操作环境。
    if mode != "OBJECT" and active == bpy.context.view_layer.objects.active and active.mode == "OBJECT":
        if bpy.ops.object.mode_set.poll():
            bpy.ops.object.mode_set(mode=mode)


def scene_restore(original, scene_id):
    # 主场景也可直接从文件管理器打开，两个入口共用相同的根和动画身份保护。
    root = main_scene_extras(original, scene_id)
    version = root["feathrise_scene_version"]
    draft = root.get("feathrise_scene_animation_draft")
    animations = original.get("animations", ())
    metadata, signatures = {}, {}
    for index, clip in enumerate(animations):
        extra = {key: value for key, value in (clip.get("extras") or {}).items() if key.startswith("feathrise_")}
        if extra:
            metadata[index] = extra
        signature = clip_signature(original, clip)
        if signature is not None:
            signatures.setdefault(signature, []).append(index)
    marker = f"feathrise_session_{uuid.uuid4().hex}"
    tagged = tag_scene_animations(len(animations), metadata, marker)

    def restore(document):
        root = main_scene_extras(document, scene_id)
        if root["feathrise_scene_version"] != version:
            raise RuntimeError("导出的主场景格式版本不同。")
        clips_changed = restore_scene_animations(signatures, document, metadata, marker, tagged)
        draft_changed = restore_scene_animation_draft(draft, root, document.get("animations", ()))
        return clips_changed or draft_changed
    return restore


def open_asset_file(directory, source, plugin_path, frozen=None, main_scene_id=None):
    # 主场景在临时 Blend 中编辑并写回原路径；独立文件仍由 Blender 首次保存时询问 Blend 路径。
    source = source.resolve()
    expected = initial_digest(source)
    if frozen is not None and expected != frozen:
        raise RuntimeError("打开前源 GLB 已换代，请回到 Feathrise 重新选择。")
    baseline, revision = expected, 0
    original, offset = read_glb_json(source)
    export_candidate, saved_path = load_exporter(plugin_path)
    scenes = original.get("scenes", ())
    scene_index = original.get("scene", 0)
    roots = scenes[scene_index].get("nodes", ()) if 0 <= scene_index < len(scenes) else ()
    nodes = original.get("nodes", ())
    markers = [(nodes[index].get("extras") or {}).get("feathrise_scene_id") for index in roots
               if "feathrise_scene_id" in (nodes[index].get("extras") or {})]
    span, polygons = import_model(source, builtin_seed=False, require_mesh=False, original=(original, offset))
    if span is not None:
        frame_model(span)
    restore = scene_restore(original, main_scene_id or markers[0]) if main_scene_id or markers else None
    working_copy = directory / "model.blend" if main_scene_id else None
    if working_copy and "FINISHED" not in bpy.ops.wm.save_as_mainfile(filepath=str(working_copy), check_existing=False):
        raise RuntimeError("无法创建主场景工作副本。")
    if initial_digest(source) != expected:
        raise RuntimeError("导入期间 GLB 已被其他程序修改，请重新打开。")

    @bpy.app.handlers.persistent
    def saved(*args):
        blend = saved_path(args)
        if blend is None or blend.suffix.casefold() != ".blend" or (working_copy and blend != working_copy):
            return
        nonlocal expected, revision
        target = source if working_copy else blend.with_suffix(".glb")
        same_source = target.resolve() == source
        candidate = target.with_name(f".{target.stem}.{uuid.uuid4().hex}.glb")
        active = bpy.context.view_layer.objects.active
        mode = active.mode if active else "OBJECT"
        try:
            if same_source:
                revision += 1
                publish_receipt(directory, revision, "writing", baseline)
                if initial_digest(source) != expected:
                    raise RuntimeError("源 GLB 已被其他程序修改，未覆盖原文件。")
            export_candidate(candidate, args, polygons, restore)
            if same_source:
                next_digest = initial_digest(candidate)
                if initial_digest(source) != expected:
                    raise RuntimeError("导出期间源 GLB 已被其他程序修改，未覆盖原文件。")
                os.replace(candidate, source)
                expected = next_digest
                publish_receipt(directory, revision, "ready", baseline, expected)
            else:
                os.replace(candidate, target)
            print(f"[Feathrise 建模] 已更新 GLB：{target}", flush=True)
        except Exception as error:
            if same_source:
                publish_receipt(directory, revision, "error", baseline, str(error))
            print(f"[Feathrise 建模] GLB 导出失败：{error}", file=sys.stderr, flush=True)
            if not bpy.app.background:
                message = str(error)
                manager = bpy.context.window_manager
                window = bpy.context.window or next(iter(manager.windows), None)
                if window is not None:
                    # save_post 可能没有当前窗口，回到实际窗口上下文才能显示错误。
                    with bpy.context.temp_override(window=window):
                        manager.popup_menu(
                            lambda menu, _context: menu.layout.label(text=message),
                            title="GLB 导出失败", icon="ERROR",
                        )
        finally:
            candidate.unlink(missing_ok=True)
            restore_mode(active, mode)

    bpy.app.handlers.save_post.append(saved)
    publish_receipt(directory, revision, "ready", baseline)
    print(f"[Feathrise 建模] 已导入 GLB：{source}", flush=True)


def start_session(directory, source, plugin_path):
    blend_path = directory / "model.blend"
    glb_path = directory / "model.glb"
    if blend_path.exists() or glb_path.exists():
        raise RuntimeError("会话目录已有模型文件。")
    export_candidate, saved_path = load_exporter(plugin_path)
    if hasattr(bpy.app, "use_userpref_skip_save_on_exit"):
        bpy.app.use_userpref_skip_save_on_exit = True
    bpy.context.preferences.filepaths.temporary_directory = str(directory)
    builtin_seed = source == directory / "input.glb"
    expected = os.environ.get("FEATHRISE_BLENDER_PLACEMENT_SHA256")
    if expected is not None and initial_digest(source) != expected:
        raise RuntimeError("打开前源 GLB 已换代，请回到 Feathrise 重新选择。")
    # 新建的独立 GLB 是合法空场景，从空白画布开始建模。内置种子仍须导入网格。
    span, polygons = import_model(source, builtin_seed, require_mesh=builtin_seed)
    if expected is not None and initial_digest(source) != expected:
        raise RuntimeError("导入期间 GLB 已被其他程序修改，请重新打开。")
    if span is not None:
        frame_model(span)

    handlers = bpy.app.handlers.save_post
    def write_model(*args):
        candidate = directory / f".{uuid.uuid4().hex}.glb"
        try:
            export_candidate(candidate, args, polygons)
            os.replace(candidate, glb_path)
        finally:
            candidate.unlink(missing_ok=True)

    handlers.append(write_model)
    try:
        result = bpy.ops.wm.save_as_mainfile(filepath=str(blend_path), check_existing=False)
    finally:
        handlers.remove(write_model)
    if "FINISHED" not in result or not blend_path.is_file() or blend_path.stat().st_size == 0:
        raise RuntimeError("Blender 未生成会话文件。")
    check_export(glb_path)
    baseline = initial_digest(glb_path)
    glb_path.unlink()  # 初始出件只验证插件就绪，不能进入场景历史。
    revision = 0

    @bpy.app.handlers.persistent
    def saved(*args):
        if saved_path(args) != blend_path:
            return  # 仅本会话的保存可以返回场景，作者仍可另存长期源稿。
        nonlocal revision
        revision += 1
        active = bpy.context.view_layer.objects.active
        mode = active.mode if active else "OBJECT"
        try:
            publish_receipt(directory, revision, "writing", baseline)
            write_model(*args)
            publish_receipt(directory, revision, "ready", baseline)
        except Exception as error:
            print(f"[Feathrise 建模] 回传失败：{error}", file=sys.stderr, flush=True)
            publish_receipt(directory, revision, "error", baseline, str(error))
        finally:
            restore_mode(active, mode)

    handlers.append(saved)
    publish_receipt(directory, revision, "ready", baseline)
    print(f"[Feathrise 建模] 已打开：{blend_path}", flush=True)


if __name__ == "__main__":
    arguments = sys.argv[sys.argv.index("--") + 1 :]
    directory, source, plugin_path = (Path(value).resolve(strict=True) for value in arguments[:3])
    # 先读取出厂空场景，正常启动加载的用户偏好仍留在进程内。
    if "FINISHED" not in bpy.ops.wm.read_homefile(use_factory_startup=True, use_empty=True, app_template=""):
        raise RuntimeError("Blender 未能准备空白建模场景。")
    if len(arguments) == 6 and arguments[3] == "main_scene":
        open_asset_file(directory, source, plugin_path, arguments[5], main_scene_id=arguments[4])
    elif len(arguments) in (4, 5) and arguments[3] == "asset_file":
        open_asset_file(directory, source, plugin_path, arguments[4] if len(arguments) == 5 else None)
    else:
        window = bpy.context.window or next(iter(bpy.context.window_manager.windows), None)
        with bpy.context.temp_override(window=window):
            start_session(directory, source, plugin_path)
    # 已发布初始回执，仍留在启动脚本内。Feathrise 完成草稿交接才开放这个窗口的编辑与保存。
    if os.environ.get("FEATHRISE_BLENDER_AUTHOR_HANDOFF") == "1" and os.read(0, 1) != b"1":
        raise RuntimeError("Feathrise 已取消本次 Blender 草稿交接。")
