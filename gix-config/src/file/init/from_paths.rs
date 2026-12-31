use gix_error::Result;
use std::collections::BTreeSet;

use crate::{
    File,
    file::{Metadata, includes, init::Options},
};

/// Instantiation from one or more paths
impl File {
    /// Load the single file at `path` with `source` without following include directives.
    ///
    /// Note that the path will be checked for ownership to derive trust.
    pub fn from_path_no_includes(path: std::path::PathBuf, source: crate::Source) -> Result<Self> {
        use gix_error::{ResultExt, message};
        let trust = gix_sec::Trust::from_path_ownership(&path).or_raise(|| {
            message!(
                "The configuration file at \"{}\" could not be inspected",
                path.display()
            )
        })?;

        let mut buf = Vec::new();
        let mut file = std::fs::File::open(&path)
            .or_raise(|| message!("The configuration file at \"{}\" could not be read", path.display()))?;
        std::io::copy(&mut file, &mut buf)
            .or_raise(|| message!("The configuration file at \"{}\" could not be read", path.display()))?;

        File::from_bytes_owned(
            &mut buf,
            Metadata::from(source).at(path).with(trust),
            Default::default(),
        )
        .or_raise(|| message("Could not initialize configuration from a path"))
    }

    /// Constructs a `git-config` file from `path_meta`, skipping metadata without a path.
    /// Returns `Ok(None)` if there was not a single input path provided, which is a possibility due to
    /// [`Metadata::path`] being an `Option`.
    /// `options` controls parsing and include resolution. Remote URL conditions can look ahead across all loaded files.
    /// Relative inputs are opened against `options.includes.conditional.current_dir` when supplied, otherwise
    /// as given. Relative inputs used as bases for include resolution require that working directory.
    /// If an input path doesn't exist, the entire operation will abort. See [`from_paths_metadata_buf()`][Self::from_paths_metadata_buf()]
    /// for a more powerful version of this method.
    pub fn from_paths_metadata(
        path_meta: impl IntoIterator<Item = impl Into<Metadata>>,
        options: Options<'_>,
    ) -> Result<Option<Self>> {
        let mut buf = Vec::with_capacity(512);
        let err_on_nonexisting_paths = true;
        Self::from_paths_metadata_buf(
            &mut path_meta.into_iter().map(Into::into),
            &mut buf,
            err_on_nonexisting_paths,
            options,
        )
    }

    /// Like [`from_paths_metadata()`][Self::from_paths_metadata()], but will use `buf` to temporarily store the config file
    /// contents for parsing instead of allocating an own buffer.
    ///
    /// `path_meta` supplies the paths to load and `options` controls parsing and include resolution.
    /// If `err_on_non_existing_paths` is false, skip missing paths.
    pub fn from_paths_metadata_buf(
        path_meta: &mut dyn Iterator<Item = Metadata>,
        buf: &mut Vec<u8>,
        err_on_non_existing_paths: bool,
        options: Options<'_>,
    ) -> Result<Option<Self>> {
        use gix_error::{ErrorExt, ResultExt, message};
        let mut target = None;
        let mut seen = BTreeSet::default();
        for (path, mut meta) in path_meta.filter_map(|mut meta| meta.path.take().map(|p| (p, meta))) {
            let path = match options.includes.conditional.current_dir {
                Some(cwd) => includes::anchor_config_path(path, Some(cwd))?,
                None => path,
            };
            if !seen.insert(path.clone()) {
                continue;
            }

            buf.clear();
            match std::io::copy(
                &mut match std::fs::File::open(&path) {
                    Ok(f) => f,
                    Err(err) if !err_on_non_existing_paths && err.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(err) => {
                        let err = err.and_raise(message!(
                            "The configuration file at \"{}\" could not be read",
                            path.display()
                        ));
                        if options.ignore_io_errors {
                            gix_trace::warn!("ignoring: {err:#?}");
                            continue;
                        } else {
                            return Err(err);
                        }
                    }
                },
                buf,
            ) {
                Ok(_) => {}
                Err(err) => {
                    let err = err.and_raise(message!(
                        "The configuration file at \"{}\" could not be read",
                        path.display()
                    ));
                    if options.ignore_io_errors {
                        gix_trace::warn!("ignoring: {err:#?}");
                        buf.clear();
                    } else {
                        return Err(err);
                    }
                }
            }
            meta.path = Some(path);

            let config = Self::from_bytes_no_includes(buf, meta, options)
                .or_raise(|| message("Could not initialize configuration from a path"))?;
            match &mut target {
                None => {
                    target = Some(config);
                }
                Some(target) => {
                    target.append(config)?;
                }
            }
        }
        if let Some(config) = target.as_mut() {
            includes::resolve(config, buf, options)
                .or_raise(|| message("Could not resolve configuration includes"))
                .or_raise(|| message("Could not initialize configuration from a path"))?;
        }
        Ok(target)
    }
}
