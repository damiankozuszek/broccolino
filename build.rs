//! Embeds the icon and the manifest in the Windows programs. A .res file is a plain list of resources, so we
//! assemble it ourselves without extra tools.
use std::path::Path;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
<application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
<dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
<longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
</windowsSettings></application>
</assembly>"#;

fn add(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    for v in [data.len() as u32, 32, (kind as u32) << 16 | 0xffff, (id as u32) << 16 | 0xffff, 0, 0x1030, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=installer/broccolino.ico");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let ico = std::fs::read("installer/broccolino.ico").unwrap();
    let mut res = Vec::new();
    add(&mut res, 0, 0, &[]);
    // The group header differs from the .ico header only in holding a number instead of a position in the file.
    let mut group = ico[..6].to_vec();
    for (i, e) in ico[6..].chunks(16).take(ico[4] as usize).enumerate() {
        let u32_at = |n: usize| u32::from_le_bytes(e[n..n + 4].try_into().unwrap()) as usize;
        let id = i as u16 + 1;
        group.extend(&e[..12]);
        group.extend(id.to_le_bytes());
        add(&mut res, 3, id, &ico[u32_at(12)..][..u32_at(8)]);
    }
    add(&mut res, 14, 1, &group);
    add(&mut res, 24, 1, MANIFEST.as_bytes());
    let to = Path::new(&std::env::var("OUT_DIR").unwrap()).join("app.res");
    std::fs::write(&to, res).unwrap();
    println!("cargo:rustc-link-arg-bins={}", to.display());
}
