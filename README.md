# NovaOS

NovaOS is an independent x86_64 server operating system written in Rust. Its purpose is hosting: each tenant will run in its own resource domain with guaranteed or limited CPU time, memory, disk space and disk I/O, isolated from other tenants ([Vision](docs/VISION.md), [roadmap](docs/ROADMAP-TENANT-ISOLATION.md)). Resource domains exist since Milestone 094, account for memory since Milestone 095, enforce memory guarantees and limits since Milestone 096 and bound task slots, domains, buffers and grants per domain since Milestone 097, keep up to 1024 domains in memory charged to their parents since Milestone 099, keep each task's 256 capability slots in memory charged to its domain since Milestone 100, keep up to 512 shared-buffer records in memory charged to their creators since Milestone 101, recycle every usable frame without a fixed pool since Milestone 102, keep up to 1020 supervised tasks' records in memory charged to their domains since Milestone 103, let tenants create mailboxes charged to their domains since Milestone 104, run 64 tenants with guarantees at once since Milestone 105, bound each task's heap only by its domain's frames since Milestone 106, and its zero-filled image memory too since Milestone 107. Since Milestone 108 it starts up to 256 logical CPUs in x2APIC mode and reports their NUMA topology, since Milestone 109 it keeps runnable tasks on per-CPU run queues, since Milestone 110 its APs serve blocking IPC between the tasks they run, since Milestone 111 any CPU may reach the ordinary task runtime under a kernel lock, since Milestone 112 idle APs run tenant tasks' user time, since Milestone 113 those APs serve the tasks' mailbox calls and yields, since Milestone 114 tenant tasks wait on mailboxes without taking CPU time, since Milestone 115 the BSP idles beside lent tasks instead of calling them back, since Milestone 116 it halts while idle until an AP or the PIT wakes it, and since Milestone 117 APs serve lent tasks' heap growth and shrinking, since Milestone 118 ordinary tasks wait in their APs' run queues instead of the BSP's, since Milestone 119 APs also serve their mailbox and domain object calls, with a lazy object-page shootdown, since Milestone 120 a domain supervisor's children exit and are retired on their APs, since Milestone 121 the kernel measures each task's and domain's CPU time with a TSC calibrated against the PIT, and since Milestone 122 domains have CPU guarantees and limits per 100 ms period, with limits enforced by throttling, since Milestone 123 guaranteed CPU time is served first, since Milestone 124 spare CPU time is shared by weight, since Milestone 125 a tenant can hold exclusive whole cores that no other tenant's task runs on, since Milestone 126 a volume format version 2 sized for 64 TiB records an owning domain in every file, since Milestone 127 the kernel mounts it at `/data` over 64-bit sector addresses, with version-1 volumes migrated by `cargo xtask vfs-migrate`, and since Milestone 128 each tenant's tasks see only the directory their domain is bound to, with every record they create owned by the tenant, since Milestone 129 each tenant has disk space guarantees and block and record limits enforced by the volume, since Milestone 130 disk I/O guarantees and limits per 100 ms period in requests and sectors, and since Milestone 131 a resource manager keeps tenants in a configuration on the volume, recreates them at each start with their workloads from the package store, and creates, changes, destroys and reports them. `cargo xtask test-domains`, `cargo xtask test-tenants`, `cargo xtask test-cpu-isolation` and `cargo xtask test-manager` exercise them. It boots through UEFI and switches to kernel-owned page tables and a kernel stack. A separate user ELF supplies two demonstration clients and their increment and doubling services. The four tasks have separate address spaces. Each pair uses capability-checked mailboxes, and its client can block until a reply arrives or the mailbox closes. Boot state and CPU exceptions are reported over COM1.

## Server preview

Run `cargo xtask test-server` for the automated two-boot, 64-tenant
manager test on disposable storage. For an interactive session, choose
a new image name and create the volume once. The manager persists changes
on the selected disk. Keep the volume for later sessions.

```sh
cargo xtask vfs-create target/hosting.v2 --v2 --size 16777216
cargo xtask server --volume target/hosting.v2
```

