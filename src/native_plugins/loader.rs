//! 后台插件发现和C ABI装载；不把插件句柄、指针或动态库交给Bevy帧线程。
use feathrise_plugin_api::*;
use std::{
    collections::BTreeMap,
    ffi::c_void,
    path::PathBuf,
};

pub(super) use super::management::types::PackageManifest as Manifest;
pub(super) struct Package {
    pub manifest: Manifest,
    pub library: PathBuf,
    pub origin: super::management::types::PluginOrigin,
}

pub(super) struct Discovery {
    pub packages: Vec<Package>,
    pub states: BTreeMap<String, String>,
    pub origins: BTreeMap<String, super::management::types::PluginOrigin>,
    pub warnings: Vec<String>,
}

#[cfg(test)]
pub(super) fn discover(root: &std::path::Path) -> Result<Discovery, String> {
    discover_with_roots(&super::management::packages::roots_for_project(root)?)
}

pub(crate) fn discover_with_roots(
    roots: &super::management::types::PluginRoots,
) -> Result<Discovery, String> {
    let catalog = super::management::packages::catalog_at(
        roots,
        super::management::types::PluginScope::Project,
    )?;
    let mut result = Discovery {
        packages: Vec::new(),
        states: BTreeMap::new(),
        origins: BTreeMap::new(),
        // 保留旧包且已有同ID单文件只是迁移说明，由管理器展示，不进入加载失败通道。
        warnings: catalog.warnings,
    };
    for entry in catalog.entries {
        if let Some(origin) = &entry.origin {
            result.origins.insert(entry.id.clone(), origin.clone());
        } else if entry.legacy && entry.error.is_some()
            && let Some(origin) = super::management::packages::legacy_diagnostic_origin(&entry)
        {
            // 只保留拒载诊断的目录/清单身份；下面的error分支仍拒绝它进入Package和DLL装载。
            result.origins.insert(entry.id.clone(), origin);
        }
        // 同一批先检查全部身份再加载：重复ID的两个包都拒绝，目录顺序不能决定谁获胜。
        let status = if let Some(error) = entry.error {
            result.warnings.push(format!("{}：{error}", entry.id));
            format!("加载失败：{error}")
        } else if !entry.enabled {
            "已停用".into()
        } else if result.packages.len() >= MAX_PLUGINS {
            let error = "超过16个启用插件，未加载此包";
            result.warnings.push(format!("{}：{error}", entry.id));
            error.into()
        } else {
            match super::management::packages::inspect_package(&entry.directory) {
                Ok((manifest, library)) => {
                    let origin = entry.origin.ok_or("插件缺少经过摘要校验的实际来源")?;
                    result.packages.push(Package {
                        manifest,
                        library,
                        origin,
                    });
                    "加载中…".into()
                }
                Err(error) => {
                    result.warnings.push(format!("{}：{error}", entry.id));
                    format!("加载失败：{error}")
                }
            }
        };
        result.states.insert(entry.id, status);
    }
    Ok(result)
}

