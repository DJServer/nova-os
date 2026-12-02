fn main() {
    println!("cargo:rerun-if-changed=link.ld");
    for bin in ["nova-user", "nova-hello", "nova-shell", "nova-app"] {
        println!("cargo:rustc-link-arg-bin={bin}=-Tuser/link.ld");
        println!("cargo:rustc-link-arg-bin={bin}=-zmax-page-size=4096");
        println!("cargo:rustc-link-arg-bin={bin}=-s");
    }
}
