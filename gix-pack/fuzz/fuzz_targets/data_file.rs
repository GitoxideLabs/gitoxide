#![no_main]

use gix_error::Result;
use gix_pack::{cache, data};
use gix_pack_fuzz::virtual_path;
use gix_utils::progress;
use libfuzzer_sys::fuzz_target;
use std::hint::black_box;

// `try_reserve()` prevents capacity overflows, not the fuzzer's out-of-memory detection.
const LIMITS: data::DecodeLimits = data::DecodeLimits {
    max_entry_bytes: Some(1024 * 1024),
    max_decode_workspace_bytes: Some(3 * 1024 * 1024),
};

fn fuzz(input: &[u8]) -> Result<()> {
    let pack = match data::File::from_data(input, virtual_path(".pack"), gix_hash::Kind::Sha1) {
        Ok(pack) => pack.with_decode_limits(LIMITS),
        Err(err) => {
            _ = black_box(err);
            return Ok(());
        }
    };

    _ = black_box(pack.version());
    _ = black_box(pack.path());
    _ = black_box(pack.num_objects());
    _ = black_box(pack.object_hash());
    _ = black_box(pack.checksum());
    _ = black_box(pack.verify_checksum(&mut progress::Discard, &|| false));

    for offset in interesting_offsets(input) {
        let entry = match pack.entry(offset) {
            Ok(entry) => entry,
            Err(err) => {
                _ = black_box(err);
                continue;
            }
        };

        let mut out = Vec::new();
        let mut inflate = gix_zlib::Inflate::default();
        let mut cache = cache::Never;
        _ = black_box(pack.decode_entry(entry, &mut out, &mut inflate, &|_, _| Ok(None), &mut cache));
    }

    Ok(())
}

fn interesting_offsets(input: &[u8]) -> Vec<u64> {
    let len = input.len() as u64;
    if len == 0 {
        return Vec::new();
    }

    let mut offsets = vec![0, 12.min(len - 1), (len - 1) / 2];
    if input.len() >= 8 {
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&input[..8]);
        offsets.push(u64::from_le_bytes(bytes) % len);
    }
    offsets.sort_unstable();
    offsets.dedup();
    offsets
}

fuzz_target!(|input: &[u8]| {
    _ = black_box(fuzz(input));
});
