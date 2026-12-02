fn main() {
    println!("cargo:rerun-if-changed=link.ld");
    println!("cargo:rustc-link-arg-bin=nova-kernel=-Tkernel/link.ld");
}
