fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    // 版本号来自 Cargo.toml，改动版本后 exe 属性里的文件版本会跟着变。
    println!("cargo:rerun-if-changed=Cargo.toml");
    let version = format!("{}.0", env!("CARGO_PKG_VERSION"));

    let mut res = winresource::WindowsResource::new();
    res.set_icon("icon.ico");
    res.set("ProductName", "极简便签 · 液态玻璃版");
    res.set("FileDescription", "极简便签 · 液态玻璃版 - 置顶便签");
    res.set("CompanyName", "Tiny Notes");
    res.set("LegalCopyright", "MIT License");
    res.set("OriginalFilename", "极简便签-液态玻璃版.exe");
    res.set("FileVersion", &version);
    res.set("ProductVersion", &version);
    res.compile().expect("failed to compile Windows resources");
}
