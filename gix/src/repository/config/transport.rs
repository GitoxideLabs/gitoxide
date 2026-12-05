use std::any::Any;

use crate::error::{ResultExt, message};
use crate::{Result, bstr::BStr};

impl crate::Repository {
    /// Produce configuration suitable for `url`, as differentiated by its protocol/scheme, to be passed to a transport instance via
    /// [configure()][gix_transport::client::TransportWithoutIO::configure()] (via `&**config` to pass the contained `Any` and not the `Box`).
    /// `None` is returned if there is no known configuration.
    /// If `remote_name` is `Some`, its bytes are used as the exact subsection name in `[remote "<name>"]`
    /// when looking up transport overrides. Passing `None` skips remote-specific overrides.
    /// For HTTP, pass the original URL bytes to match trusted `[http "<url>"]` subsections. More specific
    /// matches take precedence per key, and later entries win ties for single-valued keys.
    ///
    /// Note that the caller may cast the instance themselves to modify it before passing it on.
    ///
    /// For transports that support proxy authentication, the
    /// [default authentication method](crate::config::Snapshot::credential_helpers()) will be used with the url of the proxy
    /// if it contains a user name.
    #[cfg_attr(
        not(any(
            feature = "blocking-http-transport-reqwest",
            feature = "blocking-http-transport-curl"
        )),
        allow(unused_variables)
    )]
    pub fn transport_options<'a>(
        &self,
        url: impl Into<&'a BStr>,
        remote_name: Option<&BStr>,
    ) -> Result<Option<Box<dyn Any>>> {
        let url = url.into();
        let transport_url = gix_url::parse(url).or_raise(|| message("Invalid URL passed for configuration"))?;
        use gix_url::Scheme::*;

        match &transport_url.scheme {
            Http | Https => {
                let options: Result<Option<Box<dyn Any>>> = {
                    #[cfg(not(any(
                        feature = "blocking-http-transport-reqwest",
                        feature = "blocking-http-transport-curl"
                    )))]
                    {
                        Ok(None)
                    }
                    #[cfg(any(
                        feature = "blocking-http-transport-reqwest",
                        feature = "blocking-http-transport-curl"
                    ))]
                    {
                        use std::sync::{Arc, Mutex};

                        use gix_transport::client::blocking_io::http::{
                            self,
                            options::{ProxyAuthMethod, SslVersion, SslVersionRangeInclusive},
                        };

                        use crate::{
                            bstr::BString,
                            config,
                            config::{
                                cache::util::ApplyLeniency,
                                tree::{Http, Key, Remote, gitoxide},
                            },
                        };

                        fn try_to_string(
                            v: BString,
                            lenient: bool,
                            remote_name: Option<&BStr>,
                            key: &'static config::tree::keys::String,
                        ) -> Result<Option<String>> {
                            let value = key.try_into_string(v);
                            let value = match remote_name {
                                Some(name) => value.or_raise(|| message!("Invalid configuration for remote {name:?}")),
                                None => value,
                            };
                            value.map(Some).with_leniency(lenient)
                        }

                        fn proxy_auth_method(
                            value_and_key: Option<(
                                BString,
                                Option<&BStr>,
                                &'static config::tree::http::ProxyAuthMethod,
                            )>,
                        ) -> Result<ProxyAuthMethod> {
                            let value = value_and_key
                                .map(|(method, remote_name, key)| {
                                    let method = key.try_into_proxy_auth_method(method);
                                    match remote_name {
                                        Some(name) => {
                                            method.or_raise(|| message!("Invalid configuration for remote {name:?}"))
                                        }
                                        None => method,
                                    }
                                })
                                .transpose()?
                                .unwrap_or_default();
                            Ok(value)
                        }

                        fn ssl_version(
                            value: Option<BString>,
                            key: &'static config::tree::http::SslVersion,
                            lenient: bool,
                        ) -> Result<Option<SslVersion>> {
                            value
                                .filter(|v| !v.is_empty())
                                .map(|v| key.try_into_ssl_version(v))
                                .transpose()
                                .with_leniency(lenient)
                        }

                        fn proxy(
                            value: Option<(BString, Option<&BStr>, &'static config::tree::keys::String)>,
                            lenient: bool,
                        ) -> Result<Option<String>> {
                            Ok(value
                                .and_then(|(v, remote_name, key)| {
                                    try_to_string(v, lenient, remote_name, key).transpose()
                                })
                                .transpose()?
                                .map(|mut proxy| {
                                    if !proxy.trim().is_empty() && !proxy.contains("://") {
                                        proxy.insert_str(0, "http://");
                                        proxy
                                    } else {
                                        proxy
                                    }
                                }))
                        }

                        let mut opts = http::Options::default();
                        let config = &self.config.resolved;
                        let mut trusted_only = self.filter_config_section();
                        let lenient = self.config.lenient_config;
                        let http_config = http_config::Config::new(config, url, trusted_only);
                        opts.extra_headers =
                            Http::EXTRA_HEADER.try_into_extra_header(http_config.strings(Http::EXTRA_HEADER.name))?;

                        opts.follow_redirects = {
                            let key = Http::FOLLOW_REDIRECTS.name;
                            Http::FOLLOW_REDIRECTS
                                .try_into_follow_redirects(http_config.string(key).unwrap_or_default(), || {
                                    http_config.boolean(key).with_leniency(lenient)
                                })?
                        };

                        opts.low_speed_time_seconds = Http::LOW_SPEED_TIME
                            .try_into_u64(http_config.integer(Http::LOW_SPEED_TIME.name))
                            .with_leniency(lenient)?
                            .unwrap_or_default();
                        opts.low_speed_limit_bytes_per_second = Http::LOW_SPEED_LIMIT
                            .try_into_u32(http_config.integer(Http::LOW_SPEED_LIMIT.name))
                            .with_leniency(lenient)?
                            .unwrap_or_default();
                        opts.proxy = proxy(
                            remote_name
                                .and_then(|name| {
                                    config
                                        .string_filter_by("remote", Some(name), Remote::PROXY.name, &mut trusted_only)
                                        .map(|v| (v, Some(name), &Remote::PROXY))
                                })
                                .or_else(|| {
                                    let http_proxy = http_config
                                        .string(Http::PROXY.name)
                                        .map(|v| (v, None, &Http::PROXY))
                                        .or_else(|| {
                                            let key = "gitoxide.http.proxy";
                                            debug_assert_eq!(key, gitoxide::Http::PROXY.logical_name());
                                            config
                                                .string_filter(key, &mut trusted_only)
                                                .map(|v| (v, None, &gitoxide::Http::PROXY))
                                        });
                                    if transport_url.scheme == Https {
                                        http_proxy.or_else(|| {
                                            let key = "gitoxide.https.proxy";
                                            debug_assert_eq!(key, gitoxide::Https::PROXY.logical_name());
                                            config
                                                .string_filter(key, &mut trusted_only)
                                                .map(|v| (v, None, &gitoxide::Https::PROXY))
                                        })
                                    } else {
                                        http_proxy
                                    }
                                })
                                .or_else(|| {
                                    let key = "gitoxide.http.allProxy";
                                    debug_assert_eq!(key, gitoxide::Http::ALL_PROXY.logical_name());
                                    config
                                        .string_filter(key, &mut trusted_only)
                                        .map(|v| (v, None, &gitoxide::Http::ALL_PROXY))
                                }),
                            lenient,
                        )?;
                        {
                            let key = "gitoxide.http.noProxy";
                            debug_assert_eq!(key, gitoxide::Http::NO_PROXY.logical_name());
                            opts.no_proxy = config
                                .string_filter(key, &mut trusted_only)
                                .and_then(|v| try_to_string(v, lenient, None, &gitoxide::Http::NO_PROXY).transpose())
                                .transpose()?;
                        }
                        opts.proxy_auth_method = proxy_auth_method({
                            let key = "gitoxide.http.proxyAuthMethod";
                            debug_assert_eq!(key, gitoxide::Http::PROXY_AUTH_METHOD.logical_name());
                            config
                                .string_filter(key, &mut trusted_only)
                                .map(|v| (v, None, &gitoxide::Http::PROXY_AUTH_METHOD))
                                .or_else(|| {
                                    remote_name
                                        .and_then(|name| {
                                            config
                                                .string_filter_by(
                                                    "remote",
                                                    Some(name),
                                                    Remote::PROXY_AUTH_METHOD.name,
                                                    &mut trusted_only,
                                                )
                                                .map(|v| (v, Some(name), &Remote::PROXY_AUTH_METHOD))
                                        })
                                        .or_else(|| {
                                            http_config
                                                .string(Http::PROXY_AUTH_METHOD.name)
                                                .map(|v| (v, None, &Http::PROXY_AUTH_METHOD))
                                        })
                                })
                        })?;
                        opts.proxy_authenticate = opts
                            .proxy
                            .as_deref()
                            .filter(|url| !url.is_empty())
                            .map(|proxy| -> Result<_> {
                                let url = gix_url::parse(proxy)
                                    .or_raise(|| message("Invalid URL passed for configuration"))?;
                                if url.user().is_none() {
                                    return Ok(None);
                                }
                                let (mut cascade, action_with_normalized_url, prompt_opts) = self
                                    .config_snapshot()
                                    .credential_helpers(proxy.into())
                                    .or_raise(|| {
                                        message(
                                            "Could not configure the credential helpers for the authenticated proxy url",
                                        )
                                    })?;
                                Ok(Some((
                                    action_with_normalized_url,
                                    Arc::new(Mutex::new(move |action| cascade.invoke(action, prompt_opts.clone())))
                                        as Arc<Mutex<http::options::AuthenticateFn>>,
                                )))
                            })
                            .transpose()?
                            .flatten();
                        opts.connect_timeout = {
                            let key = "gitoxide.http.connectTimeout";
                            debug_assert_eq!(key, gitoxide::Http::CONNECT_TIMEOUT.logical_name());
                            gitoxide::Http::CONNECT_TIMEOUT
                                .try_into_duration(config.integer_filter(key, &mut trusted_only))
                                .with_leniency(lenient)?
                        };
                        opts.user_agent = http_config
                            .string(Http::USER_AGENT.name)
                            .and_then(|v| try_to_string(v, lenient, None, &Http::USER_AGENT).transpose())
                            .transpose()?
                            .or_else(|| Some(crate::env::agent().into()));

                        opts.http_version = http_config
                            .string(Http::VERSION.name)
                            .map(|v| Http::VERSION.try_into_http_version(v))
                            .transpose()?;

                        {
                            opts.verbose = config
                                .boolean_filter(gitoxide::Http::VERBOSE, &mut trusted_only)
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                        }

                        let may_use_cainfo = Http::SCHANNEL_USE_SSL_CA_INFO
                            .enrich_error(http_config.boolean(Http::SCHANNEL_USE_SSL_CA_INFO.name))
                            .with_leniency(lenient)?
                            .unwrap_or(true);
                        if may_use_cainfo {
                            opts.ssl_ca_info = http_config
                                .string(Http::SSL_CA_INFO.name)
                                .map(|path| self.interpolate_path(gix_config::Path::from(path)))
                                .transpose()
                                .with_leniency(lenient)
                                .or_raise(|| {
                                    message!(
                                        "Could not interpolate path at key {:?}",
                                        Http::SSL_CA_INFO.logical_name()
                                    )
                                })?;
                        }

                        {
                            opts.ssl_version =
                                ssl_version(http_config.string(Http::SSL_VERSION.name), &Http::SSL_VERSION, lenient)?
                                    .map(|v| SslVersionRangeInclusive { min: v, max: v });
                            let min_max = ssl_version(
                                config.string_filter("gitoxide.http.sslVersionMin", trusted_only),
                                &gitoxide::Http::SSL_VERSION_MIN,
                                lenient,
                            )
                            .and_then(|min| {
                                ssl_version(
                                    config.string_filter("gitoxide.http.sslVersionMax", trusted_only),
                                    &gitoxide::Http::SSL_VERSION_MAX,
                                    lenient,
                                )
                                .map(|max| min.zip(max))
                            })?;
                            if let Some((min, max)) = min_max {
                                let v = opts.ssl_version.get_or_insert(SslVersionRangeInclusive {
                                    min: SslVersion::TlsV1_3,
                                    max: SslVersion::TlsV1_3,
                                });
                                v.min = min;
                                v.max = max;
                            }
                        }

                        {
                            let key = "gitoxide.http.sslNoVerify";
                            let ssl_no_verify = config::tree::gitoxide::Http::SSL_NO_VERIFY
                                .enrich_error(config.boolean_filter(key, &mut trusted_only))
                                .with_leniency(lenient)?
                                .unwrap_or_default();

                            if ssl_no_verify {
                                opts.ssl_verify = false;
                            } else {
                                opts.ssl_verify = Http::SSL_VERIFY
                                    .enrich_error(http_config.boolean(Http::SSL_VERIFY.name))
                                    .with_leniency(lenient)?
                                    .unwrap_or(true);
                            }
                        }

                        #[cfg(feature = "blocking-http-transport-curl")]
                        {
                            let schannel_check_revoke = Http::SCHANNEL_CHECK_REVOKE
                                .enrich_error(http_config.boolean(Http::SCHANNEL_CHECK_REVOKE.name))
                                .with_leniency(lenient)?;
                            let backend = gix_protocol::transport::client::blocking_io::http::curl::Options {
                                schannel_check_revoke,
                            };
                            opts.backend =
                                Some(Arc::new(Mutex::new(backend)) as Arc<Mutex<dyn Any + Send + Sync + 'static>>);
                        }

                        Ok(Some(Box::new(opts) as Box<dyn Any>))
                    }
                };
                options.or_raise(|| message("Could obtain configuration for an HTTP url"))
            }
            File | Git | Ssh | Ext | Helper(_) | HelperUrl(_) => Ok(None),
        }
    }
}

