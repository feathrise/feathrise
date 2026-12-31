# Feathrise 单对象与主场景 Blender 会话。保存均使用项目原自动导出插件。
# 用法：blender --disable-autoexec --python-exit-code 1 --python bridge.py -- <会话目录> <输入GLB> <导出脚本路径> [main_scene <场景ID> <源摘要>]
# 依赖：Blender 4.0+ 内置 glTF 和由编辑器准备的导出脚本。

import hashlib
import errno
import json
import os
import runpy
import shutil
import struct
import sys
import textwrap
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

    def build_candidate(candidate, args, polygons, save_as=False):
        # Ctrl+S 可在编辑模式中触发。先同步 BMesh，在插件切帧前判断真实变更。
        for obj in bpy.context.objects_in_mode_unique_data or ():
            if obj.type == "MESH" and obj.mode == "EDIT":
                obj.update_from_editmode()
        original = polygons.original
        edits = original.changes(save_as) if original else None
        # 插件会捕获内部错误。只向本次独占候选导出，核对实际图元后再随动画一起发布。
        try:
            set_target(candidate)
            with polygons.active("Export"):
                export(*args)
        finally:
            clear_target()
        check_export(candidate)
        document, offset = read_glb_json(candidate)
        if polygons.needs_author():
            polygons.publish_author(candidate, document, initial_digest)
            check_export(candidate)
            return True
        if edits == {}:
            if polygons.import_issue:
                raise ValueError(polygons.import_issue)
            original.restore(candidate)
            check_export(candidate)
            return False
        changed = polygons.metadata.restore(document)
        changed = polygons.finish(candidate, document, offset, edits) or changed
        binary = None
        if edits:
            polygons.metadata.verify(document, polygons.edited_materials if save_as else (), polygons.converted,
                                     intermediate=True)
            document, offset, binary = polygons.merge_edits(candidate, document, offset, edits)
        if edits or changed:
            write_glb_json(candidate, document, offset, binary)
            # 校验真正待发布的文件。拒收只丢弃独占候选，下一次保存仍从原始身份重新计算。
            check_export(candidate)
            saved, start = read_glb_json(candidate)
            if binary is not None:
                with candidate.open("rb") as stream:
                    stream.seek(start + 8)
                    if stream.read(len(binary)) != binary:
                        raise RuntimeError("二进制网格回读失败，原文件已保留。")
            if saved != document:
                raise RuntimeError("GLB 回读与已核对的候选不一致，原文件已保留。")
            document = saved
        polygons.metadata.verify(document, polygons.edited_materials if save_as else (), polygons.converted)
        return False

    def export_candidate(candidate, args, polygons, save_as=False):
        native = build_candidate(candidate, args, polygons, save_as)
        if not native:
            polygons.check_references(candidate, initial_digest)
        return native
    return export_candidate, saved_path


