fn main() {
    #[cfg(all(target_os = "macos", feature = "sparkle"))]
    {
        println!("cargo:rerun-if-env-changed=SPARKLE_DIR");
        println!("cargo:rerun-if-changed=src/sparkle.m");
        let root = std::env::var("SPARKLE_DIR").expect("Use ./package-mac.sh for Sparkle builds");
        cc::Build::new()
            .file("src/sparkle.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .flag(format!("-F{root}"))
            .compile("lk_updates");
        println!("cargo:rustc-link-search=framework={root}");
        println!("cargo:rustc-link-lib=framework=Sparkle");
        println!("cargo:rustc-link-arg-bin=ludokeep=-Wl,-rpath,@executable_path/../Frameworks");
    }
}
