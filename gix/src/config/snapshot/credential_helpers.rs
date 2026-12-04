use crate::{Result, config::Snapshot};

impl Snapshot<'_> {
    /// Returns the configuration for all git-credential helpers from trusted configuration that apply
    /// to the given `url` along with an action preconfigured to invoke the cascade with.
    /// For details, please see [this function](function::credential_helpers).
    pub fn credential_helpers(
        &self,
        url: gix_url::Url,
    ) -> Result<(
        gix_credentials::helper::Cascade,
        gix_credentials::helper::Action,
        gix_prompt::Options,
    )> {
        let repo = self.repo;
        function::credential_helpers(
            url,
            &repo.config.resolved,
            repo.config.lenient_config,
            &mut repo.filter_config_section(),
            repo.config.environment,
            false,
        )
    }
}

pub(super) mod function {
    use gix_error::ResultExt;

    use crate::{
        Result,
        bstr::{ByteSlice, ByteVec},
        config::{
            cache::util::ApplyLeniency,
            tree::{Core, Credential, credential, gitoxide::Credentials},
        },
    };

    /// Returns the configuration for all git-credential helpers from trusted configuration that apply
    /// to the given `url` along with an action preconfigured to invoke the cascade with to retrieve it.
    /// This includes `url` which may be altered to contain a user-name as configured.
    ///
    /// These can be invoked to obtain credentials. Note that the `url` is expected to be the one used
    /// to connect to a remote, and thus should already have passed the url-rewrite engine.
    ///
    /// * `config`
    ///     - the configuration to obtain credential helper configuration from.
    /// * `is_lenient_config`
    ///     - if `true`, minor configuration errors will be ignored.
    /// * `filter`
    ///     - A way to choose which sections in `config` can be trusted. This is important as we will execute programs
    ///       from the paths contained within.
    /// * `environment`
    ///     - Determines how environment variables can be used.
    ///     - Actually used are `GIT_*` and `SSH_*` environment variables to configure git prompting capabilities.
    /// * `use_http_path`
    ///     - Typically, this should be false to let the `url` configuration decide if the value should be enabled.
    ///     - If `false`, credentials are effectively per host.
    ///
    /// # Deviation
    ///
    /// - Invalid urls can't be used to obtain credential helpers as they are rejected early when creating a valid `url` here.
    /// - Parsed urls will automatically drop the port if it's the default, i.e. `http://host:80` becomes `http://host` when parsed.
    ///   This affects the prompt provided to the user, so that git will use the verbatim url, whereas we use `http://host`.
    /// - Upper-case schemes and upper-case HTTP/HTTPS hosts are lower-cased automatically when parsing into a url, so
    ///   prompts can differ compared to git. Non-HTTP hosts keep their written case. Credential matching folds host
    ///   case during URL normalization and compares hosts literally when the configured authority requires fallback.
    /// - A **difference in prompt might affect the matching of getting existing stored credentials**, and it's a question of this being
    ///   a feature or a bug.
    // TODO: when dealing with `http.*.*` configuration, generalize this algorithm as needed and support precedence.
    pub fn credential_helpers(
        mut url: gix_url::Url,
        config: &gix_config::File,
        is_lenient_config: bool,
        mut filter: impl FnMut(&gix_config::file::Metadata) -> bool,
        environment: crate::open::permissions::Environment,
        mut use_http_path: bool,
    ) -> Result<(
        gix_credentials::helper::Cascade,
        gix_credentials::helper::Action,
        gix_prompt::Options,
    )> {
        let mut programs = Vec::new();
        let mut context_options = gix_credentials::protocol::ContextOptions::default();
        // Git lets configuration override an explicit but empty URL username.
        let url_username_takes_precedence = url.user().is_some_and(|user| !user.is_empty());
        normalize(&mut url);

        if let Some(credential_sections) = config.sections_by_name_and_filter("credential", &mut filter) {
            for section in credential_sections {
                let section = match section.header().subsection_name() {
                    Some(pattern) => parse_pattern(pattern).and_then(|(mut pattern, host_normalizes)| {
                        normalize(&mut pattern);
                        let is_http = matches!(pattern.scheme, gix_url::Scheme::Https | gix_url::Scheme::Http);
                        let scheme = &pattern.scheme;
                        let host = pattern.host();
                        let ports = if is_http {
                            (pattern.port_or_default(), url.port_or_default())
                        } else {
                            (pattern.port, url.port)
                        };
                        let path = (!(is_http && pattern.path_is_root())).then_some(&pattern.path);

                        if path.is_some_and(|path| path != &url.path) {
                            return None;
                        }
                        if pattern.user().is_some() && pattern.user() != url.user() {
                            return None;
                        }
                        (scheme == &url.scheme && host_matches(host, url.host(), host_normalizes) && ports.0 == ports.1)
                            .then_some((
                                section,
                                &credential::UrlParameter::HELPER,
                                &credential::UrlParameter::USERNAME,
                                &credential::UrlParameter::USE_HTTP_PATH,
                                &credential::UrlParameter::PROTECT_PROTOCOL,
                            ))
                    }),
                    None => Some((
                        section,
                        &Credential::HELPER,
                        &Credential::USERNAME,
                        &Credential::USE_HTTP_PATH,
                        &Credential::PROTECT_PROTOCOL,
                    )),
                };
                if let Some((section, helper_key, username_key, use_http_path_key, protect_protocol_key)) = section {
                    for value in section.values(helper_key.name) {
                        if value.is_empty() {
                            programs.clear();
                        } else {
                            programs.push(gix_credentials::Program::from_custom_definition(value)?);
                        }
                    }
                    if let Some(Some(user)) = (!url_username_takes_precedence).then(|| {
                        section.value(username_key.name).and_then(|n| {
                            let n: Vec<_> = n.into();
                            n.into_string().ok()
                        })
                    }) {
                        url.set_user(Some(user));
                    }
                    if let Some(toggle) = section
                        .value(use_http_path_key.name)
                        .map(|val| {
                            gix_config::Boolean::try_from(val)
                                .or_raise(|| {
                                    gix_error::validation(format!(
                                        "Could not parse 'useHttpPath' key in section {}",
                                        section.header().to_bstring()
                                    ))
                                })
                                .map(|b| b.0)
                        })
                        .transpose()?
                    {
                        use_http_path = toggle;
                    }
                    if let Some(toggle) = section
                        .value(protect_protocol_key.name)
                        .map(|value| {
                            protect_protocol_key
                                .enrich_error(gix_config::Boolean::try_from(value).map(|value| Some(value.0)))
                        })
                        .transpose()?
                        .flatten()
                    {
                        context_options.protect_protocol = toggle;
                    }
                }
            }
        }

        let allow_git_env = environment.git_prefix.is_allowed();
        let allow_ssh_env = environment.ssh_prefix.is_allowed();
        let prompt_options = gix_prompt::Options {
            askpass: crate::config::cache::access::trusted_file_path(
                config,
                Core::ASKPASS,
                &mut filter,
                true, // An empty core.askpass is allowed even with strict configuration.
                environment,
            )
            .or_raise(|| gix_error::message("core.askpass could not be read"))?,
            mode: Credentials::TERMINAL_PROMPT
                .enrich_error(config.boolean(Credentials::TERMINAL_PROMPT))
                .with_leniency(is_lenient_config)?
                .and_then(|val| (!val).then_some(gix_prompt::Mode::Disable))
                .unwrap_or_default(),
        }
        .apply_environment(allow_git_env, allow_ssh_env, false /* terminal prompt */);
        let context = gix_credentials::protocol::Context::from_url(url.to_bstring(), context_options);
        let action = gix_credentials::helper::Action::Get(context);
        Ok((
            gix_credentials::helper::Cascade {
                programs,
                use_http_path,
                context_options,
                // The default ssh implementation uses binaries that do their own auth, so our passwords aren't used.
                query_user_only: url.scheme == gix_url::Scheme::Ssh,
                stderr: Credentials::HELPER_STDERR
                    .enrich_error(config.boolean(Credentials::HELPER_STDERR))
                    .with_leniency(is_lenient_config)?
                    .unwrap_or(true),
            },
            action,
            prompt_options,
        ))
    }

