use bstr::BString;
use gix_error::Result;

use crate::{AsBStrOpt, AsKey, File, file::Metadata};

/// Comfortable API for accessing values
impl File {
    /// Like [`string_by()`](File::string_by()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn string(&self, key: impl AsKey) -> Option<BString> {
        self.string_filter(key, |_| true)
    }

    /// Like [`value()`](File::value()), but returning `None` if the string wasn't found.
    ///
    /// As strings perform no conversions, this will never fail.
    pub fn string_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
    ) -> Option<BString> {
        self.string_filter_by(section_name, subsection_name, value_name, |_| true)
    }

    /// Like [`string_filter_by()`](File::string_filter_by()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn string_filter(&self, key: impl AsKey, filter: impl FnMut(&Metadata) -> bool) -> Option<BString> {
        let key = key.try_as_key()?;
        self.raw_value_filter_by(key.section_name, key.subsection_name, key.value_name, filter)
            .ok()
    }

    /// Like [`string()`](File::string()), but the section containing the returned value must pass `filter` as well.
    pub fn string_filter_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
        filter: impl FnMut(&Metadata) -> bool,
    ) -> Option<BString> {
        self.raw_value_filter_by(section_name, subsection_name, value_name, filter)
            .ok()
    }

    /// Like [`string()`](Self::string()), but includes implicit values without an `=` separator.
    ///
    /// Returns `None` if the key is absent or invalid, `Some(None)` if its last occurrence is implicit,
    /// and `Some(Some(value))` if it has an explicit, normalized value, including an empty one.
    /// The last occurrence wins across matching sections, even when it is implicit.
    pub fn string_implicit(&self, key: impl AsKey) -> Option<Option<BString>> {
        self.string_implicit_filter(key, |_| true)
    }

    /// Like [`string_implicit()`](Self::string_implicit()), but given individual key components.
    ///
    /// If `subsection_name` is `None`, only sections without a subsection match.
    pub fn string_implicit_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
    ) -> Option<Option<BString>> {
        self.string_implicit_filter_by(section_name, subsection_name, value_name, |_| true)
    }

    /// Like [`string_implicit()`](Self::string_implicit()), but the section containing the returned value must pass `filter`.
    pub fn string_implicit_filter(
        &self,
        key: impl AsKey,
        filter: impl FnMut(&Metadata) -> bool,
    ) -> Option<Option<BString>> {
        let key = key.try_as_key()?;
        self.string_implicit_filter_by(key.section_name, key.subsection_name, key.value_name, filter)
    }

    /// Like [`string_implicit_by()`](Self::string_implicit_by()), but only sections passing `filter` participate in resolution.
    pub fn string_implicit_filter_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
        mut filter: impl FnMut(&Metadata) -> bool,
    ) -> Option<Option<BString>> {
        let section_ids = self
            .section_ids_by_name_and_subname(section_name.as_ref(), subsection_name.as_bstr_opt())
            .ok()?;
        for section_id in section_ids.rev() {
            let section = self.sections.get(&section_id).expect("known section id");
            if !filter(section.meta()) {
                continue;
            }
            if let Some(value) = section.body.value_implicit_in(&self.backing, value_name.as_ref()) {
                return Some(value);
            }
        }
        None
    }

    /// Like [`path_by()`](File::path_by()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn path(&self, key: impl AsKey) -> Option<crate::Path> {
        self.path_filter(key, |_| true)
    }

    /// Like [`value()`](File::value()), but returning `None` if the path wasn't found.
    ///
    /// Note that this path is not vetted and should only point to resources which can't be used
    /// to pose a security risk. Prefer using [`path_filter()`](File::path_filter()) instead.
    ///
    /// As paths perform no conversions, this will never fail.
    pub fn path_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
    ) -> Option<crate::Path> {
        self.path_filter_by(section_name, subsection_name, value_name, |_| true)
    }

    /// Like [`path_filter_by()`](File::path_filter_by()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn path_filter(&self, key: impl AsKey, filter: impl FnMut(&Metadata) -> bool) -> Option<crate::Path> {
        let key = key.try_as_key()?;
        self.path_filter_by(key.section_name, key.subsection_name, key.value_name, filter)
    }

    /// Like [`path()`](File::path()), but the section containing the returned value must pass `filter` as well.
    ///
    /// This should be the preferred way of accessing paths as those from untrusted
    /// locations can be
    ///
    /// As paths perform no conversions, this will never fail.
    pub fn path_filter_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
        filter: impl FnMut(&Metadata) -> bool,
    ) -> Option<crate::Path> {
        self.raw_value_filter_by(section_name, subsection_name, value_name, filter)
            .ok()
            .map(crate::Path::from)
    }

    /// Like [`boolean_by()`](File::boolean_by()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn boolean(&self, key: impl AsKey) -> Result<Option<bool>> {
        self.boolean_filter(key, |_| true)
    }

    /// Like [`value()`](File::value()), but returning `None` if the boolean value wasn't found.
    pub fn boolean_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
    ) -> Result<Option<bool>> {
        self.boolean_filter_by(section_name, subsection_name, value_name, |_| true)
    }

    /// Like [`boolean_filter_by()`](File::boolean_filter_by()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn boolean_filter(&self, key: impl AsKey, filter: impl FnMut(&Metadata) -> bool) -> Result<Option<bool>> {
        let Some(key) = key.try_as_key() else {
            return Ok(None);
        };
        self.boolean_filter_by(key.section_name, key.subsection_name, key.value_name, filter)
    }

    /// Like [`boolean_by()`](File::boolean_by()), but the section containing the returned value must pass `filter` as well.
    pub fn boolean_filter_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
        filter: impl FnMut(&Metadata) -> bool,
    ) -> Result<Option<bool>> {
        match self.string_implicit_filter_by(section_name, subsection_name, value_name, filter) {
            Some(Some(value)) => crate::Boolean::try_from(value).map(|value| Some(value.into())),
            Some(None) => Ok(Some(true)),
            None => Ok(None),
        }
    }

    /// Like [`integer_by()`](File::integer_by()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn integer(&self, key: impl AsKey) -> Result<Option<i64>> {
        self.integer_filter(key, |_| true)
    }

    /// Like [`value()`](File::value()), but returning an `Option` if the integer wasn't found.
    pub fn integer_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
    ) -> Result<Option<i64>> {
        self.integer_filter_by(section_name, subsection_name, value_name, |_| true)
    }

    /// Like [`integer_filter_by()`](File::integer_filter_by()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn integer_filter(&self, key: impl AsKey, filter: impl FnMut(&Metadata) -> bool) -> Result<Option<i64>> {
        let Some(key) = key.try_as_key() else {
            return Ok(None);
        };
        self.integer_filter_by(key.section_name, key.subsection_name, key.value_name, filter)
    }

    /// Like [`integer_by()`](File::integer_by()), but the section containing the returned value must pass `filter` as well.
    /// Invalid or overflowing values include their bytes as `input` [metadata](gix_error::Error::metadata()).
    pub fn integer_filter_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
        filter: impl FnMut(&Metadata) -> bool,
    ) -> Result<Option<i64>> {
        let Some(int) = self
            .raw_value_filter_by(section_name, subsection_name, value_name, filter)
            .ok()
        else {
            return Ok(None);
        };
        crate::Integer::from_bytes(int).map(Some)
    }

    /// Like [`strings_by()`](File::strings_by()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn strings(&self, key: impl AsKey) -> Option<Vec<BString>> {
        let key = key.try_as_key()?;
        self.strings_by(key.section_name, key.subsection_name, key.value_name)
    }

    /// Similar to [`values_by(…)`](File::values_by()) but returning strings if at least one of them was found.
    pub fn strings_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
    ) -> Option<Vec<BString>> {
        self.raw_values_by(section_name, subsection_name, value_name).ok()
    }

    /// Like [`strings_filter_by()`](File::strings_filter_by()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn strings_filter(&self, key: impl AsKey, filter: impl FnMut(&Metadata) -> bool) -> Option<Vec<BString>> {
        let key = key.try_as_key()?;
        self.strings_filter_by(key.section_name, key.subsection_name, key.value_name, filter)
    }

    /// Similar to [`strings_by(…)`](File::strings_by()), but all values are in sections that passed `filter`.
    pub fn strings_filter_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
        filter: impl FnMut(&Metadata) -> bool,
    ) -> Option<Vec<BString>> {
        self.raw_values_filter_by(section_name, subsection_name, value_name, filter)
            .ok()
    }

    /// Like [`strings()`](Self::strings()), but distinguishes implicit values without an `=` separator.
    ///
    /// Returns `None` if the key is absent or invalid. Otherwise returns all occurrences in order,
    /// with `None` for an implicit value and `Some(value)` for an explicit, normalized value, including an empty one.
    pub fn strings_implicit(&self, key: impl AsKey) -> Option<Vec<Option<BString>>> {
        self.strings_implicit_filter(key, |_| true)
    }

    /// Like [`strings_implicit()`](Self::strings_implicit()), using only sections that pass `filter`.
    pub fn strings_implicit_filter(
        &self,
        key: impl AsKey,
        filter: impl FnMut(&Metadata) -> bool,
    ) -> Option<Vec<Option<BString>>> {
        let key = key.try_as_key()?;
        self.strings_implicit_filter_by(key.section_name, key.subsection_name, key.value_name, filter)
    }

    /// Like [`strings_implicit_filter()`](Self::strings_implicit_filter()), but given individual key components.
    ///
    /// If `subsection_name` is `None`, only sections without a subsection match.
    pub fn strings_implicit_filter_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
        mut filter: impl FnMut(&Metadata) -> bool,
    ) -> Option<Vec<Option<BString>>> {
        let section_ids = self
            .section_ids_by_name_and_subname(section_name.as_ref(), subsection_name.as_bstr_opt())
            .ok()?;
        let value_name = value_name.as_ref();
        let mut values = Vec::new();
        for section_id in section_ids {
            let section = self.sections.get(&section_id).expect("known section id");
            if filter(section.meta()) {
                values.extend(section.body.values_implicit_in(&self.backing, value_name));
            }
        }
        (!values.is_empty()).then_some(values)
    }

    /// Like [`integers()`](File::integers()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn integers(&self, key: impl AsKey) -> Result<Option<Vec<i64>>> {
        self.integers_filter(key, |_| true)
    }

    /// Similar to [`values_by(…)`](File::values_by()) but returning integers if at least one of them was found
    /// and if none of them overflows.
    pub fn integers_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
    ) -> Result<Option<Vec<i64>>> {
        self.integers_filter_by(section_name, subsection_name, value_name, |_| true)
    }

    /// Like [`integers_filter_by()`](File::integers_filter_by()), but suitable for statically known `key`s like `remote.origin.url`.
    pub fn integers_filter(&self, key: impl AsKey, filter: impl FnMut(&Metadata) -> bool) -> Result<Option<Vec<i64>>> {
        let Some(key) = key.try_as_key() else {
            return Ok(None);
        };
        self.integers_filter_by(key.section_name, key.subsection_name, key.value_name, filter)
    }

    /// Similar to [`integers_by(…)`](File::integers_by()) but all integers are in sections that passed `filter`
    /// and that are not overflowing.
    /// Invalid or overflowing values include their bytes as `input` [metadata](gix_error::Error::metadata()).
    pub fn integers_filter_by(
        &self,
        section_name: impl AsRef<str>,
        subsection_name: impl AsBStrOpt,
        value_name: impl AsRef<str>,
        filter: impl FnMut(&Metadata) -> bool,
    ) -> Result<Option<Vec<i64>>> {
        let Some(values) = self
            .raw_values_filter_by(section_name, subsection_name, value_name, filter)
            .ok()
        else {
            return Ok(None);
        };
        values
            .into_iter()
            .map(crate::Integer::from_bytes)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map(Some)
    }
}
