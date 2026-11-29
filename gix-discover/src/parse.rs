use gix_error::{Result, validation};
use std::path::PathBuf;

use bstr::ByteSlice;
use gix_error::{OptionExt, ResultExt, bail};

/// Parse typical `gitdir` files as seen in worktrees and submodules, removing only trailing CR and LF.
/// Errors include the original `input` bytes as [metadata](gix_error::Error::metadata()).
pub fn gitdir(input: &[u8]) -> Result<PathBuf> {
    let path = input
        .strip_prefix(b"gitdir: ")
        .ok_or_raise(|| validation("Format should be 'gitdir: <path>', but got").with_input(input))?;
    let path = trim_trailing_crlf(path).as_bstr();
    if path.is_empty() {
        bail!(validation("Format should be 'gitdir: <path>', but got").with_input(input));
    }
    Ok(gix_path::from_bstr(path)
        .or_raise(|| validation("Couldn't decode input as UTF8").with_input(input))?
        .into_owned())
}

pub(crate) fn trim_trailing_crlf(bytes: &[u8]) -> &[u8] {
    bytes.trim_end_with(|c| matches!(c, '\r' | '\n'))
}
