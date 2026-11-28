use std::{alloc, time::Instant};

use bytesize::ByteSize;
use cap::Cap;

#[global_allocator]
static ALLOCATOR: Cap<alloc::System> = Cap::new(alloc::System, usize::MAX);

#[test]
fn usage() {
    let before = ALLOCATOR.allocated();
    let start = Instant::now();
    let config = gix_config::File::from_bytes_no_includes(
        include_bytes!("fixtures/fuzzed/mem-amplification.config"),
        gix_config::file::Metadata::from(gix_config::Source::User),
        Default::default(),
    );
    let after = ALLOCATOR.allocated();
    let used = after - before;
    let elapsed = start.elapsed().as_secs_f32();
    eprintln!(
        "used mem: {}B, took {elapsed:.02}s [total-mem: {total}, peak-mem: {peak}]",
        ByteSize(used as u64),
        total = ByteSize(ALLOCATOR.total_allocated() as u64),
        peak = ByteSize(ALLOCATOR.max_allocated() as u64),
    );
    assert!(config.is_err(), "Git rejects implicit keys followed by section headers");
    assert!(
        used < 200 * 1024 * 1024,
        "we should now start using more memory than anticipated, to keep mem-amplification low"
    );

    // This is run here as tests in the same binary would run concurrently and affect the allocation counter.
    lookups_without_allocation();
}

fn lookups_without_allocation() {
    let config: gix_config::File = r#"
        [core]
            bare = false
            abbrev = 12
            implicit
        [remote "origin"]
            url = u
        "#
    .parse()
    .expect("valid configuration");

    let before = ALLOCATOR.total_allocated();
    assert_eq!(config.boolean("core.bare").expect("valid"), Some(false));
    assert_eq!(config.boolean("core.implicit").expect("valid"), Some(true));
    assert_eq!(config.integer("core.abbrev").expect("valid"), Some(12));
    assert_eq!(config.boolean("core.missing").expect("missing is valid"), None);
    assert_eq!(config.boolean("missing.key").expect("missing is valid"), None);
    assert_eq!(config.integer("missing.key").expect("missing is valid"), None);
    assert_eq!(config.integers("core.missing").expect("missing is valid"), None);
    assert_eq!(config.string("core.missing"), None);
    assert_eq!(config.strings("remote.missing.url"), None);
    assert!(config.path("missing.path").is_none());
    assert!(config.section("remote", "origin").is_ok());
    assert_eq!(config.sections_by_name("remote").map(Iterator::count), Some(1));
    assert!(config.sections_by_name("missing").is_none());
    assert_eq!(
        ALLOCATOR.total_allocated() - before,
        0,
        "looking up sections, booleans, integers and missing values doesn't allocate"
    );
}
