use bstr::{BStr, BString, ByteSlice};
use gix_error::TestResult;
use gix_index::PathList;

#[test]
fn sequential_and_random_access_agree_across_blocks() -> TestResult {
    let mut paths: Vec<BString> = (0..75)
        .map(|i| format!("directory/component/file-{i:03}").into())
        .collect();
    paths.splice(
        12..12,
        std::iter::repeat_n(BString::from("directory/component/file-011"), 25),
    );
    for &suffix in b"ab" {
        let mut path = vec![0xff; 65_536];
        path.push(suffix);
        paths.push(path.into());
    }
    let list = PathList::from_sorted(paths.iter().map(|p| p.as_bstr()))?;
    let mut cursor = list.cursor();
    for path in &paths {
        assert_eq!(
            cursor.next_path(),
            Some(path.as_bstr()),
            "all paths and repeated stages survive"
        );
    }
    assert_eq!(cursor.next_path(), None, "no extra paths");
    for path in paths.iter().rev() {
        for key in [&path[..], &path[..path.len() - 1], &[&path[..], b"/"].concat()] {
            let pos = paths.partition_point(|p| p.as_slice() < key);
            assert_eq!(
                cursor.lower_bound(key),
                paths.get(pos).map(|p| p.as_bstr()),
                "first path at or after the key"
            );
            assert_eq!(
                cursor.next_path(),
                paths.get(pos + 1).map(|p| p.as_bstr()),
                "iteration resumes after the first match"
            );
        }
    }
    assert!(list.storage_size() < 70_000, "long shared prefixes are stored once");
    Ok(())
}

#[test]
fn empty_and_invalid_inputs() -> TestResult {
    let empty = PathList::from_sorted([])?;
    assert_eq!(empty.cursor().lower_bound(b""), None, "there are no blocks to search");
    assert!(
        PathList::from_sorted([BStr::new("b"), BStr::new("a")]).is_err(),
        "search requires sorted paths"
    );
    assert!(
        PathList::from_sorted([BStr::new(b"a\0b")]).is_err(),
        "NUL terminates a path"
    );
    Ok(())
}
