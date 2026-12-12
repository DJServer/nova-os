use nova_abi::{
    desktop::{self, App, Desktop, Target},
    file_browser::{ACTIONS, Layout, ROW_HEIGHT, Selection},
    pointer::{LEFT, Packet},
    surface::Extent,
    vfs::AbsolutePath,
};

#[test]
fn file_toolbar_wraps_without_overlapping_entries() {
    for width in [30, 100, 238] {
        let layout = Layout::new(Extent::new(width, 180).unwrap());
        for action in ACTIONS {
            let rect = layout.button(action);
            assert!(rect.x + rect.width <= width);
            assert!(rect.y + rect.height <= layout.list.y);
            assert_eq!(layout.row_at(rect.x, rect.y), None);
        }
        assert_eq!(layout.row_at(layout.list.x, layout.list.y), Some(0));
        assert_eq!(
            layout.row_at(layout.list.x, layout.list.y + ROW_HEIGHT),
            Some(1)
        );
        assert_eq!(
            layout.row_at(layout.list.x, layout.list.y + layout.rows() * ROW_HEIGHT),
            None
        );
        assert!(layout.save.intersect(layout.cancel).is_empty());
    }
}

#[test]
fn selection_remains_visible_when_the_viewport_shrinks() {
    let mut selection = Selection::default();
    selection.choose(12, 15, 4);
    assert_eq!(selection.first, 9);
    assert_eq!(selection.visible_index(3, 15), Some(12));
    selection.reveal(15, 2);
    assert_eq!(selection.first, 11);
    selection.choose(1, 15, 2);
    assert_eq!(selection.first, 1);
    selection.choose(0, 0, 2);
    assert_eq!(selection.index, None);
    assert_eq!(selection.visible_index(0, 0), None);
}

#[test]
fn an_entry_name_forms_one_validated_path_component() {
    let root = AbsolutePath::default().child("data").unwrap();
    assert_eq!(root.child("new.txt").unwrap().text(), "/data/new.txt");
    for name in ["", ".", "..", "/data/other", "folder/file", "space here"] {
        assert!(root.child(name).is_none(), "{name:?}");
    }
    assert_eq!(root.text(), "/data");
}

#[test]
fn four_apps_and_capacity_message_fit_the_smallest_launcher() {
    let mut desktop = Desktop::new(desktop::geometry(80, 68, 1)).unwrap();
    desktop.enable_notes();
    desktop.enable_terminal();
    desktop.enable_files();
    let aim = |desk: &mut Desktop, target: nova_abi::desktop::Rect| {
        let (x, y) = desk.cursor();
        desk.pointer(Packet {
            dx: (target.x + target.width / 2) as i16 - x as i16,
            dy: (target.y + target.height / 2) as i16 - y as i16,
            buttons: 0,
            wheel: 0,
        });
        desk.pointer(Packet {
            dx: 0,
            dy: 0,
            buttons: LEFT,
            wheel: 0,
        });
        desk.pointer(Packet {
            dx: 0,
            dy: 0,
            buttons: 0,
            wheel: 0,
        });
    };
    let launcher = desktop.launcher_button();
    // Fill every window so the launcher shows its capacity message.
    while desktop.order().count() < nova_abi::desktop::WINDOWS {
        aim(&mut desktop, launcher);
        let files = desktop.launcher_item(App::Files);
        aim(&mut desktop, files);
    }
    aim(&mut desktop, launcher);
    let files = desktop.launcher_item(App::Files);
    let demo = desktop.launcher_item(App::Demo);
    assert!(demo.y + demo.height <= files.y);
    assert_eq!(desktop.hit(files.x, files.y), Target::Launch(App::Files));
    assert!(files.y + 2 * files.height <= desktop.taskbar().y);
}
