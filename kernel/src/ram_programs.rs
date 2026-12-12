use core::{fmt::Write, mem::MaybeUninit};

use nova_abi::{FrameAllocator, elf::UserElf, ramfs::MAX_FILES, vfs::BootMount};
use nova_hal::Serial;

use crate::paging::{FrameWindow, KernelPageTables, TaskTemplate};

pub struct RamPrograms {
    mount: BootMount<'static>,
    templates: [Option<TaskTemplate<'static>>; MAX_FILES],
}

// The BSP publishes this once after entering the bootstrap root. Later
// tasks borrow the catalog immutably and its code frames stay pinned.
static mut CATALOG: MaybeUninit<RamPrograms> = MaybeUninit::uninit();

impl RamPrograms {
    pub fn load(
        bytes: &'static [u8],
        tables: &KernelPageTables,
        allocator: &mut FrameAllocator<'_>,
        window: &mut FrameWindow,
        serial: &mut Serial,
    ) -> Option<&'static Self> {
        let mount = match BootMount::parse(bytes) {
            Ok(mount) if mount.file(0).is_some_and(|file| file.name == "shell.elf") => mount,
            Ok(_) => {
                writeln!(serial, "RAM filesystem rejected: missing shell entry").unwrap();
                return None;
            }
            Err(reason) => {
                writeln!(serial, "RAM filesystem rejected: {reason}").unwrap();
                return None;
            }
        };
        let mut templates = [const { None }; MAX_FILES];
        for (index, file) in mount.files().enumerate() {
            match UserElf::parse(file.bytes)
                .and_then(|elf| tables.load_user(window, allocator, elf))
            {
                Ok(template) => templates[index] = Some(template),
                Err(reason) => writeln!(serial, "{} rejected: {reason}", file.name).unwrap(),
            }
        }
        let slot = (&raw mut CATALOG).cast::<Self>();
        // SAFETY: This private loader is called once on the BSP before tasks
        // start. The slot is in the mapped kernel image and is never written again.
        Some(unsafe {
            slot.write(Self { mount, templates });
            &*slot
        })
    }

    pub fn shell(&self) -> Option<&TaskTemplate<'static>> {
        self.templates[0].as_ref()
    }

    /// The desktop server, if the catalog carries `desktop.elf`.
    pub fn desktop(&self) -> Option<&TaskTemplate<'static>> {
        self.executable(self.desktop_index()?).ok()
    }

    pub fn desktop_index(&self) -> Option<usize> {
        self.mount
            .files()
            .position(|file| file.name == "desktop.elf")
    }

    /// The desktop session's init, if the catalog carries `session.elf`
    /// (docs/adr/kernel-desktop-session-init.md).
    pub fn session(&self) -> Option<&TaskTemplate<'static>> {
        self.executable(self.session_index()?).ok()
    }

    pub fn session_index(&self) -> Option<usize> {
        self.mount
            .files()
            .position(|file| file.name == "session.elf")
    }

    /// The domain supervisor, if the catalog carries `domains.elf`.
    pub fn domains(&self) -> Option<&TaskTemplate<'static>> {
        self.executable(self.domains_index()?).ok()
    }

    pub fn domains_index(&self) -> Option<usize> {
        self.mount
            .files()
            .position(|file| file.name == "domains.elf")
    }

    /// The resource manager, if the catalog carries `manager.elf` (ADR 0131).
    pub fn manager(&self) -> Option<&TaskTemplate<'static>> {
        self.executable(self.manager_index()?).ok()
    }

    pub fn manager_index(&self) -> Option<usize> {
        self.mount
            .files()
            .position(|file| file.name == "manager.elf")
    }

    pub fn mount(&self) -> &BootMount<'static> {
        &self.mount
    }

    pub fn executable_name(&self, index: usize) -> Option<&'static str> {
        if index == 0 {
            return None;
        }
        self.mount.file(index).map(|file| file.name)
    }

    pub fn executable(&self, index: usize) -> Result<&TaskTemplate<'static>, u64> {
        self.executable_name(index)
            .ok_or(nova_abi::user::TASK_NOT_FOUND)?;
        self.templates[index]
            .as_ref()
            .ok_or(nova_abi::user::TASK_INVALID_EXECUTABLE)
    }
}
