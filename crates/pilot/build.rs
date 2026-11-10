// Version info of pilot.dll (file properties). pilot.exe gets its own in scripts\stamp-exe.ps1.
#[cfg(target_os = "windows")]
fn main() {
    winres::WindowsResource::new()
        .set("FileDescription", "Pilot")
        .set("ProductName", "Pilot")
        .set("CompanyName", "Pilot")
        .set("LegalCopyright", "© 2026 Pilot")
        .compile()
        .unwrap();
}

#[cfg(not(target_os = "windows"))]
fn main() {}
