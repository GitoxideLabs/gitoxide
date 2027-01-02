use crate::{Result, bstr::BStr, config::Snapshot};

impl Snapshot<'_> {
    /// Returns the configuration for all git-credential helpers from trusted configuration that apply
    /// to the given `url` along with an action preconfigured to invoke the cascade with.
    /// Pass the original URL bytes for matching. For details, see [`crate::config::credential_helpers()`].
    pub fn credential_helpers(
        &self,
        url: &BStr,
    ) -> Result<(
        gix_credentials::helper::Cascade,
        gix_credentials::helper::Action,
        gix_prompt::Options,
    )> {
        let repo = self.repo;
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut outcome = function::credential_helpers(
            url,
            &repo.config.resolved,
            repo.config.lenient_config,
            repo.filter_config_section(),
            repo.config.environment,
            false,
        )?;
        #[cfg(unix)]
        if let Some(command) = repo.options.credential_cache_daemon.as_deref() {
            for program in &mut outcome.0.programs {
                program.cache_daemon = Some(command.clone());
            }
        }
        Ok(outcome)
    }
}

pub(super) mod function {
    use gix_credentials::{config::UrlMatcher, protocol::Context};
    use gix_error::ResultExt;

    use crate::{
        Result,
        bstr::{BStr, ByteVec},
        config::{
            cache::util::ApplyLeniency,
            tree::{Core, Credential, CredentialStore, credential, gitoxide::Credentials},
        },
    };

    /// Returns the configuration for all git-credential helpers from trusted configuration that apply
    /// to the given `original_url` along with an action preconfigured to invoke the cascade with to retrieve it.
    /// The action includes the URL, which may be altered to contain a user-name as configured.
    ///
    /// Pass the original URL bytes as used to connect to the remote, after URL rewriting. Literal matches
    /// against partial URL patterns can distinguish host case and port spelling. The URL is still parsed
    /// for the action and for matching local paths, SCP-like locations, and `helper::address` inputs.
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
    ///     - Typically, this should be false to let the URL configuration decide if the value should be enabled.
    ///     - If `false`, credentials are effectively per host.
    ///
    /// # Deviation
    ///
    /// - URLs that the transport URL parser rejects, either as provided or after HTTP(S) action normalization,
    ///   can't be used to obtain credential helpers.
    /// - Credential prompts omit explicit default ports, such as `:80` in `http://host:80`, which Git can retain.
    /// - The transport URL parser lowercases DNS-like HTTP(S) hosts, and the credential action canonicalizes HTTP(S)
    ///   scheme names, so prompts can differ from Git.
    /// - A **difference in prompt might affect the matching of getting existing stored credentials**, and it's a question of this being
    ///   a feature or a bug.
    pub fn credential_helpers(
        original_url: &BStr,
        config: &gix_config::File,
        is_lenient_config: bool,
        mut filter: impl gix_config::file::SectionFilter,
        environment: crate::open::permissions::Environment,
        mut use_http_path: bool,
    ) -> Result<(
        gix_credentials::helper::Cascade,
        gix_credentials::helper::Action,
        gix_prompt::Options,
    )> {
        let mut url = gix_url::parse(original_url)?;
        let mut programs = Vec::new();
        let mut context_options = gix_credentials::protocol::ContextOptions::default();
        // Git lets configuration override an explicit but empty URL username.
        let url_username_takes_precedence = url.user().is_some_and(|user| !user.is_empty());

        if let Some(credential_sections) = config.sections_by_name_and_filter("credential", &mut filter) {
            // The parser marks non-URL inputs as alternative form, but also uses it for `ext://`.
            let mut lookup = if url.serialize_alternative_form && !original_url.starts_with(b"ext://") {
                UrlMatcher::new(&url)?
            } else {
                UrlMatcher::from_url(original_url)?
            };
            // Git's `select_all` applies each matching section in config order, without ranking.
            for section in credential_sections {
                let section = match section.header().subsection_name() {
                    Some(pattern) => lookup.matches(pattern).then_some((
                        section,
                        &credential::UrlParameter::HELPER,
                        &credential::UrlParameter::USERNAME,
                        &credential::UrlParameter::USE_HTTP_PATH,
                        &credential::UrlParameter::PROTECT_PROTOCOL,
                    )),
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
                        lookup.set_username(user.as_str());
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

        let store_lock_timeout = CredentialStore::LOCK_TIMEOUT_MS
            .try_into_lock_timeout(config.integer_filter(CredentialStore::LOCK_TIMEOUT_MS, &mut filter))
            .with_leniency(is_lenient_config)?
            .unwrap_or_else(|| std::time::Duration::from_secs(1).into());
        for program in &mut programs {
            program.store_lock_timeout = store_lock_timeout;
        }

        let allow_git_env = environment.git_prefix.is_allowed();
        let allow_ssh_env = environment.ssh_prefix.is_allowed();
        let prompt_options = gix_prompt::Options {
            current_dir: None,
            // Keep bare names for PATH lookup and relative commands relative to the process directory.
            askpass: crate::config::cache::access::trusted_path(
                config,
                Core::ASKPASS,
                &mut filter,
                true, // An empty core.askpass is allowed even with strict configuration.
                environment,
            )
            .or_raise(|| gix_error::message("core.askpass could not be read"))?
            .and_then(|(path, is_optional)| (!is_optional || path.exists()).then_some(path)),
            mode: Credentials::TERMINAL_PROMPT
                .enrich_error(config.boolean(Credentials::TERMINAL_PROMPT))
                .with_leniency(is_lenient_config)?
                .and_then(|val| (!val).then_some(gix_prompt::Mode::Disable))
                .unwrap_or_default(),
        }
        .apply_environment(allow_git_env, allow_ssh_env, false /* terminal prompt */);
        normalize_action_url(&mut url);
        let action_url = url.to_bstring();
        if matches!(url.scheme, gix_url::Scheme::Http | gix_url::Scheme::Https) {
            gix_url::parse(&action_url).or_raise(|| gix_error::message("Normalized credential URL is invalid"))?;
        }
        let context = Context::from_url(action_url, context_options);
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
