use nova_abi::buffers::{MAX_PAGES, READ, WINDOW_PAGES, WRITE, Window, detail, pages, writable};

#[test]
fn rights_require_read_access() {
    assert_eq!(writable(READ), Some(false));
    assert_eq!(writable(READ | WRITE), Some(true));
    for rights in [0, WRITE, 4, READ | 4, u64::MAX] {
        assert_eq!(writable(rights), None, "{rights:#x}");
    }
}

#[test]
fn buffer_sizes_are_bounded() {
    assert_eq!(pages(0), None);
    assert_eq!(pages(1), Some(1));
    assert_eq!(pages(MAX_PAGES as u64), Some(MAX_PAGES));
    assert_eq!(pages(MAX_PAGES as u64 + 1), None);
    assert_eq!(pages(u64::MAX), None);
    assert_eq!(detail(2, true), 0x302);
    assert_eq!(detail(4, false), 0x104);
}

#[test]
fn window_reserves_first_free_runs() {
    let mut window = Window::new();
    assert!(window.is_empty());
    assert_eq!(window.reserve(4), Some(0));
    assert_eq!(window.reserve(2), Some(4));
    assert_eq!(window.reserve(4), Some(6));
    assert!(window.release(4, 2));
    assert_eq!(window.reserve(1), Some(4));
    assert_eq!(window.reserve(2), Some(10));
    assert_eq!(window.reserve(4), Some(12));
    assert_eq!(window.reserve(1), Some(5));
    // The rest of the window takes one run; then nothing is free.
    assert_eq!(window.reserve(WINDOW_PAGES - 16), Some(16));
    assert_eq!(window.reserve(1), None);
    assert_eq!(window.reserve(0), None);
    assert_eq!(window.reserve(WINDOW_PAGES + 1), None);
}

#[test]
fn window_refuses_runs_it_did_not_reserve() {
    let mut window = Window::new();
    assert_eq!(window.reserve(3), Some(0));
    assert!(!window.release(1, 3));
    assert!(!window.release(0, 0));
    assert!(!window.release(WINDOW_PAGES - 1, 2));
    assert!(!window.release(usize::MAX, 2));
    assert!(window.release(0, 3));
    assert!(window.is_empty());
    assert!(!window.release(0, 3));
    assert_eq!(window.reserve(WINDOW_PAGES), Some(0));
    assert!(window.release(0, WINDOW_PAGES));
}
