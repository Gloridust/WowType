//! `wowtype-sync`：跨设备剪贴板配对和 WebDAV 数据同步的命令行，设置界面调它。
//!
//! `webdav-` 开头的子命令交给 `wowtype_core::datasync::cli`，其余保持原来的配对命令行为。

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = if wowtype_core::datasync::cli::is_webdav_command(&args) {
        wowtype_core::datasync::cli::run(&args, &mut std::io::stdout())
    } else {
        wowtype_sync::cli::run(&args, &mut std::io::stdout())
    };
    std::process::exit(code);
}
