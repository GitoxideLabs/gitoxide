use gix_error::Result;
use std::{borrow::Cow, iter::FusedIterator, ops::Range, slice};

use bstr::{BStr, BString, ByteSlice, ByteVec};

use crate::{
    file::write::extract_newline,
    parse::{Event, section::ValueName},
    value::normalize,
};

/// The span-backed body stored inside a [`File`][crate::File].
#[derive(Clone, Debug, Default)]
pub(crate) struct BodyData(pub(crate) Vec<Event>);

/// A view of a section body whose bytes are owned by the containing [`File`][crate::File].
#[derive(Copy, Clone, Debug)]
pub struct BodyRef<'a> {
    pub(crate) body: &'a BodyData,
    pub(crate) backing: &'a [u8],
}

/// Access
impl BodyRef<'_> {
    /// Retrieves the last matching value in a section with the given value name, if present.
    ///
    /// Note that we consider values without separator `=` non-existing, i.e. `[core]\na` would not exist.
    /// If that's expected, [Self::value_implicit()] must be used instead.
    #[must_use]
    pub fn value(&self, value_name: impl AsRef<str>) -> Option<BString> {
        self.value_implicit(value_name.as_ref()).flatten()
    }

    /// Retrieves the last matching value in a section with the given value name, if present, and indicates
    /// an implicit value with `Some(None)`, and a non-existing one as `None`
    #[must_use]
    pub fn value_implicit(&self, value_name: &str) -> Option<Option<BString>> {
        self.body.value_implicit_in(self.backing, value_name)
    }

    /// Retrieves all values that have the provided value name. This may return
    /// an empty vec, which implies there were no values with the provided key.
    #[must_use]
    pub fn values(&self, value_name: &str) -> Vec<BString> {
        self.body.values_in(self.backing, value_name)
    }

    /// Returns an iterator visiting all value names in order.
    pub fn value_names(&self) -> impl Iterator<Item = String> + '_ {
        self.body.0.iter().filter_map(move |e| match e {
            Event::SectionValueName(k) => Some(
                k.as_bstr_in(self.backing)
                    .to_str()
                    .expect("parsed value names are ASCII")
                    .to_owned(),
            ),
            _ => None,
        })
    }

    /// Returns true if the section contains the provided value name.
    #[must_use]
    pub fn contains_value_name(&self, value_name: &str) -> bool {
        self.body.contains_value_name_in(self.backing, value_name)
    }

    /// Returns the number of values in the section.
    #[must_use]
    pub fn num_values(&self) -> usize {
        self.body.num_values()
    }

    /// Returns if the section is empty.
    /// Note that this may count whitespace, see [`num_values()`][Self::num_values()] for
    /// another way to determine semantic emptiness.
    #[must_use]
    pub fn is_void(&self) -> bool {
        self.body.is_void()
    }
}

/// Access
impl BodyData {
    pub(crate) fn value_implicit_in(&self, backing: &[u8], value_name: &str) -> Option<Option<BString>> {
        let key = ValueName::from_str_unchecked(value_name);
        let (_key_range, range) = self.key_and_value_range_by_in(backing, &key)?;
        let range = match range {
            None => return Some(None),
            Some(range) => range,
        };
        let mut concatenated = BString::default();

        for event in &self.0[range] {
            match event {
                Event::Value(v) => {
                    return Some(Some(normalize(v.as_slice_in(backing)).into_owned()));
                }
                Event::ValueNotDone(v) => {
                    concatenated.push_str(v.as_slice_in(backing));
                }
                Event::ValueDone(v) => {
                    concatenated.push_str(v.as_slice_in(backing));
                    return Some(Some(normalize(&concatenated).into_owned()));
                }
                _ => (),
            }
        }
        None
    }

    pub(crate) fn values_in(&self, backing: &[u8], value_name: &str) -> Vec<BString> {
        self.values_implicit_in(backing, value_name)
            .map(Option::unwrap_or_default)
            .collect()
    }

    pub(crate) fn values_implicit_in<'a>(
        &'a self,
        backing: &'a [u8],
        value_name: &'a str,
    ) -> impl Iterator<Item = Option<BString>> + 'a {
        self.values_with_end_in(backing, value_name).map(|(_, value)| value)
    }

    /// Yield each value and the index immediately after its last event.
    pub(crate) fn values_with_end_in<'a>(
        &'a self,
        backing: &'a [u8],
        value_name: &'a str,
    ) -> impl Iterator<Item = (usize, Option<BString>)> + 'a {
        let key = ValueName::from_str_unchecked(value_name);
        let mut expect_value = false;
        let mut has_separator = false;
        let mut concatenated_value = BString::default();

        self.0.iter().enumerate().filter_map(move |(index, event)| {
            match event {
                Event::SectionValueName(event_key) => {
                    expect_value = event_key.as_bstr_in(backing).eq_ignore_ascii_case(key.0.as_slice());
                    has_separator = false;
                }
                Event::KeyValueSeparator => has_separator = true,
                Event::Value(v) if expect_value => {
                    expect_value = false;
                    // The parser emits an empty value event even when the `=` is absent.
                    return Some((
                        index + 1,
                        has_separator.then(|| normalize(v.as_slice_in(backing)).into_owned()),
                    ));
                }
                Event::ValueNotDone(v) if expect_value => {
                    concatenated_value.push_str(v.as_slice_in(backing));
                }
                Event::ValueDone(v) if expect_value => {
                    expect_value = false;
                    concatenated_value.push_str(v.as_slice_in(backing));
                    let concatenated_value = std::mem::take(&mut concatenated_value);
                    return Some((index + 1, Some(normalize(&concatenated_value).into_owned())));
                }
                _ => (),
            }
            None
        })
    }

    pub(crate) fn contains_value_name_in(&self, backing: &[u8], value_name: &str) -> bool {
        let key = &ValueName::from_str_unchecked(value_name);
        self.0.iter().any(|e| {
            matches!(e,
                Event::SectionValueName(k) if k.as_bstr_in(backing).eq_ignore_ascii_case(key.0.as_slice())
            )
        })
    }

    /// Returns the number of values in the section.
    #[must_use]
    pub fn num_values(&self) -> usize {
        self.0
            .iter()
            .filter(|e| matches!(e, Event::SectionValueName(_)))
            .count()
    }

    /// Returns if the section is empty.
    /// Note that this may count whitespace, see [`num_values()`][Self::num_values()] for
    /// another way to determine semantic emptiness.
    #[must_use]
    pub fn is_void(&self) -> bool {
        self.0.is_empty()
    }
}