def import_model(source, builtin_seed, require_mesh=True, scene_id=None):
    for obj in tuple(bpy.context.scene.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    original, offset = read_glb_json(source)
    polygons = PolygonSession(source, original, offset, builtin_seed, scene_id)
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
    polygons.freeze()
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
        raise RuntimeError("保存后未生成有效 GLB，请检查目标盘空间、写入权限及会话 stdout.log 中的导出失败原因")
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
    # fsync 捕获延迟写错误。替换正式文件前必须先在独占目录留下本次候选摘要。
    temporary = directory / ".save.version.tmp"
    with temporary.open("w", encoding="utf-8") as stream:
        stream.write(f"{revision}\n{state}\n{baseline}\n{detail}")
        stream.flush()
        os.fsync(stream.fileno())
    os.replace(temporary, directory / "save.version")
    (directory / ".save.interrupted").unlink(missing_ok=True)


class SourceConflict(RuntimeError):
    """原件已变更，不能通过再次点击保存来覆盖另一个版本。"""


def report_failure(error, blend, committed=False, blend_failed=False):
    reason = " ".join(str(error).splitlines())
    if isinstance(error, OSError) and (error.errno == errno.ENOSPC or getattr(error, "winerror", None) == 112):
        reason = "磁盘空间不足，请释放工作目录和目标目录所在磁盘的空间"
    if blend_failed:
        action = "请勿关闭窗口。检查空间和写入权限后重新保存 Blend"
    elif committed:
        action = "GLB 已发布，回执未完成。请保留工作副本并在本窗口再次保存"
    elif isinstance(error, SourceConflict):
        action = "未替换 GLB。请保留工作副本，回到 Feathrise 重新打开源文件并核对两份修改"
    else:
        action = "未替换 GLB。请保留工作副本，修正问题后在原窗口再次保存。若会话已退出，请参照中断恢复.txt"
    message = f"{reason}。{action}。工作副本路径 {blend}"
    try:
        print(f"[Feathrise 建模] 保存未完成：{message}", file=sys.stderr, flush=True)
    except OSError:
        pass  # 日志与回执可能在同一个满盘卷，仍要在实际窗口提示用户。
    if not bpy.app.background:
        manager = bpy.context.window_manager
        window = bpy.context.window or next(iter(manager.windows), None)
        if window is not None:
            def draw(menu, _context):
                for part in (reason, action, str(blend)):
                    for line in textwrap.wrap(part, 54):
                        menu.layout.label(text=line)
            try:
                with bpy.context.temp_override(window=window):
                    manager.popup_menu(draw, title="Feathrise 保存未完成", icon="ERROR")
            except RuntimeError:
                pass  # 窗口正在关闭时仍需完成错误回执。
    return message


class SaveProgress:
    """主文件和单件共用一次保存的回执，避免 Blender 在 save_post 前退出时沿用旧成功状态。"""

    def __init__(self, directory, baseline, saved_path, owns):
        self.directory, self.baseline = directory, baseline
        self.revision, self.inflight = 0, None

        @bpy.app.handlers.persistent
        def before(*args):
            blend = saved_path(args)
            if blend and owns(blend):
                self.begin(blend)

        @bpy.app.handlers.persistent
        def failed(*args):
            if self.inflight:
                self.fail("Blender 未能保存工作副本", self.inflight, blend_failed=True)

        bpy.app.handlers.save_pre.append(before)
        if hasattr(bpy.app.handlers, "save_post_fail"):
            bpy.app.handlers.save_post_fail.append(failed)
        publish_receipt(directory, 0, "ready", baseline)

    def begin(self, blend):
        self.revision += 1
        self.inflight = blend
        try:
            publish_receipt(self.directory, self.revision, "writing", self.baseline, str(blend))
            self.error = None
        except OSError as error:
            self.error = error
            # 满盘时同目录改名通常仍能完成。让上一次 ready 失效，绝不能据它清除新工作副本。
            try:
                os.replace(self.directory / "save.version", self.directory / ".save.interrupted")
            except OSError:
                try:
                    (self.directory / ".save.interrupted").touch()
                except OSError:
                    pass  # 储存介质完全不可写时，save_post 仍会给出明确失败提示。

    def check(self, blend):
        if self.inflight != blend:
            self.begin(blend)  # 旧版回调可能只在 save_post 才提供首次保存的路径。
        if self.error:
            raise self.error

    def prepare(self, candidate):
        with candidate.open("rb+") as stream:
            os.fsync(stream.fileno())
        digest = initial_digest(candidate)
        publish_receipt(self.directory, self.revision, "publishing", self.baseline, digest)
        return digest

    def finish(self, digest):
        publish_receipt(self.directory, self.revision, "ready", self.baseline, digest)
        self.inflight = None

    def fail(self, error, blend, committed=False, blend_failed=False):
        self.inflight = None
        message = report_failure(error, blend, committed, blend_failed)
        if committed:
            return  # 替换后断电或满盘，编辑器仍可按 publishing 摘要核对已经落盘的 GLB。
        try:
            publish_receipt(self.directory, self.revision, "error", self.baseline, message)
        except OSError as receipt_error:
            print(f"[Feathrise 建模] 回执写入失败：{receipt_error}", file=sys.stderr, flush=True)


def read_glb_json(path):
    with path.open("rb") as stream:
        stream.seek(12)
        size, kind = struct.unpack("<I4s", stream.read(8))
        if kind != b"JSON":
            raise RuntimeError("主场景 GLB 缺少 JSON 块。")
        return json.loads(stream.read(size)), 20 + size


def write_glb_json(path, data, old_header_size, binary=None):
    # 原采样器保持原始字节。只有实际网格修改会追加 BIN 数据，其它块始终原样复制。
    encoded = json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    encoded += b" " * (-len(encoded) % 4)
    trailing_size = path.stat().st_size - old_header_size
    temporary = path.with_name(f".{uuid.uuid4().hex}.glb")
    try:
        with path.open("rb") as source, temporary.open("xb") as output:
            source.seek(old_header_size)
            if binary is not None:
                size, kind = struct.unpack("<I4s", source.read(8))
                if kind != b"BIN\0" or size > len(binary):
                    raise ValueError("无法安全追加网格数据，原文件已保留")
                source.seek(size, 1)
                trailing_size += len(binary) - size
            output.write(struct.pack("<4sIII4s", b"glTF", 2, 20 + len(encoded) + trailing_size, len(encoded), b"JSON"))
            output.write(encoded)
            if binary is not None:
                output.write(struct.pack("<I4s", len(binary), b"BIN\0"))
                output.write(binary)
            shutil.copyfileobj(source, output, 1024 * 1024)
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def restore_mode(active, mode):
    # 原导出器可能退出编辑模式。保留用户当前 Blender 建模操作环境。
    if mode != "OBJECT" and active == bpy.context.view_layer.objects.active and active.mode == "OBJECT":
        if bpy.ops.object.mode_set.poll():
            bpy.ops.object.mode_set(mode=mode)


def open_asset_file(directory, source, plugin_path, frozen=None, main_scene_id=None):
    # 主场景在临时 Blend 中编辑并写回原路径；独立文件仍由 Blender 首次保存时询问 Blend 路径。
    source = source.resolve()
    expected = initial_digest(source)
    if frozen is not None and expected != frozen:
        raise RuntimeError("打开前源 GLB 已换代，请回到 Feathrise 重新选择。")
    baseline = expected
    published = {}
    export_candidate, saved_path = load_exporter(plugin_path)
    span, polygons = import_model(source, builtin_seed=False, require_mesh=False, scene_id=main_scene_id)
    if span is not None:
        frame_model(span)
    working_copy = directory / "model.blend" if main_scene_id else None
    if working_copy and "FINISHED" not in bpy.ops.wm.save_as_mainfile(filepath=str(working_copy), check_existing=False):
        raise RuntimeError("无法创建主场景工作副本。")
    if initial_digest(source) != expected:
        raise RuntimeError("导入期间 GLB 已被其他程序修改，请重新打开。")

    def owns(blend):
        return blend == working_copy if working_copy else (
            blend.suffix.casefold() == ".blend" and blend.with_suffix(".glb").resolve() == source
        )

    progress = SaveProgress(directory, baseline, saved_path, owns)

    @bpy.app.handlers.persistent
    def saved(*args):
        blend = saved_path(args)
        if blend is None or blend.suffix.casefold() != ".blend" or (working_copy and blend != working_copy):
            return
        nonlocal expected
        target = source if working_copy else blend.with_suffix(".glb")
        same_source = target.resolve() == source
        candidate = target.with_name(f".{target.stem}.{uuid.uuid4().hex}.glb")
        active = bpy.context.view_layer.objects.active
        mode = active.mode if active else "OBJECT"
        committed = False
        try:
            if same_source:
                progress.check(blend)
            elif target.exists() and published.get(target) != initial_digest(target):
                raise RuntimeError("同名 GLB 已存在或已被修改，请换名保存。")
            if initial_digest(source) != expected:
                raise SourceConflict("源 GLB 已被其他程序修改")
            native = export_candidate(candidate, args, polygons, save_as=not same_source)
            next_digest = progress.prepare(candidate) if same_source else initial_digest(candidate)
            if same_source and expected == baseline and next_digest != baseline:
                if initial_digest(source) != expected:
                    raise SourceConflict("导出期间源 GLB 已被其他程序修改")
                if not native:
                    polygons.freeze_source(baseline)
                if polygons.original:
                    polygons.original.freeze_source()
            # 冻结原件和持久化回执都可能耗时，最终核对应紧邻替换。
            if initial_digest(source) != expected:
                raise SourceConflict("导出期间源 GLB 已被其他程序修改")
            if same_source:
                if next_digest != expected:
                    os.replace(candidate, source)
                expected = next_digest
                committed = True
                progress.finish(expected)
            else:
                # 另存首次发布不能覆盖未知文件。后续仅可更新本会话上次发布的版本。
                if target in published:
                    if initial_digest(target) != published[target]:
                        raise RuntimeError("另存目标在导出期间已改变。")
                    os.replace(candidate, target)
                elif os.name == "nt":
                    os.rename(candidate, target)  # Windows 上目标已存在时失败，也适用于不支持硬链接的卷。
                else:
                    os.link(candidate, target)
                published[target] = next_digest
            print(f"[Feathrise 建模] 已更新 GLB：{target}", flush=True)
        except Exception as error:
            if same_source:
                progress.fail(error, blend, committed)
            else:
                report_failure(error, blend)
        finally:
            candidate.unlink(missing_ok=True)
            restore_mode(active, mode)

    bpy.app.handlers.save_post.append(saved)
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
    expected = os.environ.get("FEATHRISE_BLENDER_PLACEMENT_SHA256") or initial_digest(source)
    if initial_digest(source) != expected:
        raise RuntimeError("打开前源 GLB 已换代，请回到 Feathrise 重新选择。")
    # 新建的独立 GLB 是合法空场景，从空白画布开始建模。内置种子仍须导入网格。
    span, polygons = import_model(source, builtin_seed, require_mesh=builtin_seed)
    if initial_digest(source) != expected:
        raise RuntimeError("导入期间 GLB 已被其他程序修改，请重新打开。")
    if span is not None:
        frame_model(span)

    handlers = bpy.app.handlers.save_post
    def write_model(args, progress=None):
        candidate = directory / f".{uuid.uuid4().hex}.glb"
        try:
            if initial_digest(source) != expected:
                raise SourceConflict("外链源 GLB 已被修改")
            export_candidate(candidate, args, polygons)
            digest = progress.prepare(candidate) if progress else initial_digest(candidate)
            if initial_digest(source) != expected:
                raise SourceConflict("导出期间外链源 GLB 已被修改")
            os.replace(candidate, glb_path)
            return digest
        finally:
            candidate.unlink(missing_ok=True)

    # Blender 会自行捕获 save_post 异常。初次验证仍须把真正的插件错误传给启动方。
    initial_errors = []
    def initial_save(*args):
        try:
            write_model(args)
        except Exception as error:
            initial_errors.append(error)

    handlers.append(initial_save)
    try:
        result = bpy.ops.wm.save_as_mainfile(filepath=str(blend_path), check_existing=False)
    finally:
        handlers.remove(initial_save)
    if initial_errors:
        raise initial_errors[0]
    if "FINISHED" not in result or not blend_path.is_file() or blend_path.stat().st_size == 0:
        raise RuntimeError("Blender 未生成会话文件。")
    check_export(glb_path)
    baseline = initial_digest(glb_path)
    glb_path.unlink()  # 初始出件只验证插件就绪，不能进入场景历史。
    progress = SaveProgress(directory, baseline, saved_path, lambda blend: blend == blend_path)

    @bpy.app.handlers.persistent
    def saved(*args):
        if saved_path(args) != blend_path:
            return  # 仅本会话的保存可以返回场景，作者仍可另存长期源稿。
        active = bpy.context.view_layer.objects.active
        mode = active.mode if active else "OBJECT"
        committed = False
        try:
            progress.check(blend_path)
            digest = write_model(args, progress)
            committed = True
            progress.finish(digest)
        except Exception as error:
            progress.fail(error, blend_path, committed)
        finally:
            restore_mode(active, mode)

    handlers.append(saved)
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
