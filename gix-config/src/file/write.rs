use bstr::{BStr, BString, ByteSlice};

use crate::{File, file::SectionRef, parse::Event};

impl File {
    /// Serialize this type into a `BString` for convenience.
    ///
    /// Note that `to_string()` can also be used, but might not be lossless.
    #[must_use]
    pub fn to_bstring(&self) -> BString {
        let mut buf = Vec::new();
        self.write_to(&mut buf).expect("io error impossible");
        buf.into()
    }

    /// Stream ourselves to the given `out` in order to reproduce this file mostly losslessly
    /// as it was parsed, while writing only sections for which `filter` returns true.
    /// The filter is called once per section, in file order.
    /// Insert line endings as needed to preserve section boundaries.
    pub fn write_to_filter(
        &self,
        out: &mut dyn std::io::Write,
        filter: impl FnMut(&SectionRef<'_>) -> bool,
    ) -> std::io::Result<()> {
        self.write_to_filter_with(out, filter, |_, _| Ok(()))
    }

    /// Write sections accepted by `filter` to `out` as in [`Self::write_to_filter`].
    /// Call `before_section` at the start of a fresh line before each emitted header.
    /// Any text the callback writes must end with a newline.
    pub fn write_to_filter_with<'a>(
        &'a self,
        mut out: &mut dyn std::io::Write,
        mut filter: impl FnMut(&SectionRef<'a>) -> bool,
        mut before_section: impl FnMut(&SectionRef<'a>, &mut dyn std::io::Write) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let nl = self.detect_newline_style();

        for event in self.frontmatter_events.as_ref() {
            event.write_to_in(&self.backing, &mut out)?;
        }

        let mut separator_newlines = newlines_needed(&self.frontmatter_events, &self.backing);
        let mut ended_with_newline = true;
        for section_id in &self.section_order {
            let section_data = self.sections.get(section_id).expect("known section-id");
            let section = SectionRef::from_data(section_data, &self.backing);
            if !filter(&section) {
                continue;
            }
            for _ in 0..separator_newlines {
                out.write_all(nl)?;
            }
            before_section(&section, &mut *out)?;
            section.write_to(&mut *out)?;

            let body = section_data.body.0.as_ref();
            ended_with_newline = ends_with_newline(body, &self.backing, nl, false);
            // An escaped newline can end the file, but the next header or comment needs an unescaped one.
            separator_newlines = usize::from(!ended_with_newline || newlines_needed(body, &self.backing) != 0);
            if let Some(post_matter) = self.frontmatter_post_section.get(section_id) {
                if separator_newlines != 0 {
                    out.write_all(nl)?;
                }
                for event in post_matter {
                    event.write_to_in(&self.backing, &mut out)?;
                }
                ended_with_newline = ends_with_newline(post_matter, &self.backing, nl, ended_with_newline);
                separator_newlines = usize::from(!ended_with_newline);
            }
        }

        if !ended_with_newline {
            out.write_all(nl)?;
        }

        Ok(())
    }

    /// Stream ourselves to the given `out`, in order to reproduce this file mostly losslessly
    /// as it was parsed.
    pub fn write_to(&self, out: &mut dyn std::io::Write) -> std::io::Result<()> {
        self.write_to_filter(out, |_| true)
    }
}

/// Count the newlines to append to these events before writing another item.
pub(crate) fn newlines_needed(events: &[Event], backing: &[u8]) -> usize {
    let mut tail = events.iter().rev().skip_while(|event| {
        matches!(event, Event::Whitespace(_))
            || matches!(event, Event::ValueDone(span) if span.as_slice_in(backing).is_empty())
    });
    // A continued value may end at EOF, so the next line needs its own unescaped newline.
    match tail.next() {
        Some(Event::Newline(_)) => usize::from(matches!(tail.next(), Some(Event::ValueNotDone(_)))),
        Some(Event::ValueNotDone(_)) => 2,
        _ => usize::from(!events.is_empty()),
    }
}

pub(crate) fn ends_with_newline(
    e: &[crate::parse::Event],
    backing: &[u8],
    nl: impl AsRef<[u8]>,
    default: bool,
) -> bool {
    if e.is_empty() {
        return default;
    }
    e.iter()
        .rev()
        .take_while(|e| e.to_bstr_lossy_in(backing).iter().all(u8::is_ascii_whitespace))
        .find_map(|e| e.to_bstr_lossy_in(backing).contains_str(nl.as_ref()).then_some(true))
        .unwrap_or(false)
}

pub(crate) fn extract_newline<'a>(e: &'a Event, backing: &'a [u8]) -> Option<&'a BStr> {
    Some(match e {
        Event::Newline(b) => {
            let nl = b.as_slice_in(backing);

            // Newlines are parsed consecutively, be sure we only take the smallest possible variant
            if nl.contains(&b'\r') {
                "\r\n".into()
            } else {
                "\n".into()
            }
        }
        _ => return None,
    })
}

pub(crate) fn platform_newline() -> &'static BStr {
    if cfg!(windows) { "\r\n" } else { "\n" }.into()
}
