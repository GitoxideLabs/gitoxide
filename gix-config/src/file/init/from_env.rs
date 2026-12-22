use bstr::ByteSlice;
use gix_error::Result;

use crate::{File, KeyRef, file, file::init};

/// Instantiation from environment variables
impl File {
    /// Generates a config from `GIT_CONFIG_*` environment variables.
    /// Returns `Ok(None)` if `GIT_CONFIG_COUNT` is unset, empty, or zero.
    /// See [`git-config`'s documentation] for more information on the environment variables in question.
    ///
    /// With `options` configured, it's possible to resolve `include.path` or `includeIf.<condition>.path` directives as well.
    /// Integer parsing failures for `GIT_CONFIG_COUNT` and key parsing failures for `GIT_CONFIG_KEY_*` include their
    /// bytes as `input`
    /// [metadata](gix_error::Error::metadata()).
    ///
    /// [`git-config`'s documentation]: https://git-scm.com/docs/git-config#Documentation/git-config.txt-GITCONFIGCOUNT
    pub fn from_env(options: init::Options<'_>) -> Result<Option<File>> {
        use gix_error::{OptionExt, ResultExt, message, not_found, validation};
        use std::env;
        let count: usize = match env::var("GIT_CONFIG_COUNT") {
            Ok(v) if !v.is_empty() => v
                .parse::<usize>()
                .or_raise(|| validation("GIT_CONFIG_COUNT was not a positive integer").with_input(v.into_bytes()))?,
            Ok(_) | Err(_) => return Ok(None),
        };

        if count == 0 {
            return Ok(None);
        }

        let meta = file::Metadata {
            path: None,
            source: crate::Source::Env,
            level: 0,
            trust: gix_sec::Trust::Full,
        };
        let mut config = File::new(meta);
        for i in 0..count {
            let key = gix_path::os_string_into_bstring(
                env::var_os(format!("GIT_CONFIG_KEY_{i}"))
                    .ok_or_raise(|| not_found(format!("GIT_CONFIG_KEY_{i} was not set")))?,
            )
            .or_raise(|| validation(format!("Configuration key at index {i} contained illformed UTF-8")))?;
            let value = env::var_os(format!("GIT_CONFIG_VALUE_{i}"))
                .ok_or_raise(|| not_found(format!("GIT_CONFIG_VALUE_{i} was not set")))?;
            let key = KeyRef::parse_unvalidated(key.as_ref()).ok_or_raise(|| {
                validation(format!("GIT_CONFIG_KEY_{i} was set to an invalid value")).with_input(key.as_bstr())
            })?;

            let same_section = config.section_order.last().copied().filter(|id| {
                let header = &config.sections[id].header;
                header
                    .name
                    .as_bstr_in(&config.backing)
                    .eq_ignore_ascii_case(key.section_name.as_bytes())
                    && header.subsection_name(&config.backing) == key.subsection_name
            });
            let mut section = match same_section {
                Some(id) => config
                    .section_mut_from_id(id, config.detect_newline_style_smallvec())
                    .expect("last section exists"),
                None => config.new_section(key.section_name, key.subsection_name.map(ToOwned::to_owned))?,
            };
            section.push(
                key.value_name,
                Some(
                    gix_path::os_str_into_bstr(&value)
                        .or_raise(|| validation(format!("Configuration value at index {i} contained illformed UTF-8")))?
                        .as_bytes()
                        .into(),
                ),
            )?;
        }

        let mut buf = Vec::new();
        init::includes::resolve(&mut config, &mut buf, options)
            .or_raise(|| message("Could not resolve includes in environment configuration"))?;
        Ok(Some(config))
    }
}