#[cfg(any(
    feature = "blocking-http-transport-reqwest",
    feature = "blocking-http-transport-curl"
))]
mod http_config {
    use gix_config::file::{Metadata, SectionRef};
    use gix_url::matching::{MatchScore, Pattern, Url};

    use crate::{
        Result,
        bstr::{BStr, BString},
    };

    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum Priority {
        Unscoped,
        Scoped(MatchScore),
        // Git applies environment variables such as GIT_HTTP_USER_AGENT after reading config.
        EnvOverride,
    }

    pub(super) struct Config<'config> {
        sections: Vec<(Priority, SectionRef<'config>)>,
    }

    impl<'config> Config<'config> {
        pub(super) fn new(config: &'config gix_config::File, url: &BStr, filter: fn(&Metadata) -> bool) -> Self {
            let mut normalized = None;
            let sections = config
                .sections_by_name_and_filter("http", filter)
                .into_iter()
                .flatten()
                .filter_map(|section| {
                    let priority = match section.header().subsection_name() {
                        Some(pattern) => {
                            let url = normalized.get_or_insert_with(|| Url::parse(url).ok()).as_ref()?;
                            Priority::Scoped(Pattern::parse(pattern).ok()?.match_score(url)?)
                        }
                        None if section.meta().source == gix_config::Source::EnvOverride => Priority::EnvOverride,
                        None => Priority::Unscoped,
                    };
                    Some((priority, section))
                })
                .collect();
            Config { sections }
        }

