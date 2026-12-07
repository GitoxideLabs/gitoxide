use crate::{Entry, State, entry};

/// The size of all fields in front of the path, with the longest possible hash and extended flags.
const MAX_HEADER_LEN: usize = 10 * 4 + gix_hash::Kind::longest().len_in_bytes() + 2 + 2;

impl Entry {
    /// Serialize ourselves to `out` with path access via `state`, without padding.
    pub fn write_to(&self, mut out: impl std::io::Write, state: &State) -> std::io::Result<()> {
        // Assemble the fixed-size fields to write them at once, which is much faster than many tiny writes.
        let mut header = [0u8; MAX_HEADER_LEN];
        let mut header_len = 0;
        let mut push = |bytes: &[u8]| {
            header[header_len..][..bytes.len()].copy_from_slice(bytes);
            header_len += bytes.len();
        };
        let stat = self.stat;
        push(&stat.ctime.secs.to_be_bytes());
        push(&stat.ctime.nsecs.to_be_bytes());
        push(&stat.mtime.secs.to_be_bytes());
        push(&stat.mtime.nsecs.to_be_bytes());
        push(&stat.dev.to_be_bytes());
        push(&stat.ino.to_be_bytes());
        push(&self.mode.bits().to_be_bytes());
        push(&stat.uid.to_be_bytes());
        push(&stat.gid.to_be_bytes());
        push(&stat.size.to_be_bytes());
        push(self.id.as_bytes());
        let path = self.path(state);
        let path_len: u16 = if path.len() >= entry::Flags::PATH_LEN.bits() as usize {
            entry::Flags::PATH_LEN.bits() as u16
        } else {
            path.len()
                .try_into()
                .expect("we just checked that the length is smaller than 0xfff")
        };
        push(&(self.flags.to_storage().bits() | path_len).to_be_bytes());
        if self.flags.contains(entry::Flags::EXTENDED) {
            push(
                &entry::at_rest::FlagsExtended::from_flags(self.flags)
                    .bits()
                    .to_be_bytes(),
            );
        }
        out.write_all(&header[..header_len])?;
        out.write_all(path)?;
        out.write_all(b"\0")
    }
}