    fn host_matches(pattern: Option<&str>, host: Option<&str>, pattern_normalizes: bool) -> bool {
        if !pattern_normalizes {
            return pattern == host;
        }
        match (pattern, host) {
            (Some(pattern), Some(host)) => {
                // Git's credential formatter escapes other host bytes, and `url_normalize_1()` rejects host escapes.
                if !host.bytes().all(is_unescaped_credential_host_byte) {
                    return false;
                }
                let lfields = pattern.split('.');
                let rfields = host.split('.');
                if lfields.clone().count() != rfields.clone().count() {
                    return false;
                }
                lfields.zip(rfields).all(|(pat, value)| {
                    gix_glob::wildmatch(pat.into(), value.into(), gix_glob::wildmatch::Mode::IGNORE_CASE)
                })
            }
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        }
    }

    fn is_unescaped_credential_host_byte(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':' | b'[' | b']')
    }

    fn normalize(url: &mut gix_url::Url) {
        // Transport dispatch is case-sensitive, but Git's credential URL matcher follows URL semantics.
        url.scheme = match &url.scheme {
            gix_url::Scheme::HelperUrl(name) if name.eq_ignore_ascii_case("http") => gix_url::Scheme::Http,
            gix_url::Scheme::HelperUrl(name) if name.eq_ignore_ascii_case("https") => gix_url::Scheme::Https,
            scheme => scheme.clone(),
        };
        if matches!(url.scheme, gix_url::Scheme::Http | gix_url::Scheme::Https) && url.path.is_empty() {
            url.path = "/".into();
        }
        if !url.path_is_root() && url.path.ends_with(b"/") {
            url.path.pop();
        }
    }

    fn parse_pattern(pattern: &crate::bstr::BStr) -> Option<(gix_url::Url, bool)> {
        let mut pattern = pattern.to_owned();
        let host_normalizes = if let Some(scheme_end) = pattern.find("://") {
            let scheme = &mut pattern[..scheme_end];
            if scheme.eq_ignore_ascii_case(b"http") || scheme.eq_ignore_ascii_case(b"https") {
                // Transport dispatch is case-sensitive, but Git's credential URL matcher follows URL semantics.
                scheme.make_ascii_lowercase();
            }
            let authority = pattern[scheme_end + 3..]
                .split(|byte| matches!(byte, b'/' | b'?' | b'#'))
                .next()
                .unwrap_or_default();
            let host_and_port = authority.rsplit(|byte| *byte == b'@').next().unwrap_or_default();
            // Git checks the configured authority before the fallback parser decodes host escapes.
            host_and_port
                .iter()
                .all(|&byte| is_unescaped_credential_host_byte(byte) || matches!(byte, b'_' | b'*'))
        } else {
            false
        };
        gix_url::parse(pattern).ok().map(|url| (url, host_normalizes))
    }
}
