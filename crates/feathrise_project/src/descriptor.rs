//! 工程清单的公共字节格式契约；文件系统归属、路径校验与迁移事务仍由调用方负责。

use serde::{de::DeserializeOwned, Serialize};

/// 所有新工程、编辑器保存和正式导出使用的唯一清单文件名。
pub const DESCRIPTOR_FILE_NAME: &str = "feathrise.toml";
/// 仅供尚未迁移的旧工程读取，普通流程不得再创建该文件。
pub const LEGACY_DESCRIPTOR_FILE_NAME: &str = "editor-project.json";
/// 按优先级查找当前清单；正式 TOML 始终优先于旧 JSON。
pub const DESCRIPTOR_FILE_NAMES: [&str; 2] = [DESCRIPTOR_FILE_NAME, LEGACY_DESCRIPTOR_FILE_NAME];
/// 工程清单只承载小型启动与资产路由信息，所有读取入口共用同一上限。
pub const DESCRIPTOR_MAX_BYTES: usize = 64 * 1024;

/// TOML 与旧 JSON 使用同一套工程字段，按受支持的清单文件名选择解析器。
pub fn parse_descriptor<T: DeserializeOwned>(name: &str, bytes: &[u8]) -> Result<T, String> {
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    match name {
        DESCRIPTOR_FILE_NAME => {
            let source = std::str::from_utf8(bytes)
                .map_err(|error| format!("工程清单不是 UTF-8：{error}"))?;
            toml::from_str(source).map_err(|error| format!("工程清单 TOML 无效：{error}"))
        }
        LEGACY_DESCRIPTOR_FILE_NAME => {
            serde_json::from_slice(bytes).map_err(|error| format!("工程清单 JSON 无效：{error}"))
        }
        _ => Err(format!("不支持的工程清单文件名：{name}")),
    }
}

/// 新建、迁移、保存及自有夹具共用正式 TOML 编码，并固定保留一个末尾换行。
pub fn serialize_descriptor<T: Serialize + ?Sized>(value: &T) -> Result<String, toml::ser::Error> {
    let mut source = toml::to_string_pretty(value)?;
    if !source.ends_with('\n') {
        source.push('\n');
    }
    Ok(source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_bom_prefixed_toml_and_legacy_json_with_the_same_fields() {
        let toml: serde_json::Value = parse_descriptor(
            DESCRIPTOR_FILE_NAME,
            b"\xef\xbb\xbfformat = 2\nid = 'shared-project'\n",
        )
        .unwrap();
        let json: serde_json::Value = parse_descriptor(
            LEGACY_DESCRIPTOR_FILE_NAME,
            b"\xef\xbb\xbf{\"format\":2,\"id\":\"shared-project\"}",
        )
        .unwrap();
        assert_eq!(toml, json);
    }

    #[test]
    fn serialization_round_trips_and_keeps_one_trailing_newline() {
        let value = json!({"format": 2, "id": "shared-project", "nested": {"enabled": true}});
        let source = serialize_descriptor(&value).unwrap();
        assert!(source.ends_with('\n'));
        assert!(!source.ends_with("\n\n"));
        assert_eq!(
            parse_descriptor::<serde_json::Value>(DESCRIPTOR_FILE_NAME, source.as_bytes()).unwrap(),
            value
        );
    }

    #[test]
    fn malformed_or_unsupported_inputs_report_the_selected_contract() {
        let toml =
            parse_descriptor::<serde_json::Value>(DESCRIPTOR_FILE_NAME, b"format = [").unwrap_err();
        let json =
            parse_descriptor::<serde_json::Value>(LEGACY_DESCRIPTOR_FILE_NAME, b"{").unwrap_err();
        let unknown = parse_descriptor::<serde_json::Value>("project.txt", b"{}").unwrap_err();
        assert!(toml.contains("TOML"), "{toml}");
        assert!(json.contains("JSON"), "{json}");
        assert!(unknown.contains("不支持的工程清单文件名"), "{unknown}");
        assert!(serialize_descriptor(&json!({"unsupported": null})).is_err());
    }
}
