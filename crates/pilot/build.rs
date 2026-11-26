fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources();
    }
}

// Version info of pilot.dll (file properties). pilot.exe gets its own in scripts\stamp-exe.ps1.
#[cfg(target_os = "windows")]
fn windows_resources() {
    winres::WindowsResource::new()
        .set("FileDescription", "Pilot")
        .set("ProductName", "Pilot")
        .set("CompanyName", "Pilot")
        .set("LegalCopyright", "© 2026 Pilot")
        .compile()
        .unwrap();
}

#[cfg(not(target_os = "windows"))]
fn windows_resources() {
    use std::{env, fs, path::PathBuf, process::Command};

    assert_eq!(env::var("CARGO_CFG_TARGET_ENV").as_deref(), Ok("msvc"));
    println!("cargo:rerun-if-env-changed=LLVM_RC");
    let rc = env::var_os("LLVM_RC").unwrap_or_else(|| "llvm-rc".into());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let source = out.join("pilot-version.rc");
    let resource = out.join("pilot-version.res");
    let major = env!("CARGO_PKG_VERSION_MAJOR");
    let minor = env!("CARGO_PKG_VERSION_MINOR");
    let patch = env!("CARGO_PKG_VERSION_PATCH");
    let version = env!("CARGO_PKG_VERSION");
    fs::write(&source, format!(r#"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004
FILETYPE 0x2
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "FileDescription", "Pilot"
            VALUE "ProductName", "Pilot"
            VALUE "CompanyName", "Pilot"
            VALUE "FileVersion", "{version}"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#)).expect("write Pilot Windows version information");
    let status = Command::new(rc).arg("/FO").arg(&resource).arg(source)
        .status().expect("run llvm-rc for the Windows cross-build");
    assert!(status.success(), "llvm-rc failed to compile Pilot version information");
    println!("cargo:rustc-link-arg-cdylib={}", resource.display());
}
