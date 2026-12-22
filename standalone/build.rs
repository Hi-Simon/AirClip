// SPDX-License-Identifier: GPL-2.0-only
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // 只给发布脚本指定的桌面入口链接图标。库、测试和插件无需资源编译器。
    println!("cargo:rerun-if-env-changed=AIRCLIP_DESKTOP_RES");
    if let Ok(path) = std::env::var("AIRCLIP_DESKTOP_RES")
        && !path.is_empty()
    {
        println!("cargo:rerun-if-changed={path}");
        println!("cargo:rustc-link-arg-bin=airclip-desktop={path}");
    }
    // Rust 和 OLE 通过数字协商文件表示，绝不从管道接收路径、扩展名或文件名。
    println!("cargo:rerun-if-changed=helper/kinds.inc");
    println!("cargo:rerun-if-changed=helper/copied.h");
    println!("cargo:rerun-if-changed=helper/storage.h");
    println!("cargo:rerun-if-changed=helper/folder.h");
    let mut types = String::from("pub const TYPES:&[(&str,&str)]=&[");
    for line in include_str!("helper/kinds.inc")
        .lines()
        .filter_map(|s| s.strip_prefix("NC_KIND("))
    {
        let mut row = line.split(',');
        let ext = row.next().unwrap();
        let uti = row.next().unwrap();
        assert!(ext.bytes().all(|b| b.is_ascii_alphanumeric()));
        types.push_str(&format!("({ext:?},{uti}),"));
    }
    types.push_str("];");
    std::fs::write(
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("kinds.rs"),
        types,
    )
    .unwrap();
    println!("cargo:rerun-if-changed=src/imaging.cpp");
    cc::Build::new()
        .cpp(true)
        .file("src/imaging.cpp")
        .flag_if_supported("/std:c++17")
        .flag_if_supported("/utf-8")
        .warnings_into_errors(true)
        .compile("nc_imaging");
    for source in [
        "src/desktop.cpp",
        "src/embedded.cpp",
        "src/network.h",
        "src/desktop/login.h",
        "src/desktop/uninstall.h",
        "src/desktop/update.h",
        "src/desktop/about.h",
        "src/desktop/support.h",
        "src/panel.h",
        "helper/provider.h",
        "helper/transfer.h",
        "helper/identity.h",
        "helper/channel.h",
        "helper/virtual.h",
    ] {
        println!("cargo:rerun-if-changed={source}");
    }
    // 独立版的窗口和内嵌 OLE 服务按需链接。插件入口不启动窗口或助手。
    cc::Build::new()
        .cpp(true)
        .files(["src/desktop.cpp", "src/embedded.cpp"])
        .flag("/std:c++20")
        .flag("/utf-8")
        .flag("/EHsc")
        .flag("/permissive-")
        .warnings_into_errors(true)
        .compile("nc_desktop");
    for lib in [
        "gdiplus", "shell32", "user32", "advapi32", "gdi32", "bcrypt", "userenv", "wtsapi32",
        "iphlpapi", "dwmapi", "oleaut32", "crypt32",
    ] {
        println!("cargo:rustc-link-lib={lib}");
    }
    // 单独的调试归档只供离线测试和沙箱程序调用。发布插件不编译此文件。
    if std::env::var("PROFILE").as_deref() == Ok("debug") {
        println!("cargo:rerun-if-changed=examples/virtual_file.cpp");
        cc::Build::new()
            .cpp(true)
            .file("examples/virtual_file.cpp")
            .flag_if_supported("/std:c++17")
            .flag_if_supported("/utf-8")
            .warnings_into_errors(true)
            .compile("nc_offline_file");
        println!("cargo:rerun-if-changed=examples/pdf_path.cpp");
        cc::Build::new()
            .cargo_metadata(false)
            .cpp(true)
            .file("examples/pdf_path.cpp")
            .flag("/std:c++20")
            .flag("/utf-8")
            .flag("/EHsc")
            .flag("/permissive-")
            .warnings_into_errors(true)
            .compile("nc_memory_pdf");
        let sample = "examples/phone_lab/document.cpp";
        if std::path::Path::new(sample).is_file() {
            println!("cargo:rerun-if-changed={sample}");
            cc::Build::new()
                .cpp(true)
                .file(sample)
                .flag_if_supported("/std:c++17")
                .flag_if_supported("/utf-8")
                .warnings_into_errors(true)
                .compile("nc_lab_file");
            println!("cargo:rustc-link-lib=shlwapi");
            println!("cargo:rustc-link-lib=comctl32");
        }
        println!("cargo:rustc-link-lib=shell32");
    }
    for lib in ["ole32", "windowscodecs", "uuid"] {
        println!("cargo:rustc-link-lib={lib}");
    }
    // 示例有独立的模拟会话 ABI。只链接必要的原生对象，避免把设备 ABI 引入两次。
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // Debug 下 TLS、XPC 和设备校验的内联 Future 较大，只增加虚拟栈预留。
        println!("cargo:rustc-link-arg=/STACK:16777216");
    }
}
