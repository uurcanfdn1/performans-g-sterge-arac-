fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/performans.ico");
    println!("cargo:rerun-if-env-changed=PERFORMANS_TEST_NO_UAC");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = std::env::var("CARGO_PKG_VERSION").expect("Cargo package version missing");
        let manifest = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="VERSION_PLACEHOLDER" processorArchitecture="*" name="Performans" type="win32"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges>
      <requestedExecutionLevel level="requireAdministrator" uiAccess="false"/>
    </requestedPrivileges></security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>"#;
        // Only test harnesses may opt out of UAC so Windows CI can execute them.
        // Normal binaries, including release builds, continue requiring admin.
        let manifest = manifest.replace("VERSION_PLACEHOLDER", &format!("{version}.0"));
        let manifest = if std::env::var("PERFORMANS_TEST_NO_UAC").as_deref() == Ok("1") {
            manifest.replace("level=\"requireAdministrator\"", "level=\"asInvoker\"")
        } else {
            manifest
        };
        winres::WindowsResource::new()
            .set("ProductName", "Performans")
            .set("FileDescription", "Performans")
            .set("FileVersion", &version)
            .set("ProductVersion", &version)
            .set("OriginalFilename", "performans.exe")
            .set_icon("assets/performans.ico")
            .set_manifest(&manifest)
            .compile().expect("Performans Windows resource compilation failed");
    }
}
