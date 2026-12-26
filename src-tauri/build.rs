//! 生成Tauri构建上下文，保持平台资源与应用配置一致。

/// 根据tauri.conf.json生成桌面构建所需资源。
fn main() {
    tauri_build::build();
    // Tauri默认只为正式二进制嵌入控件清单。真实WebView集成测试也需要
    // comctl32 v6的TaskDialogIndirect，否则Windows在测试入口前即报0xc0000139。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("缺少构建输出目录"));
        println!(
            "cargo:rustc-link-arg-tests={}",
            out.join("resource.lib").display()
        );
    }
}
