fn main() {
    println!("cargo:rerun-if-changed=../../assets/kestrel.ico");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    let git_sha = std::env::var("GITHUB_SHA")
        .ok()
        .filter(|s| s.len() >= 7)
        .map(|s| s[..7].to_string())
        .or_else(|| {
            std::process::Command::new("git")
                .args(["rev-parse", "--short=7", "HEAD"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "dev".to_string());
    println!("cargo:rustc-env=KESTREL_GIT_SHA={}", git_sha);
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // Embed Apple's __CGPreLoginApp,__cgpreloginapp Mach-O section into the kestrel-agent binary
        // so WindowServer / IOHIDFamily authorizes CGEventPost keyboard & mouse injection at the
        // macOS pre-login LoginWindow screen after reboot.
        if let Ok(out_dir) = std::env::var("OUT_DIR") {
            let marker = std::path::PathBuf::from(out_dir).join("cgpreloginapp.bin");
            if std::fs::write(&marker, [0u8; 1]).is_ok() {
                println!(
                    "cargo:rustc-link-arg-bin=kestrel-agent=-Wl,-sectcreate,__CGPreLoginApp,__cgpreloginapp,{}",
                    marker.display()
                );
            }
        }
    }
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/kestrel.ico");
        res.set("ProductName", "Kestrel Remote Desktop");
        res.set("FileDescription", "Kestrel Zero-Port E2EE Remote Host Agent");
        res.set("CompanyName", "Kestrel Open Source");
        res.set("LegalCopyright", "MIT License - Kestrel Contributors");
        res.set("OriginalFilename", "kestrel-agent.exe");
        res.set("InternalName", "kestrel-agent");
        res.set("FileVersion", env!("CARGO_PKG_VERSION"));
        res.set("ProductVersion", env!("CARGO_PKG_VERSION"));
        res.set_manifest(
            r#"
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#,
        );
        let _ = res.compile();
    }
}
