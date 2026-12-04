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
    use gix_credentials::protocol::Context;
    use gix_error::ResultExt;
    use gix_url::matching;

    use crate::{
        Result,
        bstr::{BStr, ByteSlice, ByteVec},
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
    /// - Credential prompts omit explicit default ports, such as `:80` in `http://host:80`, which Git can retain.
    /// - The transport URL parser lowercases DNS-like HTTP(S) hosts, and the credential action canonicalizes HTTP(S)
    ///   scheme names, so prompts can differ from Git. Matching configuration is separate: only patterns that can
    ///   be normalized for URL matching use case-insensitive scheme and host comparisons.
    /// - A **difference in prompt might affect the matching of getting existing stored credentials**, and it's a question of this being
    ///   a feature or a bug.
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

        if let Some(credential_sections) = config.sections_by_name_and_filter("credential", &mut filter) {
            let lookup = normalized_lookup_url(&url);
            for section in credential_sections {
                let section = match section.header().subsection_name() {
                    Some(pattern) => {
                        let matches = match matching::Pattern::parse(pattern) {
                            Ok(pattern) => lookup.as_ref().is_some_and(|url| pattern.matches(url)),
                            Err(_) => matches_literal_url(pattern, &url),
                        };
                        matches.then_some((
                            section,
                            &credential::UrlParameter::HELPER,
                            &credential::UrlParameter::USERNAME,
                            &credential::UrlParameter::USE_HTTP_PATH,
                            &credential::UrlParameter::PROTECT_PROTOCOL,
                        ))
                    }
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
        normalize_action_url(&mut url);
        let context = Context::from_url(url.to_bstring(), context_options);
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

    fn normalized_lookup_url(url: &gix_url::Url) -> Option<matching::Url> {
        // Git normalizes the URL reconstructed from credential fields, not the transport spelling. In particular,
        // that formatter escapes host characters such as underscores, which a raw configuration pattern may contain.
        let context = Context {
            protocol: Some(url.scheme.as_str().to_owned()),
            host: url.host().map(|host| match url.port {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            }),
            username: url.user().filter(|user| !user.is_empty()).map(ToOwned::to_owned),
            path: Some(url.path.trim_with(|b| b == '/').into()),
            ..Default::default()
        };
        matching::Url::parse(context.to_url()?).ok()
    }

    fn matches_literal_url(pattern: &BStr, url: &gix_url::Url) -> bool {
        // Keep the existing transport-URL fallback, including local paths, for non-normalizable patterns.
        let Ok(pattern) = gix_url::parse(pattern) else {
            return false;
        };
        pattern.scheme == url.scheme
            && pattern.host() == url.host()
            && pattern.port == url.port
            && pattern.user().is_none_or(|user| Some(user) == url.user())
            && ((matches!(pattern.scheme, gix_url::Scheme::Http | gix_url::Scheme::Https) && pattern.path_is_root())
                || trim_trailing_slash(&pattern.path) == trim_trailing_slash(&url.path))
    }

    fn trim_trailing_slash(path: &[u8]) -> &[u8] {
        if path == b"/" {
            path
        } else {
            path.strip_suffix(b"/").unwrap_or(path)
        }
    }

    fn normalize_action_url(url: &mut gix_url::Url) {
        // Credential actions use HTTP(S) syntax even for an uppercase scheme in the input.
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
}
