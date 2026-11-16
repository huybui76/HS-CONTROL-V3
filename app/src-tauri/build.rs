fn main() {
    // The FFmpeg sidecar carries the target triple in its name, so the runtime must
    // know which triple this binary was built for. `TARGET` is set by cargo for
    // build scripts and is exactly that string.
    if let Ok(target) = std::env::var("TARGET") {
        println!("cargo:rustc-env=SC_TARGET_TRIPLE={target}");
    }
    tauri_build::build()
}
