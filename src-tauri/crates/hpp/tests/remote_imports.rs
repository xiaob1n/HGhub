use hghub_hpp::PluginManager;
use serde_json::json;

/// 真实读取层的限制覆盖更新入口，不能靠并发导入替换来源绕过 HTTP 参数检查。
#[tokio::test]
async fn remote_host_rejects_local_preview_and_plugin_update_url() {
    let dir = tempfile::tempdir().unwrap();
    let local_plugin = dir.path().join("local-update.js");
    let source = include_str!("fixtures/synthetic.js");
    std::fs::write(&local_plugin, source.replace("1.0.0", "2.0.0")).unwrap();
    let manager = PluginManager::open(dir.path().join("server"))
        .unwrap()
        .remote_imports_only();
    let preview = manager
        .preview_import(vec![local_plugin.to_string_lossy().into()], "local-preview")
        .await
        .unwrap();
    assert!(preview.items.iter().all(|item| item
        .error
        .as_ref()
        .is_some_and(|error| error.message.contains("HTTP(S)"))));
    let source = source.replace(
        "protocol: 1,",
        &format!(
            "protocol: 1, updateUrl: {},",
            json!(local_plugin.to_string_lossy())
        ),
    );
    manager.import_code(source, None, false).await.unwrap();
    let updates = manager
        .check_updates(vec!["fixture.source".into()], "local-update")
        .await
        .unwrap();
    assert_eq!(updates.statuses[0].status, "failed");
    assert!(updates.statuses[0]
        .error
        .as_ref()
        .unwrap()
        .message
        .contains("HTTP(S)"));
    assert_eq!(manager.list().await[0].meta.version, "1.0.0");

    // 桌面宿主仍可读取用户主动选择的本地文件，不改变既有文件导入行为。
    let desktop = PluginManager::open(dir.path().join("desktop")).unwrap();
    let preview = desktop
        .preview_import(
            vec![local_plugin.to_string_lossy().into()],
            "desktop-preview",
        )
        .await
        .unwrap();
    assert!(preview.items[0].error.is_none());
}
