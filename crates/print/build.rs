//! Delay importing Windows print support until a native job needs it.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    for (setting, expected) in [("CARGO_CFG_TARGET_OS", "windows"), ("CARGO_CFG_TARGET_ENV", "msvc")] {
        if !std::env::var_os(setting).is_some_and(|actual| actual == expected) {
            return;
        }
    }
    for argument in ["/DELAYLOAD:windows.data.pdf.dll", "/DELAYLOAD:prntvpt.dll", "delayimp.lib"] {
        println!("cargo::rustc-link-arg={argument}");
    }
}
