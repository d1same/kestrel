fn main() {
    println!("cargo:rerun-if-changed=../../assets/kestrel.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/kestrel.ico");
        res.set("ProductName", "Kestrel Console");
        res.set("FileDescription", "Kestrel Console — Native Remote Desktop Viewer");
        res.set("CompanyName", "Kestrel Open Source");
        res.set("LegalCopyright", "MIT License - Kestrel Contributors");
        res.set("OriginalFilename", "KestrelConsole.exe");
        res.set("InternalName", "kestrel-desktop");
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
