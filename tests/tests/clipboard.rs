use core::sync::atomic::AtomicU32;
use nova_abi::{
    clipboard::{CAPACITY, Served, Store},
    surface::{CLIP_CHUNK_BYTES, ClipStatus, Surface, WORDS},
};

fn words() -> Vec<AtomicU32> {
    (0..WORDS).map(|_| AtomicU32::new(0)).collect()
}

/// A client's copy through the mailbox, served after each chunk.
fn copy(
    store: &mut Store,
    surface: &Surface<'_>,
    seen: &mut u32,
    sequence: &mut u32,
    text: &[u8],
) -> Vec<Option<Served>> {
    let mut served = Vec::new();
    let mut offset = 0;
    loop {
        let chunk = &text[offset..(offset + CLIP_CHUNK_BYTES).min(text.len())];
        let last = offset + chunk.len() == text.len();
        *sequence += 1;
        surface.clip_put(*sequence, chunk, offset == 0, last);
        served.push(store.serve(surface, 0, true, seen));
        assert_eq!(
            surface.clip_reply(*sequence).unwrap().status,
            ClipStatus::Done
        );
        if last {
            return served;
        }
        offset += chunk.len();
    }
}

fn paste(store: &mut Store, surface: &Surface<'_>, seen: &mut u32, sequence: &mut u32) -> Vec<u8> {
    let mut text = Vec::new();
    loop {
        *sequence += 1;
        surface.clip_get(*sequence, text.len());
        store.serve(surface, 0, true, seen);
        let reply = surface.clip_reply(*sequence).unwrap();
        assert_eq!(reply.status, ClipStatus::Done);
        let mut chunk = vec![0; reply.length];
        surface.clip_data(&mut chunk);
        text.extend_from_slice(&chunk);
        if reply.last {
            return text;
        }
    }
}

#[test]
fn a_copy_in_chunks_becomes_the_clipboard_that_a_paste_reads_back() {
    let words = words();
    let surface = Surface::new(&words).unwrap();
    let mut store = Store::new();
    let (mut seen, mut sequence) = (0, 0);
    assert_eq!(store.serve(&surface, 0, true, &mut seen), None);
    let text: Vec<u8> = (0..2000).map(|index| b'a' + (index % 26) as u8).collect();
    let served = copy(&mut store, &surface, &mut seen, &mut sequence, &text);
    assert_eq!(served.len(), 3);
    assert_eq!(served[0], Some(Served::Chunk));
    assert_eq!(served[2], Some(Served::Copied(2000)));
    assert_eq!(store.text(), &text[..]);
    // A request word the server has seen is not served again.
    assert_eq!(store.serve(&surface, 0, true, &mut seen), None);
    assert_eq!(paste(&mut store, &surface, &mut seen, &mut sequence), text);
    // An empty clipboard pastes as one empty last chunk.
    copy(&mut store, &surface, &mut seen, &mut sequence, b"");
    assert_eq!(paste(&mut store, &surface, &mut seen, &mut sequence), b"");
}

#[test]
fn only_the_focused_window_copies_or_pastes() {
    let words = words();
    let surface = Surface::new(&words).unwrap();
    let mut store = Store::new();
    let mut seen = 0;
    surface.clip_put(1, b"secret", true, true);
    store.serve(&surface, 0, true, &mut seen);
    let other = self::words();
    let other = Surface::new(&other).unwrap();
    let mut other_seen = 0;
    other.clip_get(1, 0);
    assert_eq!(
        store.serve(&other, 1, false, &mut other_seen),
        Some(Served::Chunk)
    );
    let reply = other.clip_reply(1).unwrap();
    assert_eq!((reply.status, reply.length), (ClipStatus::Denied, 0));
    other.clip_put(2, b"overwrite", true, true);
    store.serve(&other, 1, false, &mut other_seen);
    assert_eq!(other.clip_reply(2).unwrap().status, ClipStatus::Denied);
    assert_eq!(store.text(), b"secret");
}

#[test]
fn a_failed_or_foreign_copy_leaves_the_clipboard_intact() {
    let words = words();
    let surface = Surface::new(&words).unwrap();
    let mut store = Store::new();
    let (mut seen, mut sequence) = (0, 0);
    copy(&mut store, &surface, &mut seen, &mut sequence, b"kept");
    // A continuation without a first chunk is refused.
    surface.clip_put(100, b"x", false, true);
    store.serve(&surface, 0, true, &mut seen);
    assert_eq!(surface.clip_reply(100).unwrap().status, ClipStatus::Invalid);
    // Another window cannot continue this window's copy.
    surface.clip_put(101, b"part", true, false);
    store.serve(&surface, 0, true, &mut seen);
    let other = self::words();
    let other = Surface::new(&other).unwrap();
    let mut other_seen = 0;
    other.clip_put(1, b"tail", false, true);
    store.serve(&other, 1, true, &mut other_seen);
    assert_eq!(other.clip_reply(1).unwrap().status, ClipStatus::Invalid);
    // Text beyond the capacity fails the copy.
    let chunk = [b'z'; CLIP_CHUNK_BYTES];
    let mut status = ClipStatus::Done;
    for index in 0..=CAPACITY / CLIP_CHUNK_BYTES {
        surface.clip_put(200 + index as u32, &chunk, index == 0, false);
        store.serve(&surface, 0, true, &mut seen);
        status = surface.clip_reply(200 + index as u32).unwrap().status;
    }
    assert_eq!(status, ClipStatus::Full);
    assert_eq!(store.text(), b"kept");
    // A paste past the end is refused.
    surface.clip_get(300, 5);
    store.serve(&surface, 0, true, &mut seen);
    assert_eq!(surface.clip_reply(300).unwrap().status, ClipStatus::Invalid);
}
