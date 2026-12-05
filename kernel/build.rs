fn main() {
    // An absolute path keeps the link working whatever directory rustc runs in.
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("link.ld");
    println!("cargo:rerun-if-changed=link.ld");
    println!(
        "cargo:rustc-link-arg-bin=nova-kernel=-T{}",
        script.display()
    );
}
