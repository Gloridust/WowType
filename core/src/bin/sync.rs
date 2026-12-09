//! `wowtype-sync`：跨设备剪贴板的配对命令行，设置界面调它。用法见 `wowtype_sync::cli`。

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "linux")]
    if args.as_slice() == ["network-policy"] {
        std::process::exit(i32::from(!wowtype_platform_policy::NetworkPolicy::current().allows_network()));
    }
    std::process::exit(wowtype_sync::cli::run(&args, &mut std::io::stdout()));
}
