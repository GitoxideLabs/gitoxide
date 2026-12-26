//! The resolve-undo extension for recording merge stages of resolved conflicts, allowing the conflicts to be restored.

use std::io::{self, Write};

use bstr::BString;
use gix_hash::ObjectId;

use crate::{extension::Signature, util::split_at_byte_exclusive};

/// Paths with merge stages recorded by the resolve-undo extension.
pub type Paths = Vec<ResolvePath>;

/// A path with merge stages recorded by the resolve-undo extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvePath {
    /// relative to the root of the repository, or what would be stored in the index
    pub name: BString,

    /// 0 = ancestor/common, 1 = ours, 2 = theirs
    pub stages: [Option<Stage>; 3],
}

/// The file mode and object ID of a recorded merge stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    /// The original Git entry mode, or type and permission bits.
    pub mode: u32,
    /// The object previously recorded at this stage.
    pub id: ObjectId,
}

/// The signature of the resolve-undo extension.
pub const SIGNATURE: Signature = *b"REUC";

pub(crate) fn write_to(paths: &[ResolvePath], mut out: impl Write) -> io::Result<()> {
    let mut data = Vec::new();
    for path in paths {
        data.write_all(&path.name)?;
        data.push(0);
        for stage in &path.stages {
            write!(data, "{:o}\0", stage.map_or(0, |stage| stage.mode))?;
        }
        for stage in path.stages.iter().flatten() {
            data.write_all(stage.id.as_bytes())?;
        }
    }
    let len = u32::try_from(data.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "resolve-undo extension exceeds 4GB"))?;
    out.write_all(&SIGNATURE)?;
    out.write_all(&len.to_be_bytes())?;
    out.write_all(&data)
}

/// Decode resolve-undo extension `data` using `object_hash`, returning `None` if it is malformed.
pub fn decode(mut data: &[u8], object_hash: gix_hash::Kind) -> Option<Paths> {
    let hash_len = object_hash.len_in_bytes();
    let mut out = Vec::new();

    while !data.is_empty() {
        let (path, rest) = split_at_byte_exclusive(data, 0)?;
        data = rest;

        let mut modes = [0u32; 3];
        for mode in &mut modes {
            let (mode_ascii, rest) = split_at_byte_exclusive(data, 0)?;
            data = rest;
            *mode = u32::from_str_radix(std::str::from_utf8(mode_ascii).ok()?, 8).ok()?;
        }

        let mut stages = [None, None, None];
        for (mode, stage) in modes.iter().zip(stages.iter_mut()) {
            if *mode == 0 {
                continue;
            }
            let (hash, rest) = data.split_at_checked(hash_len)?;
            data = rest;
            *stage = Some(Stage {
                mode: *mode,
                id: ObjectId::from_bytes_or_panic(hash),
            });
        }

        out.push(ResolvePath {
            name: path.into(),
            stages,
        });
    }
    out.into()
}
