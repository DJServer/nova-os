# NovaOS native packages

A version-one `.npkg` file contains one statically linked NovaOS x86_64 executable and metadata. Its name identifies the application independently of the host filename. Its three version components range from 0 to 65535. Every integer field is little-endian.

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | ASCII `NOVA-PK1` |
| 8 | 2 | NovaOS x86_64 application ABI identifier, currently 1 |
| 10 | 1 | Name length, 1 through 20 bytes |
| 11 | 1 | Reserved, zero |
| 12 | 2 | Major version |
| 14 | 2 | Minor version |
| 16 | 2 | Patch version |
| 18 | 4 | Executable length in bytes |
| 22 | Variable | Name bytes followed immediately by the exact executable bytes |

The name uses lowercase ASCII letters, digits and hyphens. It starts and ends with a letter or digit. The loader checks the package header, total length and the existing NovaOS user ELF rules, including the available heap window. The package contains no paths, scripts, resources, dependency declarations or signatures.

Use `cargo xtask package NAME VERSION ELF OUTPUT.npkg` to build a package and `cargo xtask package-info FILE.npkg` to validate it and read its metadata. Identical inputs produce identical bytes. Building requires a new output path.

The host console builder accepts a `.npkg` path and puts its executable in the read-only boot filesystem as `<name>.elf`. The package occupies one of the two optional boot entries. Its version exists on the host package, and the guest sees the executable. A package stored on a data disk can also be started with `run-disk <name>.npkg` in the user shell. It passes the disk filename as `argv[0]`. On an attached 4 MiB data disk, `pkg install FILE.npkg` registers the validated binary by the name and version inside the package. `pkg list` reads the installed entries, and `pkg run NAME [ARGS]` launches by that registered name. In this case `argv[0]` is the package name. `pkg remove NAME` removes the registration and leaves the staged package available for use or replacement.

The staged binary is the installed executable's backing store. While installed, its disk filename cannot be overwritten through `binary-put`. A launch checks the disk snapshot's length, checksum, version and package name against the registration. This layout uses a single file per package, so installation needs no second binary slot. It supports four binary slots shared by installed and staged packages.

Stage an update under a distinct filename and run `pkg update FILE.npkg`. The staged package must have the same manifest name and a strictly newer version, compared by major, minor and patch values. All validation completes before the registry switch. The current source and the preceding source of an updated package are protected while their registry snapshots are recoverable. A later registry write can release the older source for reuse. Automatic retrieval and repository authentication are later stages.

## Dependency metadata

Packages with requirements use signature `NOVA-PK2`. Byte 11 gives the dependency count (one or two). The package name is followed by one 27-byte record per dependency, then the executable. Each record stores a one-byte name length, three little-endian 16-bit minimum version components, and a zero-padded 20-byte name. Duplicate and self-referencing requirements are rejected. The ABI identifier and the disk-slot byte limit remain the same. Dependency-free packages continue to use `NOVA-PK1`.

Build dependencies with up to two `--requires NAME=VERSION` options. `package-info` displays the requirements. Stage the packages on the data disk and install dependencies first. Install and update require a matching installed package at the declared minimum version or newer. A transaction that introduces a cycle or removes a needed package is rejected before the registry is written. `run-disk` also checks a package's requirements. The host boot-filesystem builder accepts dependency-free packages.

## Signed local repositories

A repository directory contains a signed `index.nri` and versioned package files. The first 64 bytes of the index are its Ed25519 signature. The signed bytes start with `NOVA-REPO-1` and LF, followed by up to 16 LF-terminated rows in the form `NAME VERSION SIZE SHA256`. The index is limited to 2048 signed bytes. Rows are sorted by name and numeric version. Each digest is 64 lowercase hexadecimal characters. Package filenames are derived as `NAME-VERSION.npkg`.

The host checks the signature using an explicitly supplied, independently trusted Ed25519 public key in PEM format. It then checks the selected artifact's exact size, SHA-256 and manifest before writing anything to the data disk. The caller selects an explicit version. OpenSSL 3 or later is required for the host repository commands. The index format authenticates a snapshot and carries no timestamp or expiry. Freshness and downloading directly in the guest are future work.

Use `cargo xtask repo-build DIR PRIVATE_KEY FILE.npkg ...` to publish to a new directory, and `cargo xtask repo-stage DIR PUBLIC_KEY DISK NAME VERSION DEST.npkg` to verify and stage a package. Install the staged file using the existing `pkg install` flow. Keep the signing key outside the repository and distribute the trusted public key separately. [OpenSSL Ed25519 support](https://docs.openssl.org/3.0/man1/openssl-pkeyutl/#ed25519-and-ed448-algorithms)
