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

The name uses lowercase ASCII letters, digits and hyphens. It starts and ends with a letter or digit. The loader checks the package header, total length and the existing NovaOS user ELF rules, including the available shared-buffer window and a heap region free of segments. The package contains no paths, scripts, resources, dependency declarations or signatures.

Use `cargo xtask package NAME VERSION ELF OUTPUT.npkg` to build a package and `cargo xtask package-info FILE.npkg` to validate it and read its metadata. Identical inputs produce identical bytes. Building requires a new output path.

The host console builder accepts a `.npkg` path and puts its executable in the read-only boot filesystem as `<name>.elf`. The package occupies one of the two optional boot entries. Its version exists on the host package, and the guest sees the executable. A package stored on a data disk can also be started with `run-disk <name>.npkg` in the user shell. It passes the disk filename as `argv[0]`. On an attached 4 MiB data disk, `pkg install FILE.npkg` registers the validated binary by the name and version inside the package. `pkg list` reads the installed entries, and `pkg run NAME [ARGS]` launches by that registered name. In this case `argv[0]` is the package name. `pkg remove NAME` removes the registration and leaves the staged package available for use or replacement.

The staged binary is the installed executable's backing store. While installed, its disk filename cannot be overwritten through `binary-put`. A launch checks the disk snapshot's length, checksum, version and package name against the registration. This layout uses a single file per package, so installation needs no second binary slot. It supports four binary slots shared by installed and staged packages.

Stage an update under a distinct filename and run `pkg update FILE.npkg`. The staged package must have the same manifest name and a strictly newer version, compared by major, minor and patch values. All validation completes before the registry switch. The current source and the preceding source of an updated package are protected while their registry snapshots are recoverable. A later registry write can release the older source for reuse. Use a signed repository to authenticate and stage a package from the host.

## Dependency metadata

Packages with requirements use signature `NOVA-PK2`. Byte 11 gives the dependency count (one or two). The package name is followed by one 27-byte record per dependency, then the executable. Each record stores a one-byte name length, three little-endian 16-bit minimum version components, and a zero-padded 20-byte name. Duplicate and self-referencing requirements are rejected. The ABI identifier and the disk-slot byte limit remain the same. Dependency-free packages continue to use `NOVA-PK1`.

Build dependencies with up to two `--requires NAME=VERSION` options. `package-info` displays the requirements. Stage the packages on the data disk and install dependencies first. Install and update require a matching installed package at the declared minimum version or newer. A transaction that introduces a cycle or removes a needed package is rejected before the registry is written. `run-disk` also checks a package's requirements. The host boot-filesystem builder accepts dependency-free packages.

## Signed repositories

A repository directory contains a signed `index.nri` and versioned package files. The first 64 bytes of the index are its Ed25519 signature. The signed bytes start with `NOVA-REPO-1` and LF, followed by up to 16 LF-terminated rows in the form `NAME VERSION SIZE SHA256`. The index is limited to 2048 signed bytes. Rows are sorted by name and numeric version. Each digest is 64 lowercase hexadecimal characters. Package filenames are derived as `NAME-VERSION.npkg`.

The host checks the signature using an explicitly supplied, independently trusted Ed25519 public key in PEM format. It then checks the selected artifact's exact size, SHA-256 and manifest before writing anything to the data disk. The caller selects an explicit version. OpenSSL 3 or later is required for the host repository commands.

Use `cargo xtask repo-build DIR PRIVATE_KEY FILE.npkg ...` to publish an untimed local snapshot to a new directory, and `cargo xtask repo-stage DIR PUBLIC_KEY DISK NAME VERSION DEST.npkg` to verify and stage a package. Install the staged file using the existing `pkg install` flow. Keep the signing key outside the repository and distribute the trusted public key separately. [OpenSSL Ed25519 support](https://docs.openssl.org/3.0/man1/openssl-pkeyutl/#ed25519-and-ed448-algorithms)

To publish a time-limited snapshot use `cargo xtask repo-build DIR PRIVATE_KEY --validity FROM UNTIL FILE.npkg ...`. The signed message uses `NOVA-REPO-2` followed by LF, a line containing `FROM UNTIL` in Unix seconds, and the same package rows as version 1. The interval is inclusive at `FROM` and exclusive at `UNTIL` and must be between one second and seven days. A version 2 directory also works with `repo-stage`, which enforces the same time window.

Serve the directory over HTTPS and run `cargo xtask repo-fetch HTTPS_URL PUBLIC_KEY DISK NAME VERSION DEST.npkg` on the host. Curl validates the server certificate and downloads the signed index before any package request. The fetch accepts HTTP 200 with a bounded response, requires a version 2 index, and checks the time window before selecting the package and again before staging. The public key and host clock are trust inputs. An older signed snapshot can still be served until its expiry. The fetch stores no repository history. Installing, updating and resolving already installed dependencies use the existing guest commands. [curl command-line manual](https://curl.se/docs/manpage.html)


Use `cargo xtask repo-client ROOT.der PUBLIC.pem OUTPUT.elf` to build the guest client with one trusted TLS root and an independently trusted Ed25519 public key. Run the client through `run-repo OUTPUT.elf DNS_NAME NAME VERSION DEST.npkg` after configuring the TCP peer. The client reads `/index.nri` and `/NAME-VERSION.npkg` over TLS. It requires a version 2 index, validates its signature and checks the UTC window both before the package request and immediately before the disk commit. The signed byte count and SHA-256 bind the artifact, and the kernel checks its native manifest and executable before publishing the file. The version is explicit. The resulting file can be installed or used as an update with the existing local commands.


Omit `DEST.npkg` to install or update the requested version and its required packages in a single registry transaction. The resolver follows direct and transitive requirements. It reuses installed versions that meet their minimums and chooses the highest signed version for a missing or outdated dependency. It treats the selected root version as exact, rejects downgrades and reports an already installed root without writing. It uses one signed index throughout the operation. Candidate selection is deterministic and does not search older versions when the resulting requirements conflict.

Packages stay in a task-owned kernel buffer until the downloaded set and its final registry dependencies validate. The existing registry remains active until all package sources are written and the new registry is published. A device write failure can leave verified source files on disk for reuse by a later retry. Dependency selection and authenticity checks require a trusted repository client.

## Packages on the writable volume

With `--volume` attached, the binary and package commands use the writable VFS store. It keeps up to 16 registered packages, with data space shared by the volume. The repository client queues at most four changed packages per guest transaction. The legacy four-slot disk continues to share its slots among new sources, retained update sources and other binaries. See the [writable volume package format](VFS-DATA.md#package-state) for rollback and automatic reclamation of retired sources.

After `pkg install`, start the desktop from the boot console with `run desktop` and choose **Apps → Installed Apps**. Packages are shown by their registered manifest names. The launcher starts the selected package without arguments. A graphical package should use the current window surface protocol, for example through the native `nova_user::window` runtime. Console-only packages remain usable via `pkg run NAME [ARGS]`; their launcher window reports completion instead of displaying console output.