pub(super) struct Loaded {
    api: PluginApi,
    instance: *mut c_void,
    id: String,
}
impl Loaded {
    pub fn open(package: &Package, config: SessionConfig) -> Result<Self, String> {
        if config.plugin_id != package.manifest.id {
            return Err("会话插件ID与实际二进制元数据不一致".into());
        }
        // 实际装载前再次核对完整来源，不能把刷新目录得到的同ID新版当成本实例旧库。
        if super::management::packages::binary_digest(&package.library)? != package.origin.digest
            || read_plugin_metadata(&package.library)? != package.manifest
        {
            return Err("插件在发现后被外部修改，拒绝装载".into());
        }
        // 只允许包所在目录和标准系统位置解析Windows依赖；Linux插件使用自身$ORIGIN运行库。
        #[cfg(windows)]
        let library: libloading::Library = unsafe {
            libloading::os::windows::Library::load_with_flags(
                &package.library,
                0x00000100 | 0x00001000,
            )
        }
        .map_err(|e| format!("{}：{e:?}", crate::project::display_path(&package.library)))?
        .into();
        #[cfg(not(windows))]
        let library =
            unsafe { libloading::Library::new(&package.library) }.map_err(|e| e.to_string())?;
        // 即使握手失败，原生加载器也可能执行初始化；库保持映射到进程退出，不回收代码地址。
        let library = Box::leak(Box::new(library));
        let metadata_entry = unsafe { library.get::<MetadataEntry>(METADATA_SYMBOL) }
            .map_err(|e| format!("插件没有元数据约定函数：{e}"))?;
        let (code, metadata_bytes) = response::<MAX_METADATA_BYTES>(|context, write| unsafe {
            metadata_entry(context, write)
        });
        if code != OK
            || decode_plugin_metadata(&metadata_bytes)? != package.manifest
            || super::management::packages::binary_digest(&package.library)?
                != package.origin.digest
        {
            return Err("插件静态元数据、约定函数响应或装载文件摘要不一致".into());
        }
        let entry =
            unsafe { library.get::<PluginEntry>(ENTRY_SYMBOL) }.map_err(|e| e.to_string())?;
        let api = unsafe { entry() };
        if api.is_null() || (api as usize) % std::mem::align_of::<PluginApi>() != 0 {
            return Err("插件函数表为空或未对齐".into());
        }
        // 先读取固定头，不能把旧短表预先解释成完整结构。
        let header = api.cast::<u32>();
        let major = unsafe { header.read() };
        let size = unsafe { header.add(2).read() } as usize;
        if major != ABI_MAJOR || size < std::mem::size_of::<PluginApi>() {
            return Err("插件二进制接口版本或长度不兼容".into());
        }
        let api = unsafe { api.read() };
        let input = serde_json::to_vec(&config).map_err(|e| e.to_string())?;
        let mut instance = std::ptr::null_mut();
        let (code, output) = response::<MAX_MESSAGE_BYTES>(|context, write| unsafe {
            (api.create)(input.as_ptr(), input.len(), &mut instance, context, write)
        });
        if code != OK || instance.is_null() {
            if !instance.is_null() {
                unsafe { (api.destroy)(instance) };
            }
            return Err(format!(
                "插件创建失败（{code}）：{}",
                String::from_utf8_lossy(&output)
            ));
        }
        Ok(Self {
            api,
            instance,
            id: config.plugin_id,
        })
    }
    pub fn call(&mut self, request: &Request) -> Result<Snapshot, String> {
        let bytes = serde_json::to_vec(request).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err("插件请求超过512KiB".into());
        }
        let (code, output) = response::<MAX_MESSAGE_BYTES>(|context, write| unsafe {
            (self.api.invoke)(self.instance, bytes.as_ptr(), bytes.len(), context, write)
        });
        if code != OK {
            return Err(format!(
                "原生插件调用失败（{code}）；会话已停止，保存结果未确认，请检查磁盘后重开"
            ));
        }
        let snapshot: Snapshot =
            serde_json::from_slice(&output).map_err(|e| format!("插件响应无效：{e}"))?;
        snapshot.validate(&self.id)?;
        Ok(snapshot)
    }
}
impl Drop for Loaded {
    fn drop(&mut self) {
        unsafe { (self.api.destroy)(self.instance) };
    }
}
/// 元数据、创建错误和会话响应共用一次性回调。创建成功无需正文，其他调用由各自的解码器校验内容。
fn response<const LIMIT: usize>(
    invoke: impl FnOnce(*mut c_void, WriteResponse) -> i32,
) -> (i32, Vec<u8>) {
    let mut reply = Reply::Pending;
    let code = invoke((&mut reply as *mut Reply).cast(), receive::<LIMIT>);
    match reply {
        Reply::Pending => (code, Vec::new()),
        Reply::Written(bytes) => (code, bytes),
        // 即使 DLL 忽略了回调错误，也不能采用第一段或截断的结果。保留 DLL 自身的故障码。
        Reply::Invalid => (if code == OK { INVALID } else { code }, Vec::new()),
    }
}

enum Reply {
    Pending,
    Written(Vec<u8>),
    Invalid,
}

/// DLL 只在调用期间同步提供可读字节；宿主在回调返回前复制，双方各自释放自己的内存。
unsafe extern "C" fn receive<const LIMIT: usize>(
    context: *mut c_void,
    ptr: *const u8,
    len: usize,
) -> i32 {
    let Some(reply) = (unsafe { context.cast::<Reply>().as_mut() }) else {
        return INVALID;
    };
    if !matches!(reply, Reply::Pending) || ptr.is_null() || len > LIMIT {
        *reply = Reply::Invalid;
        return INVALID;
    }
    *reply = Reply::Written(unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec());
    OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_owns_bytes_and_keeps_create_errors_and_optional_output() {
        let mut bytes = "创建失败".as_bytes().to_vec();
        let (code, output) = response::<MAX_MESSAGE_BYTES>(|context, write| {
            assert_eq!(unsafe { write(context, bytes.as_ptr(), bytes.len()) }, OK);
            bytes.fill(0);
            INVALID
        });
        assert_eq!(code, INVALID);
        assert_eq!(output, "创建失败".as_bytes());
        assert_eq!(response::<MAX_MESSAGE_BYTES>(|_, _| OK), (OK, Vec::new()));
    }

    #[test]
    fn metadata_and_message_keep_distinct_response_limits() {
        fn check<const LIMIT: usize>() {
            for (len, expected) in [(LIMIT, OK), (LIMIT + 1, INVALID)] {
                let bytes = vec![1; len];
                let (code, _) = response::<LIMIT>(|context, write| unsafe {
                    write(context, bytes.as_ptr(), len)
                });
                assert_eq!(code, expected);
            }
        }
        check::<MAX_METADATA_BYTES>();
        check::<MAX_MESSAGE_BYTES>();
    }

    #[test]
    fn duplicate_or_invalid_writes_invalidate_the_entire_response() {
        for first in [&[][..], &[1][..]] {
            let result = response::<MAX_MESSAGE_BYTES>(|context, write| unsafe {
                assert_eq!(write(context, first.as_ptr(), first.len()), OK);
                assert_eq!(write(context, first.as_ptr(), first.len()), INVALID);
                OK // 模拟 DLL 忽略写入失败。
            });
            assert_eq!(result, (INVALID, Vec::new()));
        }
        let result = response::<MAX_MESSAGE_BYTES>(|context, write| unsafe {
            write(context, std::ptr::null(), 0);
            FAULT
        });
        assert_eq!(result, (FAULT, Vec::new()));
    }
}