Enter `run manager` at `nova>`, then `list` and `quit`. Use `halt` at the
boot prompt and Ctrl-A then X to close QEMU. A new volume starts empty.
`cargo xtask server-image` builds target/genesis/server.img separately
from the ordinary prototype release. The image manifest uses OpenSSL
for SHA-256. See [testing](docs/TESTING.md#m140144-local-acceptance).

## Build and run

From the workspace root, use a rustup-managed Cargo installation. The repository selects Rust 1.100.1, rustfmt, Clippy and the x86_64-unknown-none target. Building the kernel requires only this toolchain. Packaging requires GNU mtools. Running requires qemu-system-x86_64 and a matching non-Secure-Boot EDK II code/variables pair. Homebrew QEMU on Apple Silicon includes this pair. On Ubuntu 24.04 the host packages are qemu-system-x86, ovmf and mtools.

| Command | Result |
| --- | --- |
| `cargo xtask build` | Kernel, demo, hello, shell and example app ELFs under `target/x86_64-unknown-none/release/` |
| `cargo xtask image` | Bootable 16 MiB FAT disk at `target/genesis/novaos.img` containing `kernel.elf` and `user.elf` |
| `cargo xtask run` | Build and boot the ordinary image, with COM1 on the terminal. Press Ctrl-A then X to quit QEMU. |
| `cargo xtask run --display` | Open the QEMU display on supported hosts and show the NovaOS start screen. Keep COM1 in the terminal. |
| `cargo xtask console [--display] [--net or --net-host] [--disk PATH] [--volume PATH or --volume-ata PATH] [APP ...]` | Boot to `nova>`. Enter `run shell` to run programs. Mount the same writable volume over Virtio-blk or ATA. |
| `cargo xtask desktop [--net or --net-host] [--disk PATH] [--volume PATH or --volume-ata PATH] [APP ...]` | Boot the console image in a QEMU window straight into the desktop. Apps > Exit to Console returns to `nova>`. [Desktop boot](docs/adr/gui-desktop-boot.md) |
| `cargo xtask console-image [APP ...]` | Package the console image at `target/genesis/serial-console.img` without booting it. |
| `cargo xtask check` | Formatting and host/target Clippy checks |
| `cargo xtask test` | Host unit and integration tests plus 73 headless UEFI scenarios |
| `cargo xtask release` | Checked production boot and deterministic ZIP with SHA-256 manifests. Uses Python 3. |

For a custom firmware location, set both `OVMF_CODE` and `OVMF_VARS`. The runner copies the variable store before boot and uses a snapshot overlay for the boot disk. Once the Rust toolchain and locked dependencies are available, builds and the local test fixtures work offline. The UEFI loader and its license ship under `boot/vendor/limine`.

Use `cargo xtask sdk-init DIR` to create a standalone Rust window project. Build it into a native package and open it from Apps with the [Window SDK guide](docs/WINDOW-SDK.md).

Run `cargo xtask console --display` to type in the QEMU window. At `nova>`, try `version` or `run shell`. The window keyboard uses a US ASCII layout. Page Up and Page Down browse up to 64 earlier lines. End or typing returns to the live prompt. `run desktop` opens a user-space desktop with a mouse cursor and two windows to drag and focus. Each window shows a client program that draws into a shared buffer: a test client in the first and a notes editor with two lines in the second. While its window has focus, the client receives the keys typed and the clicks and drags on its surface, and draws a bar along its bottom edge. Dragging across the first window's surface draws a line. Drag a window's lower-right grip to resize it. In the notes window, point at either text row to highlight it. Click a row or use the arrow keys to place the text caret. Home and End jump to the row edges. Backspace erases to the left and Delete erases to the right. Escape returns to the console. If the desktop server faults, the console restarts it up to twice before returning to the prompt. In the shell, `run-desktop desktop.elf` opens the same desktop without clients. Boot-console and application output appear in the window and on COM1. `cargo xtask console` also works from a terminal over COM1. [Console architecture](docs/adr/0047-window-console.md)

Run `cargo xtask console --net` and enter `net` at `nova>` to inspect the emulated Virtio network adapter. The command shows its PCI address, MAC address and link state. QEMU attaches the adapter to an isolated user-mode network. Enter `net probe` to send two Ethernet ARP requests from NovaOS and verify the replies from QEMU’s virtual gateway at `10.0.2.2`. This diagnostic uses QEMU’s default guest address, `10.0.2.15`. It exercises both Virtio queues. Enter `net ipv4` to obtain an IPv4 address from DHCP and then send an ICMP echo to the DHCP server on the local subnet. The boot console remembers the DHCP configuration until reboot. Enter `net config` to view the address and any gateway or DNS server supplied by DHCP. When DNS is available, use `net lookup <name>` to resolve an IPv4 address.

To exchange a UDP datagram with a process on the host, start a loopback echo listener in a separate terminal.

```sh
python3 - <<'PYTHON'
import socket
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
    sock.bind(("127.0.0.1", 9900))
    while True:
        payload, address = sock.recvfrom(256)
        sock.sendto(payload, address)
PYTHON
```

Build the example and boot with QEMU host networking enabled.

```sh
cargo xtask build
cp target/x86_64-unknown-none/release/nova-udp target/udp.elf
cargo xtask console --net-host target/udp.elf
```

At `nova>`, enter `net ipv4`, `net peer 10.0.2.2:9900` and `run shell`. At `nova$`, enter `run-net udp.elf hello`. It prints `UDP reply: hello`. `run-net` grants the named child access to the selected UDP endpoint for its lifetime. `net peer <name>:<port>` resolves a DNS name once and uses the resulting address until you change the peer. Traffic outside the guest subnet uses the gateway supplied by DHCP. Each call checks the DHCP binding again. QEMU's `--net` mode remains isolated, while `--net-host` enables the user-network backend's host access.

For a TCP exchange, build the example and start the console with the application included.

```sh
cargo xtask build
cp target/x86_64-unknown-none/release/nova-tcp target/tcp.elf
cargo xtask console --net-host target/tcp.elf
```

Point `net peer <host>:<port>` at a TCP service after running `net ipv4`. Then enter `run shell` and run `run-tcp tcp.elf hello`. Use a service that accepts the request up to EOF, sends its reply and closes its write direction. The client sends at most 512 bytes, subject to the peer's segment size and initial window, then reads at most 512 reply bytes across multiple segments. The QEMU test uses a host-loopback TCP service with this behavior. [TCP design](docs/adr/0062-tcp-client.md)

The streaming example uses the same TCP grant and keeps one connection open across calls. After `cargo xtask build`, copy `target/x86_64-unknown-none/release/nova-tcp-stream` to `target/stream.elf` and boot with `cargo xtask console --net-host target/stream.elf`. Set the peer as above, then run `run-tcp stream.elf 4096`. A compatible test server reads the generated request through EOF, writes its response and closes its write direction. The program prints byte counts and a checksum of the response. Applications use `nova_user::net::TcpStream` to connect, read, write and close. [Stream design](docs/adr/0063-tcp-streams.md)

The HTTPS example uses TLS 1.3 and one explicitly trusted P-256 CA certificate in DER format. Build it with `cargo xtask https-client root.der target/https.elf` and boot with `cargo xtask console --net-host target/https.elf`. At `nova>`, run `net ipv4`, select the HTTPS endpoint with `net peer <host>:<port>` and enter `run shell`. Run `run-tcp https.elf <certificate-dns-name> </path>` in the shell. The DNS name must match the server certificate even if the TCP peer was selected by numeric address. A successful GET prints the body length and SHA-256. The server must return HTTP 200 with an explicit Content-Length. [HTTPS design](docs/adr/0064-verified-https.md)

At `nova>`, enter `run shell`. At `nova$`, enter `ls`, `run hello.elf` or `exit`. Use `run-disk <name> [args]` to start a saved binary from the attached data disk. To supply an independently built application, run `cargo xtask console /path/to/myapp.elf` and then enter `run myapp.elf` in the shell. The runner packs the file into the read-only RAM filesystem without linking it into the kernel. The image accepts two extra ELFs with distinct names of at most 24 ASCII letters, digits, dots, underscores or hyphens, starting with a letter or digit. Run a program with arguments by entering a command such as `run myapp.elf alpha beta`. The shell accepts up to eight space-separated arguments within its 64-character command line. Applications use the [NovaOS ELF layout and register ABI](docs/specifications/ABI.md).

The `nova_user::heap::HeapAllocator` type implements Rust’s `GlobalAlloc` for NovaOS programs. Register it with `#[global_allocator]` to use `Box` and `Vec`. To run the included example after `cargo xtask build`, copy `target/x86_64-unknown-none/release/nova-heap` to `target/heap.elf`, run `cargo xtask console target/heap.elf`, enter `run shell` and then `run heap.elf`.

Rust applications can register `nova_user::entry!(main)`, accept `nova_user::process::Args` and use `nova_user::console` for output. After `cargo xtask build`, copy `target/x86_64-unknown-none/release/nova-echo` to `target/echo.elf` and boot with `cargo xtask console target/echo.elf`. In the shell, `run echo.elf alpha beta` prints `alpha beta`.

Run `cargo xtask console --disk target/nova-data.img` to use a persistent note. The runner creates the image if it is missing. Enter `run shell`, then `save Hello from NovaOS`. Quit QEMU with Ctrl-A then X, run the same launcher again, and enter `run shell` followed by `load`. The shell accepts one note of up to 59 printable ASCII characters. Each new save replaces the current note. See the [data disk format](docs/specifications/STORAGE.md).

The same data disk also stores up to 16 named text files, with up to 4096 bytes per file and 6144 bytes shared across file contents, names and entry lengths. In the shell, use `write plans.txt Hello from NovaOS`, `append plans.txt This is a second line`, `files`, `cat plans.txt` and `rm plans.txt`. Writing to an existing name replaces its contents. Each append adds a line and the directory's packed capacity is shared by all files. File names use the same ASCII rules as the RAM filesystem. The files and the note have separate records and persist when the same disk is attached again. Existing data disks are readable and migrate on the first successful file update.

The included Rust cat application reads saved files in 256-byte chunks through the user API. After `cargo xtask build`, copy `target/x86_64-unknown-none/release/nova-cat` to `target/cat.elf` and boot with `cargo xtask console --disk target/nova-data.img target/cat.elf`. In the shell, run `run cat.elf plans.txt` to read a previously saved file.

The Rust write example can create or replace named files when launched with write access. After `cargo xtask build`, copy `target/x86_64-unknown-none/release/nova-write` to `target/write.elf` and include that file in `cargo xtask console --disk target/nova-data.img target/write.elf`. In the shell, enter `run-write write.elf plans.txt next step`. This launch grants the application write access to the saved-file directory until it exits.

The Rust directory example shows saved names and their sizes in bytes. After `cargo xtask build`, copy `target/x86_64-unknown-none/release/nova-ls` to `target/ls.elf` and boot with `cargo xtask console --disk target/nova-data.img target/ls.elf`. In the shell, enter `run ls.elf`.

The Rust file-management example supports `run-write fs.elf rename old.txt new.txt`, `run-write fs.elf remove old.txt` and `run-write fs.elf patch plans.txt 6 Nova`. The patch offset is a zero-based byte position and the replacement is one word. After `cargo xtask build`, copy `target/x86_64-unknown-none/release/nova-fs` to `target/fs.elf` and include it in the console launch with a data disk attached. Renaming to a name already in use returns an error.

For hierarchical storage, create a new image with `cargo xtask vfs-create target/volume.img` or run `cargo xtask vfs-import OLD.img target/volume.img` with the source offline. Include the built file utility in `cargo xtask console --volume target/volume.img target/fs.elf`. After `run shell`, enter `run-write fs.elf vfs-mkdir /data/docs`, then `run-write fs.elf vfs-cp /boot/fs.elf /data/docs/fs.elf`. Use `run fs.elf vfs-ls /data/docs` to list the directory. The same tool supports `vfs-size`, `vfs-mv`, `vfs-rm` and `vfs-cmp`. See the [volume specification](docs/specifications/VFS-DATA.md).

Append `--gpt` to `vfs-create` or `vfs-import` to put the volume in a GPT partition. The same `--volume` and `--volume-ata` options detect raw and GPT layouts.

Start with the [architecture](docs/ARCHITECTURE.md), [testing guide](docs/TESTING.md), [Genesis acceptance record](docs/milestones/001-genesis.md) and [first prototype acceptance guide](docs/milestones/016-prototype.md). NovaOS source is licensed under [Apache 2.0](LICENSE). The bundled loader has its [own license](boot/vendor/limine/LICENSE).

### Local packages

Build and inspect a native package on the host, then include it in a console boot.

```sh
cargo xtask build
cargo xtask package echo 1.0.0 target/x86_64-unknown-none/release/nova-echo target/echo.npkg
cargo xtask package-info target/echo.npkg
cargo xtask console --display target/echo.npkg
```

In the guest, enter `run shell` and then `run echo.elf alpha beta`. The console runner places the validated executable in the boot filesystem. To run the package directly from disk, use `cargo xtask binary-put target/nova-data.img echo.npkg target/echo.npkg` and boot with `cargo xtask console --display --disk target/nova-data.img`. Enter `run shell`, then `run-disk echo.npkg alpha beta`. The same command accepts raw NovaOS `.elf` files saved by `binary-put`. To register the staged package in NovaOS, enter `pkg install echo.npkg` in the shell. Use `pkg list` to see its version, `pkg run echo alpha beta` to launch by package name and `pkg remove echo` to unregister it. The registry survives reboot. Removal leaves the imported `.npkg` available for reuse or replacement. See the [native package format](docs/specifications/PACKAGES.md) and [package management plan](docs/ROADMAP.md#package-management-plan).

To update an installed package, use `binary-put` to stage the newer `.npkg` under a different filename, then run `pkg update <file>.npkg` in the guest. The manifest name must match the installed package and its version must be newer. The update needs a second binary slot while the previous version is retained.

Add `--requires base=1.1.0` to the package build command to declare a minimum installed version. Dependency-bearing packages are staged with `binary-put`. Install or update their dependencies first, then install the application in the guest.

### Signed package repository

With OpenSSL 3 or later, create a signing key and publish a local package directory.

```sh
openssl genpkey -algorithm ED25519 -out repo-key.pem
openssl pkey -in repo-key.pem -pubout -out repo-public.pem
cargo xtask repo-build target/nova-repo repo-key.pem target/echo.npkg
cargo xtask repo-stage target/nova-repo repo-public.pem target/nova-data.img echo 1.0.0 echo.npkg
```

The last command verifies the index and package before writing to the offline data disk. Use a trusted public key obtained separately. Boot with the disk attached and run `pkg install echo.npkg` in the user shell.

For an HTTPS repository, sign a time-limited index and publish the resulting directory on an HTTPS server. Keep the signing key outside the published directory. Run the fetch command on the host with QEMU stopped. It uses curl and checks the signed time window against the host clock.

```sh
now=$(date +%s)
cargo xtask repo-build target/nova-web repo-key.pem --validity "$now" "$((now + 86400))" target/echo.npkg
# Publish the contents of target/nova-web at your repository URL.
cargo xtask repo-fetch https://packages.example.org/nova repo-public.pem target/nova-data.img echo 1.0.0 echo.npkg
cargo xtask console --display --disk target/nova-data.img
```

Run `run shell` and then `pkg install echo.npkg` in NovaOS. Publish a newly signed index before the existing one expires. See the [repository specification](docs/specifications/PACKAGES.md#signed-repositories).


NovaOS can also fetch and verify packages directly. Serve the repository files at the HTTPS server root. Build the client with the server's trusted P-256 CA and the independently trusted Ed25519 repository public key, then boot with networking and a writable data disk.

```sh
cargo xtask repo-client root.der repo-public.pem target/repo.elf
cargo xtask console --net-host --disk target/nova-data.img target/repo.elf
```

At `nova>`, run `net ipv4`, select the HTTPS endpoint with `net peer <host>:<port>` and enter `run shell`. For a server certificate covering `packages.nova.test`, run these commands in the shell.

```text
run-repo repo.elf packages.nova.test echo 1.0.0
pkg run echo hello
```

The repository client takes an explicit version of the requested package. It keeps installed dependencies that meet their minimum versions, downloads missing or outdated dependencies, and installs the resulting set together. Add an output filename such as `echo.npkg` to download and stage just the requested package for a later `pkg install`. Grant `run-repo` access only to a trusted build. [Guest dependency resolution](docs/adr/0066-repository-dependencies.md)
