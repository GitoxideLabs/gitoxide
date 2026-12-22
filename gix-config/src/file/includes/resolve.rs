use std::{io::ErrorKind, path::Path};

use bstr::{BStr, BString, ByteSlice};
use gix_error::{ErrorExt, OptionExt, Result, ResultExt, bail, message, validation};
use gix_parallel::OwnShared;

use super::{include_condition_match, resolve_path, split_after_directive};
use crate::{
    File, file,
    file::{Metadata, SectionId, init},
};

pub(super) struct Resolver<'options, 'scratch> {
    pub options: init::Options<'options>,
    pub buf: &'scratch mut Vec<u8>,
    pub observe: &'scratch mut dyn FnMut(&Path),
    pub remote_urls: Option<Vec<BString>>,
    pub hostname: Option<Result<BString>>,
}

impl Resolver<'_, '_> {
    pub(super) fn resolve(&mut self, config: &mut File, root: Option<&File>, depth: u8) -> Result {
        let root = root.unwrap_or(config);
        let mut insertions = Vec::new();
        self.visit_includes(config, Some(root), depth, |this, id, value_end, mut included, _| {
            this.resolve(&mut included, Some(root), depth + 1)?;
            if !included.section_order.is_empty() || !included.frontmatter_events.is_empty() {
                insertions.push((id, value_end, included));
            }
            Ok(())
        })?;

        let mut insertions = insertions.into_iter().peekable();
        while let Some((id, _, _)) = insertions.peek() {
            let id = *id;
            let in_section = std::iter::from_fn(|| insertions.next_if(|(next, _, _)| *next == id));
            insert_into_section(config, id, in_section)?;
        }
        Ok(())
    }

    fn collect_remote_urls(&mut self, config: &File, depth: u8, forbid_urls: bool, urls: &mut Vec<BString>) -> Result {
        if let Some(sections) = config.sections_by_name("remote") {
            for section in sections.filter(|section| section.header().subsection_name().is_some()) {
                if forbid_urls && section.body().contains_value_name("url") {
                    bail!(validation(format!(
                        "Conditional includes cannot define remote URLs while resolving hasconfig: {}",
                        section
                            .meta()
                            .path
                            .as_deref()
                            .map_or_else(|| "configuration".into(), |path| path.display().to_string())
                    )));
                }
                urls.extend(section.body_data().values_implicit_in(&config.backing, "url").flatten());
            }
        }
        self.visit_includes(config, None, depth, |this, _, _, included, conditional| {
            this.collect_remote_urls(&included, depth + 1, forbid_urls || conditional, urls)
        })
    }

    /// With no `root`, follow every `hasconfig` branch for URL validation without observing its paths.
    fn visit_includes(
        &mut self,
        config: &File,
        root: Option<&File>,
        depth: u8,
        mut visit: impl FnMut(&mut Self, SectionId, usize, File, bool) -> Result,
    ) -> Result {
        if depth == self.options.includes.max_depth && !self.options.includes.err_on_max_depth_exceeded {
            return Ok(());
        }
        for &id in &config.section_order {
            let section = &config.sections[&id];
            let header = &section.header;
            let name = header.name.as_bstr_in(&config.backing);
            let subsection = header.subsection_name(&config.backing);
            let conditional = name.eq_ignore_ascii_case(b"includeIf");
            if conditional && let Some(condition) = subsection {
                if section.body.num_values() == 0
                    || !self.condition_matches(condition, section.meta.path.as_deref(), root)?
                {
                    continue;
                }
            } else if !name.eq_ignore_ascii_case(b"include") || subsection.is_some() {
                continue;
            }

            for (value_end, path) in section.body.values_with_end_in(&config.backing, "path") {
                if let Some(included) = self.read_include(path, &section.meta, depth, root.is_some())? {
                    visit(self, id, value_end, included, conditional)?;
                }
            }
        }
        Ok(())
    }

