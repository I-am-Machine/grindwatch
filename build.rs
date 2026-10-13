fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    if std::env::var("HOST").map_or(false, |h| !h.contains("windows")) {
        if let Ok(p) = which("x86_64-w64-mingw32-windres") {
            res.set_windres_path(&p);
        }
        if let Ok(p) = which("x86_64-w64-mingw32-ar") {
            res.set_ar_path(&p);
        }
    }
    res.set_icon("assets/icon.ico")
        .set("ProductName", "Grindwatch")
        .set("FileDescription", "Grindwatch")
        .set("InternalName", "Grindwatch")
        .set("OriginalFilename", "Grindwatch.exe")
        .set("Comments", "Farm-Monitor für Ragnarok Zero Global, liest nur Bildschirmpixel")
        .set("CompanyName", "I-Am-Machine")
        .set("LegalCopyright", "I-Am-Machine")
        .set_language(0x0407);
    // Embedded as a file, byte for byte (the inline form would put a space before the XML
    // declaration).
    let manifest_path = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("app.manifest");
    std::fs::write(&manifest_path, manifest()).expect("Manifest schreiben");
    res.set_manifest_file(&manifest_path.to_string_lossy());
    res.compile().expect("Windows-Ressourcen konnten nicht eingebettet werden");
}

/// Application manifest: runs with the user's rights (never asks for admin), declares Windows 10
/// and 11, per-monitor DPI awareness (as the code sets it at start) and the current common
/// controls, so message boxes look like the rest of Windows.
fn manifest() -> String {
    let v = |k: &str| std::env::var(k).ok().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let version = format!("{}.{}.{}.0", v("CARGO_PKG_VERSION_MAJOR"), v("CARGO_PKG_VERSION_MINOR"), v("CARGO_PKG_VERSION_PATCH"));
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="IAmMachine.Grindwatch" version="{version}" processorArchitecture="*"/>
  <description>Grindwatch</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#
    )
}

fn which(name: &str) -> Result<String, ()> {
    let path = std::env::var("PATH").map_err(|_| ())?;
    for dir in path.split(':') {
        let p = std::path::Path::new(dir).join(name);
        if p.is_file() {
            return Ok(p.to_string_lossy().into_owned());
        }
    }
    Err(())
}