        fn sections_with<'a>(&'a self, name: &'a str) -> impl Iterator<Item = SectionRef<'config>> + 'a {
            let mut best = Priority::Unscoped;
            // Like Git's config callback, accept ties and improvements without undoing earlier
            // matches: scalar values take the last accepted entry, while headers can accumulate.
            self.sections.iter().filter_map(move |&(priority, section)| {
                if priority < best || !section.contains_value_name(name) {
                    return None;
                }
                best = priority;
                Some(section)
            })
        }

        pub(super) fn string(&self, name: &str) -> Option<BString> {
            self.sections_with(name).last()?.value(name)
        }

        pub(super) fn strings(&self, name: &str) -> Vec<BString> {
            self.sections_with(name)
                .flat_map(|section| section.values(name))
                .collect()
        }

        pub(super) fn boolean(&self, name: &str) -> Result<Option<bool>> {
            match self
                .sections_with(name)
                .last()
                .and_then(|section| section.value_implicit(name))
            {
                Some(Some(value)) => gix_config::Boolean::try_from(value).map(|value| Some(value.0)),
                Some(None) => Ok(Some(true)),
                None => Ok(None),
            }
        }

        pub(super) fn integer(&self, name: &str) -> Result<Option<i64>> {
            self.string(name).map(gix_config::Integer::from_bytes).transpose()
        }
    }
}
