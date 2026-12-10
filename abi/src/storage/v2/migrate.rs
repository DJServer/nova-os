//! Migration of a version-1 data volume into version 2 (ADR 0126).

use super::{Error, Kind, SYSTEM_OWNER, Store, Volume};
use crate::ramfs::MAX_NAME;
use crate::storage::{block::BlockDevice, data};

/// The deepest version-1 path: names of one byte and a separator each
/// within the VFS path budget.
const MAX_DEPTH: usize = crate::vfs::MAX_PATH / 2;
/// Bytes copied per write.
const PIECE: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MigrateError {
    Source(data::Error),
    Target(Error),
}

/// Copy every directory and file of `from` below the root of `to`, owned by
/// the system, depth first. Return the number of nodes copied. `to` should
/// be freshly formatted: an existing name is refused.
pub fn migrate<D: BlockDevice, S: Store>(
    from: &mut data::Volume<D>,
    to: &mut Volume<S>,
) -> Result<u64, MigrateError> {
    let source = MigrateError::Source;
    let target = MigrateError::Target;
    // Each level: the source directory, its copy and the last child seen.
    let mut stack = [(0_u64, 0_u64, 0_u64); MAX_DEPTH];
    let mut depth = 1;
    let mut copied = 0;
    let mut name = [0; MAX_NAME];
    let mut piece = [0; PIECE];
    while depth > 0 {
        let (from_parent, to_parent, after) = stack[depth - 1];
        let Some((child, length)) = from.next(from_parent, after, &mut name).map_err(source)?
        else {
            depth -= 1;
            continue;
        };
        stack[depth - 1].2 = child;
        let text =
            core::str::from_utf8(&name[..length]).map_err(|_| source(data::Error::Invalid))?;
        let node = from.node(child).map_err(source)?;
        match node.kind {
            data::Kind::Directory => {
                let id = to
                    .create(to_parent, text, Kind::Directory, SYSTEM_OWNER)
                    .map_err(target)?;
                if depth == MAX_DEPTH {
                    return Err(source(data::Error::Invalid));
                }
                stack[depth] = (child, id, 0);
                depth += 1;
            }
            data::Kind::File => {
                let id = to
                    .create(to_parent, text, Kind::File, SYSTEM_OWNER)
                    .map_err(target)?;
                let mut offset = 0;
                while offset < node.len {
                    let count = from
                        .read_at(child, offset as u64, &mut piece)
                        .map_err(source)?;
                    if count == 0 {
                        return Err(source(data::Error::Invalid));
                    }
                    to.write_at(id, offset as u64, &piece[..count])
                        .map_err(target)?;
                    offset += count;
                }
            }
        }
        copied += 1;
    }
    Ok(copied)
}
