use gix_attributes::StateRef;
use gix_glob::pattern::Case;
use gix_object::{Kind, find::Never};
use gix_testtools::TestResult;
use gix_worktree::{
    Stack,
    stack::{State, state},
};

#[test]
fn failed_ignore_load_does_not_leave_an_excluded_ancestor() -> TestResult {
    let (ignore_blob_id, data) = blob(b"*.ignored\n")?;
    let mut stack = Stack::new(
        "root",
        State::IgnoreStack(index_backed_ignore()),
        Case::Sensitive,
        Vec::new(),
        vec![("parent/blocked/.gitignore".into(), ignore_blob_id)],
    );

    let _terminal = stack.at_entry("parent/blocked/", None, &Never)?;
    let err = stack
        .at_entry("parent/blocked/file", None, &Never)
        .expect_err("promoting the cached terminal requires loading its ignore blob");
    assert_eq!(err.kind(), std::io::ErrorKind::Other);
    assert!(
        !stack.at_entry("parent/sibling", None, &Never)?.is_excluded(),
        "a failed directory push must not apply its ancestor match to a sibling"
    );

    let objects = Blobs(&[(ignore_blob_id, data)]);
    assert!(
        stack.at_entry("parent/blocked/file", None, &objects)?.is_excluded(),
        "the excluded directory can be pushed again once its blob is available"
    );
    assert!(
        !stack.at_entry("parent/sibling", None, &Never)?.is_excluded(),
        "popping the successfully retried directory must remove its ancestor match"
    );
    Ok(())
}

#[test]
fn combined_stack_recovers_from_either_pattern_read_failure() -> TestResult {
    let attributes = blob(b"* from-child\n")?;
    let ignore = blob(b"*.ignored\n")?;
    for (missing, available) in [(".gitignore", attributes), (".gitattributes", ignore)] {
        let mut stack = Stack::new(
            "root",
            State::for_add(state::Attributes::default(), index_backed_ignore()),
            Case::Sensitive,
            Vec::new(),
            vec![
                ("parent/blocked/.gitattributes".into(), attributes.0),
                ("parent/blocked/.gitignore".into(), ignore.0),
            ],
        );
        let err = stack
            .at_entry("parent/blocked/file", None, &Blobs(&[available]))
            .expect_err("both pattern blobs are needed to push the directory");
        assert_eq!(err.kind(), std::io::ErrorKind::Other);
        assert_eq!(
            stack.attributes_collection().iter().count(),
            0,
            "missing {missing}: attributes from a failed push must not be registered"
        );
        assert!(
            !stack.at_entry("parent/sibling", None, &Never)?.is_excluded(),
            "missing {missing}: the failed push must not apply an ignore match to the sibling"
        );

        let mut out = stack.selected_attribute_matches(["from-child"]);
        let retried = stack.at_entry("parent/blocked/file", None, &Blobs(&[attributes, ignore]))?;
        assert!(retried.is_excluded(), "the retried directory has its ancestor match");
        assert!(
            retried.matching_attributes(&mut out),
            "the retried directory has attributes"
        );
        assert_eq!(
            out.iter_selected().next().map(|m| m.assignment.state),
            Some(StateRef::Set),
            "the retried directory applies the registered attribute"
        );
    }
    Ok(())
}

#[test]
fn failed_info_attributes_load_leaves_root_unregistered() -> TestResult {
    let attributes = blob(b"* from-root\n")?;
    let objects = Blobs(&[attributes]);
    let mut stack = Stack::new(
        "root",
        State::AttributesStack(state::Attributes::new(
            Default::default(),
            Some("invalid\0path".into()),
            state::attributes::Source::IdMapping,
            Default::default(),
        )),
        Case::Sensitive,
        Vec::new(),
        vec![(".gitattributes".into(), attributes.0)],
    );
    for path in ["", "file"] {
        let err = stack
            .at_entry(path, None, &objects)
            .expect_err("initializing the root requires opening the configured info file");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "the info path is invalid");
        assert_eq!(
            stack.attributes_collection().iter().count(),
            0,
            "an info read failure must not register the root attributes"
        );
    }
    Ok(())
}

fn index_backed_ignore() -> state::Ignore {
    let parse = state::ignore::ParseIgnore::default();
    state::Ignore::new(
        gix_ignore::Search::from_overrides(["blocked/"], parse),
        Default::default(),
        None,
        state::ignore::Source::IdMapping,
        parse,
    )
}

fn blob(data: &'static [u8]) -> TestResult<(gix_hash::ObjectId, &'static [u8])> {
    Ok((
        gix_object::compute_hash(gix_testtools::object_hash(), Kind::Blob, data)?,
        data,
    ))
}

struct Blobs<'a>(&'a [(gix_hash::ObjectId, &'static [u8])]);

impl gix_object::Find for Blobs<'_> {
    fn try_find<'a>(
        &self,
        id: &gix_hash::oid,
        _buffer: &'a mut Vec<u8>,
    ) -> gix_error::Result<Option<gix_object::Data<'a>>> {
        Ok(self
            .0
            .iter()
            .find_map(|(blob_id, data)| (*blob_id == id).then(|| gix_object::Data::new(data, Kind::Blob, id.kind()))))
    }
}
