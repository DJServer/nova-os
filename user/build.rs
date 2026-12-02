fn main() {
    println!("cargo:rerun-if-changed=link.ld");
    println!("cargo:rustc-link-arg-bin=nova-user=-Tuser/link.ld");
    println!("cargo:rustc-link-arg-bin=nova-user=-zmax-page-size=4096");
    println!("cargo:rustc-link-arg-bin=nova-user=-s");
}
