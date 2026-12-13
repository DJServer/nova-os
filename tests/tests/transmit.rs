// Exercise the HAL synchronization code without port I/O on the host.
#[path = "../../hal/src/transmit.rs"]
mod transmit;
use transmit::Transmitter;

#[test]
fn timeout_cannot_emit_or_unlock_another_writer() {
    let lock = Transmitter::new();
    std::thread::scope(|s| {
        let (entered, wait) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let owner = s.spawn(|| {
            lock.try_with(10, move || {
                entered.send(()).unwrap();
                released.recv().unwrap();
            })
        });
        wait.recv().unwrap();
        for n in [0, 1, 16, 1024] {
            assert_eq!(lock.try_with(n, || panic!("not the owner")), None::<()>);
        }
        release.send(()).unwrap();
        assert_eq!(owner.join().unwrap(), Some(()));
        assert_eq!(lock.try_with(1, || 42), Some(42));
    });
}

#[test]
fn four_writers_complete_whole_lines() {
    let lock = Transmitter::new();
    let output = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for writer in 0..4u8 {
            let lock = &lock;
            let output = &output;
            s.spawn(move || {
                for _ in 0..128 {
                    lock.try_with(1 << 24, || {
                        for _ in 0..16 {
                            output.lock().unwrap().push(writer);
                            std::thread::yield_now();
                        }
                    })
                    .unwrap();
                }
            });
        }
    });
    let out = output.into_inner().unwrap();
    for writer in 0..4u8 {
        assert_eq!(
            out.as_chunks::<16>()
                .0
                .iter()
                .filter(|chunk| **chunk == [writer; 16])
                .count(),
            128
        );
    }
}

#[test]
fn panic_diagnostics_are_bounded() {
    let mut text = String::new();
    let payload = "x".repeat(2048);
    assert!(transmit::diagnostic(&mut text, format_args!("PANIC: {payload}")).is_err());
    assert_eq!(text.len(), 512);
    assert!(text.starts_with("PANIC: "));
}
