# Desktop decision — Standalone Rust window SDK

The host initializes a new Cargo workspace with an example, the pinned NovaOS Rust target and a copy of the general user linker script. Its one application dependency is a path to the existing `nova-user` crate. The existing native packager validates the resulting ELF and encodes it as package ABI 1. The application and guest use a matching checkout during the preview.

The window runtime reexports its event, geometry and canvas types so external projects can target the same `Application` interface as built-in clients. The runtime continues to check surface version 6 and the grant's size and rights. The installed-package loader runs the example as an ordinary Desktop client with a surface grant. The SDK uses the existing package parser, version checks and resource ownership rules.

The integration test creates a workspace in a temporary directory, builds it with the pinned toolchain and mounts the package on a disposable VFS volume in QEMU. It boots the regular console image, checks refusal of a package with application ABI 2, installs the valid external package and opens it through Apps. The test verifies the example's response to both keyboard and pointer input on the framebuffer.
