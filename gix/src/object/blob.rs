use crate::{Blob, ObjectDetached};

///
#[cfg(feature = "blob-diff")]
pub mod diff {
    use gix_diff::blob::platform::prepare_diff::{Operation, TextChange};

    use crate::{Result, bstr::ByteSlice};

    /// A platform to keep temporary information to perform line diffs on modified blobs.
    ///
    pub struct Platform<'a> {
        /// The cache holding diffable data related to our blobs.
        pub resource_cache: &'a mut gix_diff::blob::Platform,
        strip_line_terminators: bool,
    }

    ///
    pub mod lines {
        use crate::bstr::BStr;

        /// A change to a hunk of lines. Each line retains its LF or CRLF terminator, if present,
        /// unless [`super::Platform::strip_line_terminators`] is enabled.
        pub enum Change<'a, 'data> {
            /// Lines were added.
            Addition {
                /// The added lines.
                lines: &'a [&'data BStr],
            },
            /// Lines were removed.
            Deletion {
                /// The removed lines.
                lines: &'a [&'data BStr],
            },
            /// Lines have been replaced.
            Modification {
                /// The replaced lines.
                lines_before: &'a [&'data BStr],
                /// The new lines.
                lines_after: &'a [&'data BStr],
            },
        }
    }

    /// Lifecycle
    impl<'a> Platform<'a> {
        /// Create a diff platform from a cache with both resources set.
        pub fn new(resource_cache: &'a mut gix_diff::blob::Platform) -> Self {
            Self {
                resource_cache,
                strip_line_terminators: false,
            }
        }
    }

    /// Builder
    impl Platform<'_> {
        /// If `true`, strip LF and CRLF terminators before comparing lines in [`Self::lines`] and
        /// [`Self::line_counts`]. Changes only to line terminators, including a missing final newline,
        /// are then ignored, and callback lines have no terminators. A lone CR remains part of the line.
        /// The default is `false`, which retains terminators as Git does.
        pub fn strip_line_terminators(mut self, enable: bool) -> Self {
            self.strip_line_terminators = enable;
            self
        }
    }

    impl Platform<'_> {
        /// Perform a diff on lines between the old and the new version of a blob, passing each hunk of lines to `process_hunk`.
        /// The diffing algorithm is determined by the `diff.algorithm` configuration, or individual diff drivers.
        ///
        /// By default, the comparison includes line terminators, so a change from CRLF to LF or a change to the
        /// final newline can produce a replacement hunk. Callback lines retain their terminators unless
        /// [`Self::strip_line_terminators`] is enabled.
        ///
        /// Note that `process_hunk` is not called if one of the involved resources is binary or both are missing,
        /// but that can be determined by introspecting the outcome.
        pub fn lines<FnH>(
            &mut self,
            mut process_hunk: FnH,
        ) -> Result<gix_diff::blob::platform::prepare_diff::Outcome<'_>>
        where
            FnH: FnMut(lines::Change<'_, '_>) -> Result,
        {
            self.resource_cache.options.skip_internal_diff_if_external_is_configured = false;

            let prep = self.resource_cache.prepare_diff()?;
            match prep.operation {
                Operation::InternalDiff { algorithm, change } => {
                    let input = Self::patch_input(change, self.strip_line_terminators);
                    let diff = gix_diff::blob::diff_with_slider_heuristics(algorithm, &input);
                    let mut err = None;
                    let mut lines = Vec::new();

                    for hunk in diff.hunks() {
                        if err.is_some() {
                            break;
                        }
                        let before = hunk.before;
                        let after = hunk.after;
                        lines.clear();
                        lines.extend(
                            input.before[before.start as usize..before.end as usize]
                                .iter()
                                .map(|&line| input.interner[line].as_bstr()),
                        );
                        let end_of_before = lines.len();
                        lines.extend(
                            input.after[after.start as usize..after.end as usize]
                                .iter()
                                .map(|&line| input.interner[line].as_bstr()),
                        );
                        let hunk_before = &lines[..end_of_before];
                        let hunk_after = &lines[end_of_before..];
                        if hunk_after.is_empty() {
                            err = process_hunk(lines::Change::Deletion { lines: hunk_before }).err();
                        } else if hunk_before.is_empty() {
                            err = process_hunk(lines::Change::Addition { lines: hunk_after }).err();
                        } else {
                            err = process_hunk(lines::Change::Modification {
                                lines_before: hunk_before,
                                lines_after: hunk_after,
                            })
                            .err();
                        }
                    }

                    if let Some(err) = err {
                        return Err(err);
                    }
                }
                Operation::ExternalCommand { .. } => {
                    unreachable!("we disabled that")
                }
                Operation::SourceOrDestinationIsBinary | Operation::NeitherExists => {}
            }
            Ok(prep)
        }

        /// Count the amount of removed and inserted lines efficiently.
        ///
        /// As in [`Self::lines`], the comparison includes line terminators unless [`Self::strip_line_terminators`]
        /// is enabled. By default, changing an otherwise identical line's terminator, including adding or
        /// removing its final LF, counts as one removal and one insertion.
        ///
        /// Histogram counts use the same slider postprocessing as [`Self::lines`].
        /// If one of the inputs is binary or both are missing, `None` will be returned.
        pub fn line_counts(&mut self) -> Result<Option<gix_diff::blob::DiffLineStats>> {
            self.resource_cache.options.skip_internal_diff_if_external_is_configured = false;

            let prep = self.resource_cache.prepare_diff()?;
            match prep.operation {
                Operation::InternalDiff { algorithm, change } => {
                    let input = Self::patch_input(change, self.strip_line_terminators);
                    let diff = if algorithm == gix_diff::blob::Algorithm::Histogram {
                        gix_diff::blob::diff_with_slider_heuristics(algorithm, &input)
                    } else {
                        gix_diff::blob::Diff::compute(algorithm, &input)
                    };
                    Ok(Some(gix_diff::blob::DiffLineStats {
                        removals: diff.count_removals(),
                        insertions: diff.count_additions(),
                        before: input.before.len(),
                        after: input.after.len(),
                    }))
                }
                Operation::ExternalCommand { .. } => {
                    unreachable!("we disabled that")
                }
                Operation::SourceOrDestinationIsBinary | Operation::NeitherExists => Ok(None),
            }
        }

        fn patch_input(change: TextChange<'_>, strip_line_terminators: bool) -> gix_diff::blob::InternedInput<&[u8]> {
            if strip_line_terminators {
                change.patch_input_without_line_terminators()
            } else {
                change.patch_input()
            }
        }
    }
}

impl<'repo> Blob<'repo> {
    /// Return the owning repository.
    pub fn repo(&self) -> &'repo crate::Repository {
        self.repo
    }
}

/// Remove Lifetime
impl Blob<'_> {
    /// Create an owned instance of this object, copying our data in the process.
    pub fn detached(&self) -> ObjectDetached {
        ObjectDetached {
            id: self.id,
            kind: gix_object::Kind::Blob,
            data: self.data.clone(),
        }
    }

    /// Sever the connection to the `Repository` and turn this instance into a standalone object.
    pub fn detach(self) -> ObjectDetached {
        self.into()
    }

    /// Retrieve this instance's data, leaving its own data empty.
    ///
    /// This method works around the immovability of members of this type.
    pub fn take_data(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.data)
    }
}
