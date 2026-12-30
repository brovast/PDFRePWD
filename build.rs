fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("src/icon.ico");
        res.set("ProductName", "PDFRePWD");
        res.set("FileDescription", "PDFRePWD - \u{6587}\u{6863}\u{9650}\u{5236}\u{5BC6}\u{7801}\u{79FB}\u{9664}\u{4E0E}\u{8BBE}\u{7F6E}\u{5DE5}\u{5177}");
        res.set("ProductVersion", "1.0.0.0");
        res.set("FileVersion", "1.0.0.0");
        res.set("OriginalFilename", "PDFRePWD.exe");
        res.set("LegalCopyright", "Copyright (c) 2026 brovast");
        res.set_manifest(concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">"#,
            r#"<assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="PDFRePWD" type="win32"/>"#,
            r#"<description>PDFRePWD</description>"#,
            r#"<dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>"#,
            r#"<application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>"#,
            r#"<dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>"#,
            r#"<dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>"#,
            r#"<longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>"#,
            r#"</windowsSettings></application>"#,
            r#"<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>"#,
            r#"<supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>"#,
            r#"</application></compatibility>"#,
            r#"</assembly>"#
        ));
        res.compile().expect("failed to compile Windows resources");
    }
    println!("cargo:rerun-if-changed=src/icon.ico");
}
