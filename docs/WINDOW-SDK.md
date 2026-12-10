# NovaOS Window SDK

The SDK builds a standalone Rust application for `x86_64-unknown-none` with the window runtime from your NovaOS checkout. Use the same checkout to build the guest and the application during the preview. The generated project uses the checkout's pinned Rust toolchain, an absolute path dependency on `nova-user`, and a copy of the reference user linker script.

## Build the counter example

Run these commands from the NovaOS checkout. The temporary project is a separate Cargo workspace.

```sh
sdk_work=$(mktemp -d)
sdk_project="$sdk_work/window-counter"
cargo xtask sdk-init "$sdk_project"
(
    cd "$sdk_project"
    cargo build --release --locked --offline --target-dir target
)
cargo xtask package sdk-window 1.0.0 \
    "$sdk_project/target/x86_64-unknown-none/release/sdk-window" \
    "$sdk_work/sdk-window.npkg"
cargo xtask package-info "$sdk_work/sdk-window.npkg"
```

`sdk-init` creates a new directory and a lockfile. Keep the checkout at the path recorded in the generated manifest, or update that path if you move it. The example's only application dependency is `nova-user`. Bring up the pinned compiler and target from the NovaOS checkout before building offline.

## Install in NovaOS and launch from Apps

```sh
cargo xtask vfs-create "$sdk_work/data.img"
cargo xtask binary-put "$sdk_work/data.img" sdk-window.npkg "$sdk_work/sdk-window.npkg"
cargo xtask console --display --volume "$sdk_work/data.img"
```

1. At `nova>`, enter `run shell`.
2. At `nova$`, enter `pkg install sdk-window.npkg` and then `exit`.
3. At `nova>`, enter `run desktop`.
4. Choose **Apps → Installed Apps → sdk-window**. Press Space or click **Add** to change the counter.

To launch from the keyboard, press **F10**, **End** and **Enter**, then select `sdk-window` with the arrow keys and press **Enter**. [Keyboard Apps launcher](adr/gui-keyboard-apps.md)

**Alt+Tab** and **Alt+Shift+Tab** switch among open windows in taskbar order and restore minimized windows. **Alt+F4** closes the focused window. [Keyboard window shortcuts](adr/gui-window-shortcuts.md)

**Alt+Space** opens the active window's actions. Right-click a taskbar button to open the same menu for that window, including **Restore** and **Close** when it is minimized. [Window actions menu](adr/gui-window-menu.md)

Use `cargo xtask test-desktop-sdk "$sdk_work/sdk-window.npkg"` to verify that exact package with QEMU. Omit the package path to generate and build a fresh external copy. The example is staged locally. Use the signed repository workflow to publish packages with authenticated provenance. [Native packages](specifications/PACKAGES.md)

## Build your own window

Use `nova_user::entry!` with a function taking `process::Args<'_>`. Implement `window::Application` and pass it to `window::run`. The runtime receives the window grant, calls `resize` with the initial drawable extent, passes input to `event`, and presents pixels from `paint`. An event handler returns true when the surface needs repainting. `SurfaceCanvas` draws clipped rectangles and ASCII text. Use the supplied extent to lay out controls and keep state on the preview's one-page stack or allocate it explicitly on the user heap.

Override `Application::window_options` to set a window title and suggest a starting drawable size. Use `WindowTitle::new("My window")` for at most 20 printable ASCII bytes and `Extent::new(width, height)` for the preferred size in logical pixels. Desktop applies the options once when it receives the first valid command frame. Continue to use every extent received by `resize` when laying out the window. The taskbar identifies an installed application by its registered package name. [Window options decision](adr/gui-window-options.md)

Paint the entire picture on each call to `paint`. The runtime can prepare one private back frame while the shared frame awaits acknowledgement. It replaces an unpublished picture with the latest state when more input arrives. The back frame needs one 15,360-byte allocation, made on the first paint that needs to wait. If the allocation fails, the runtime still processes input and paints when it can publish. [Back-buffer decision](adr/gui-surface-back-buffer.md)

Use `window::run_with_close(&mut app, App::close)` if the application needs to finish work before its window closes. The callback receives the application state. When it returns, the runtime exits with status 0 and Desktop collects the window. While a request is pending, a second click on **X** forces the window to close. The callback applies to a window close request. Quitting the desktop with Escape or losing the session still retires its clients. [Window close decision](adr/gui-window-close.md)

Native package ABI 1 identifies the executable contract. The window surface has its own protocol version, currently 6. Host package inspection rejects unsupported package ABI identifiers. Guest installation reports `Invalid executable.` for an incompatible package. If the surface protocol itself differs, `window::open` returns `OpenError::Protocol` and `window::run` exits with status 4. Treat the Rust source API as a preview and use matching guest and SDK revisions. [ABI specification](specifications/ABI.md)