impl BodyData {
    pub(crate) fn as_ref(&self) -> &[Event] {
        &self.0
    }

    pub(crate) fn detect_newline_style_in<'a>(&'a self, backing: &'a [u8]) -> Option<&'a BStr> {
        self.0.iter().find_map(|event| extract_newline(event, backing))
    }

    /// Returns the range containing the value events for the `value_name`, with value range being `None` if there is
    /// no key-value separator and only a 'fake' Value event with an empty string in side.
    /// If the value is not found, `None` is returned.
    pub(crate) fn key_and_value_range_by_in(
        &self,
        backing: &[u8],
        value_name: &ValueName,
    ) -> Option<(Range<usize>, Option<Range<usize>>)> {
        let mut value_range = Range::default();
        let mut key_start = None;
        for (i, e) in self.0.iter().enumerate().rev() {
            match e {
                Event::SectionValueName(k) => {
                    if k.as_bstr_in(backing).eq_ignore_ascii_case(value_name.0.as_slice()) {
                        key_start = Some(i);
                        break;
                    }
                    value_range = Range::default();
                }
                Event::Value(_) => {
                    (value_range.start, value_range.end) = (i, i);
                }
                Event::ValueNotDone(_) | Event::ValueDone(_) => {
                    if value_range.end == 0 {
                        value_range.end = i;
                    } else {
                        value_range.start = i;
                    }
                }
                _ => (),
            }
        }
        key_start.map(|key_start| {
            // value end needs to be offset by one so that the last value's index
            // is included in the range
            let value_range = value_range.start..value_range.end + 1;
            let key_range = key_start..value_range.end;
            let has_separator = self.0[key_start + 1..]
                .iter()
                .take_while(|e| matches!(e, Event::Whitespace(_) | Event::KeyValueSeparator))
                .any(|e| matches!(e, Event::KeyValueSeparator));
            (key_range, has_separator.then_some(value_range))
        })
    }

    pub(crate) fn copy_to_backing_in(&self, source: &[u8], target: &mut Vec<u8>) -> Result<Self> {
        Ok(BodyData(
            self.0
                .iter()
                .map(|event| event.copy_to_backing_in(source, target))
                .collect::<std::result::Result<_, _>>()?,
        ))
    }
}

/// An iterator over a section body view, yielding normalized (`key`, `value`) pairs.
/// Implicit values without `=` are returned as empty strings.
pub struct BodyRefIter<'a> {
    inner: BodyRefIterImplicit<'a>,
}

/// An iterator over a section body view, yielding normalized (`key`, `value`) pairs.
/// Implicit values without `=` are returned as `None`.
pub struct BodyRefIterImplicit<'a> {
    iter: slice::Iter<'a, Event>,
    backing: &'a [u8],
}

impl<'a> BodyRef<'a> {
    /// Visit all key-value pairs in order, preserving key spelling and repeated keys.
    ///
    /// Explicit values are normalized, including unquoting and escape processing. Implicit values
    /// without `=` are returned as `None`, while explicit empty values are `Some` empty strings.
    pub fn into_iter_implicit(self) -> BodyRefIterImplicit<'a> {
        BodyRefIterImplicit {
            iter: self.body.0.iter(),
            backing: self.backing,
        }
    }
}

impl<'a> IntoIterator for BodyRef<'a> {
    type Item = (String, BString);

    type IntoIter = BodyRefIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        BodyRefIter {
            inner: self.into_iter_implicit(),
        }
    }
}

impl Iterator for BodyRefIter<'_> {
    type Item = (String, BString);

    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next().map(|(key, value)| (key, value.unwrap_or_default()))
    }
}

impl Iterator for BodyRefIterImplicit<'_> {
    type Item = (String, Option<BString>);

    fn next(&mut self) -> Option<Self::Item> {
        let mut key = None;
        let mut partial_value = BString::default();
        let mut value = None;
        let mut has_separator = false;

        for event in self.iter.by_ref() {
            match event {
                Event::SectionValueName(k) => {
                    key = Some(
                        k.as_bstr_in(self.backing)
                            .to_str()
                            .expect("parsed value names are ASCII")
                            .to_owned(),
                    );
                }
                Event::KeyValueSeparator => has_separator = true,
                Event::Value(v) => {
                    value = Some(Cow::Borrowed(v.as_bstr_in(self.backing)));
                    break;
                }
                Event::ValueNotDone(v) => partial_value.push_str(v.as_slice_in(self.backing)),
                Event::ValueDone(v) => {
                    partial_value.push_str(v.as_slice_in(self.backing));
                    value = Some(Cow::Owned(partial_value));
                    break;
                }
                _ => (),
            }
        }

        key.zip(value.map(|value| has_separator.then(|| normalize(value.as_ref()).into_owned())))
    }
}

impl FusedIterator for BodyRefIter<'_> {}
impl FusedIterator for BodyRefIterImplicit<'_> {}
