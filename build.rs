//! 构建脚本：把 `assets/app-icon.ico` 与版本信息嵌入 exe，
//! 这样资源管理器、任务栏和文件属性里都能看到图标与名称。

fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/app-icon.ico");
    res.set("ProductName", "AssocSnap");
    res.set(
        "FileDescription",
        "AssocSnap — Windows 默认打开方式快照管理",
    );
    res.set("OriginalFilename", "assocsnap.exe");
    res.set("LegalCopyright", "MIT License");
    res.set("ProductVersion", env!("CARGO_PKG_VERSION"));
    res.set("FileVersion", env!("CARGO_PKG_VERSION"));
    if let Err(err) = res.compile() {
        // 没有资源编译器（例如精简的构建环境）时不让构建失败，只是没有 exe 图标。
        println!("cargo:warning=嵌入图标失败：{err}");
    }
}
