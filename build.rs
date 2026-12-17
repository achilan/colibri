fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // El backend Metal de whisper.cpp usa `@available`, que depende del
    // runtime de clang; al enlazar desde Rust hay que pedirlo a mano.
    let macos = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    if macos && std::env::var("CARGO_FEATURE_WHISPER").is_ok() {
        if let Ok(out) = std::process::Command::new("clang").arg("--print-runtime-dir").output() {
            let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !dir.is_empty() {
                println!("cargo:rustc-link-search=native={dir}");
                println!("cargo:rustc-link-lib=static=clang_rt.osx");
            }
        }
    }
}
