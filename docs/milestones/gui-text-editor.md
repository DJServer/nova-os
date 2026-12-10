# Desktop acceptance — Text editor in Files

[Text editor decision](../adr/gui-text-editor.md)

| Criterion | Verification |
| --- | --- |
| Edit a file with the keyboard and pointer. | Host tests cover loading and normalization, insertion within the capacity, joining lines, goal columns, scrolling, paging and caret placement. The QEMU guest types two lines into a new file and checks the text, the caret and the footer. |
| Save safely and keep the result. | The guest saves, closes to the preview and reads both lines there. After a reboot the harness reads `hello\nworld` from the volume and finds no `new.txt.saving`. |
| Protect unsaved text. | The guest presses Close with unsaved changes and checks the guard message before saving. |
| Keep the package store protected. | The probe Files client reports that writes and removal in the system subtree and cross-directory rename are denied, while ordinary absent paths are not found. |

## Reproduce

- `cargo test --locked -p nova-tests --test text_editor --test file_browser`
- `cargo xtask test-files` runs the editor phase. Captures start with `desktop-editor-typed.ppm`.
- `cargo xtask test` covers the kernel change.

## Observed results

2026-12-11, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM at 1280×800.

- All 300 host tests passed, including 6 new editor tests. `cargo xtask check` passed with Clippy.
- `cargo xtask test-files` typed `hello`, Enter and `world` into the new empty file. The capture showed both lines, the caret at the start of line 2 and `Ln 2, Col 1  Modified`. Close showed the unsaved guard, Save reported `Saved`, and the preview showed both lines. After a reboot the volume held `hello\nworld` and no `new.txt.saving`. The probe Files client reported the package store and cross-directory denials. The first run failed only because the guard message was wider than the 240-pixel window footer; it was shortened.
- The full `cargo xtask test` passed in 14 min 39 s, including the desktop, Files, SDK and tenant guests. `cargo xtask image` rebuilt `target/genesis/novaos.img`.
