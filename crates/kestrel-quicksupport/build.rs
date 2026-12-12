fn main() {
    println!("cargo:rerun-if-changed=../../assets/kestrel.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/kestrel.ico");
        res.set("ProductName", "Kestrel Quick Support");
        res.set("FileDescription", "Kestrel Safe One-Time Remote Support Helper");
        res.set("CompanyName", "Kestrel Open Source");
        res.set("LegalCopyright", "MIT License - Kestrel Contributors");
        res.set("OriginalFilename", "kestrel-quicksupport.exe");
        res.set("InternalName", "kestrel-quicksupport");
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