    fn condition_matches(&mut self, condition: &BStr, path: Option<&Path>, root: Option<&File>) -> Result<bool> {
        let Some(glob) = condition.strip_prefix(b"hasconfig:remote.*.url:") else {
            return include_condition_match(condition, path, self.options.includes, &mut self.hostname);
        };
        let Some(root) = root else { return Ok(true) };
        if self.remote_urls.is_none() {
            let mut urls = Vec::new();
            self.collect_remote_urls(root, 0, false, &mut urls)?;
            self.remote_urls = Some(urls);
        }
        Ok(self.remote_urls.iter().flatten().any(|url| {
            gix_glob::wildmatch(
                glob.as_bstr(),
                url.as_ref(),
                gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
            )
        }))
    }

    fn read_include(
        &mut self,
        path: Option<BString>,
        meta: &Metadata,
        depth: u8,
        observe: bool,
    ) -> Result<Option<File>> {
        let path = crate::Path::from(path.ok_or_raise(|| validation("Missing value for include path"))?);
        let Some(config_path) = resolve_path(path, meta.path.as_deref(), self.options.includes)? else {
            return Ok(None);
        };
        if observe {
            (self.observe)(&config_path);
        }
        match std::fs::metadata(&config_path) {
            Ok(meta) if meta.is_file() => {}
            Ok(meta) if meta.is_dir() => bail!(validation(format!(
                "Included configuration is a directory: {}",
                config_path.display()
            ))),
            Ok(_) => return Ok(None),
            Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(None),
            Err(_) if self.options.ignore_io_errors => return Ok(None),
            Err(err) => {
                return Err(err.and_raise(message!(
                    "Could not inspect included configuration at {}",
                    config_path.display()
                )));
            }
        }
        if depth == self.options.includes.max_depth {
            bail!(validation(format!(
                "The maximum allowed length {} of the file include chain built by following nested resolve_includes is exceeded",
                self.options.includes.max_depth
            )));
        }
        self.buf.clear();
        if let Err(err) = std::fs::File::open(&config_path).and_then(|mut file| std::io::copy(&mut file, self.buf)) {
            if self.options.ignore_io_errors {
                return Ok(None);
            }
            return Err(err.and_raise(message!(
                "Could not read included configuration file at {}",
                config_path.display()
            )));
        }
        let config_meta = Metadata {
            path: Some(config_path),
            trust: meta.trust,
            level: meta.level + 1,
            source: meta.source,
        };
        File::from_bytes_no_includes(self.buf, config_meta, self.options)
            .map(Some)
            .or_raise(|| message("Could not parse included configuration file"))
    }
}

fn insert_into_section(
    config: &mut File,
    mut id: SectionId,
    inserts: impl Iterator<Item = (SectionId, usize, File)>,
) -> Result {
    let section = config.sections.get_mut(&id).expect("include section is present");
    let mut events = std::mem::take(&mut section.body.0).into_iter();
    let meta = OwnShared::clone(&section.meta);
    let mut consumed_events = 0;
    let result = (|| {
        for (_, value_end, included) in inserts {
            let anchor = id;
            if !included.section_order.is_empty()
                && let Some(split_at) = split_after_directive(events.as_slice(), value_end - consumed_events)
            {
                let section = config.sections.get_mut(&anchor).expect("include section is present");
                section.body.0.extend(events.by_ref().take(split_at));
                let continuation = file::SectionData {
                    header: section.header.clone(),
                    body: Default::default(),
                    meta: OwnShared::clone(&meta),
                    id: anchor,
                };
                id = config.insert_section_after(continuation, anchor);
                if let Some(postmatter) = config.frontmatter_post_section.remove(&anchor) {
                    config.frontmatter_post_section.insert(id, postmatter);
                }
                consumed_events += split_at;
            }
            config
                .append_or_insert(included, Some(anchor))
                .or_raise(|| message("Could not append included configuration"))?;
        }
        Ok(())
    })();
    config
        .sections
        .get_mut(&id)
        .expect("include section is present")
        .body
        .0
        .extend(events);
    result
}
