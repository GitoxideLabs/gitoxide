pub use crate::client::non_io_types::connect::Options;

pub(crate) mod function {
    use crate::client::blocking_io::Transport;
    #[cfg(feature = "http-client-curl")]
    use crate::client::blocking_io::http::curl::Curl as HttpClient;
    #[cfg(all(feature = "http-client-reqwest", not(feature = "http-client-curl")))]
    use crate::client::blocking_io::http::reqwest::Remote as HttpClient;
    #[cfg(any(feature = "http-client-curl", feature = "http-client-reqwest"))]
    use crate::client::{TransportWithoutIO, blocking_io::http};

    use gix_error::Result;
    use gix_error::{ResultExt, bail, message};

    /// A general purpose connector connecting to a repository identified by the given `url`.
    ///
    /// This includes connections to
    /// [local repositories](crate::client::blocking_io::file::connect()),
    /// [repositories over ssh](crate::client::blocking_io::ssh::connect()),
    /// [git daemons](crate::client::blocking_io::connect::connect()),
    /// and if compiled in connections to [git repositories over https](crate::client::blocking_io::http::connect()).
    ///
    /// Use `options` to further control specifics of the transport resulting from the connection.
    pub fn connect<Url, E>(url: Url, options: super::Options) -> Result<Box<dyn Transport + Send>>
    where
        Url: TryInto<gix_url::Url, Error = E>,
        E: std::error::Error + Send + Sync + 'static,
    {
        connect_with_environment(url, options, &[])
    }

    /// Connect like [`connect()`], applying `environment` to transport child processes.
    ///
    /// Repeated keys use their last value; required protocol and locale settings take precedence.
    /// Repository-local variables are removed from transport children, as with [`connect()`].
    /// HTTP and Git-protocol transports do not launch children and ignore these values.
    pub fn connect_with_environment<Url, E>(
        url: Url,
        options: super::Options,
        environment: &[(std::ffi::OsString, std::ffi::OsString)],
    ) -> Result<Box<dyn Transport + Send>>
    where
        Url: TryInto<gix_url::Url, Error = E>,
        E: std::error::Error + Send + Sync + 'static,
    {
        let mut url = url.try_into().or_raise(|| message("Could not parse URL"))?;
        let mut options = options;
        options.working_dir = options
            .working_dir
            .map(std::path::absolute)
            .transpose()
            .or_raise(|| message("Could not resolve the transport working directory"))?;
        Ok(match url.scheme {
            gix_url::Scheme::Ext | gix_url::Scheme::Helper(_) | gix_url::Scheme::HelperUrl(_) => {
                bail!("The '{}' protocol is currently unsupported".unsupported(), url.scheme);
            }
            gix_url::Scheme::File => {
                if url.user().is_some() || url.password().is_some() || url.host().is_some() || url.port.is_some() {
                    bail!(
                        "The url {:?} contains information that would not be used by the {} protocol".validation(),
                        url.to_bstring(),
                        url.scheme
                    );
                }
                Box::new(
                    crate::client::blocking_io::file::connect(url.path, options.version, options.trace)
                        .or_raise(|| message("connection failed"))?
                        .with_environment(environment)
                        .with_working_dir(options.working_dir),
                )
            }
            gix_url::Scheme::Ssh => Box::new({
                crate::client::blocking_io::ssh::connect_with_environment_and_working_dir(
                    url,
                    options.version,
                    options.ssh,
                    options.trace,
                    environment,
                    options.working_dir.as_deref(),
                )
                .or_raise(|| message("connection failed"))?
            }),
            gix_url::Scheme::Git => {
                if url.user().is_some() {
                    bail!(
                        "The url {:?} contains information that would not be used by the {} protocol".validation(),
                        url.to_bstring(),
                        url.scheme
                    );
                }
                Box::new({
                    let path = std::mem::take(&mut url.path);
                    crate::client::git::blocking_io::connect::connect_with_virtual_host(
                        url.host_unbracketed().expect("host is present in url"),
                        url.host().expect("host is present in url"),
                        path,
                        options.version,
                        url.port,
                        options.trace,
                    )
                    .or_raise(|| message("connection failed"))?
                })
            }
            #[cfg(not(any(feature = "http-client-curl", feature = "http-client-reqwest")))]
            gix_url::Scheme::Https | gix_url::Scheme::Http => {
                bail!(
                    "'{}' is not compiled in. Compile with the 'http-client-curl' or 'http-client-reqwest' cargo feature".unsupported(),
                    url.scheme
                );
            }
            #[cfg(any(feature = "http-client-curl", feature = "http-client-reqwest"))]
            gix_url::Scheme::Https | gix_url::Scheme::Http => {
                let mut transport = http::connect::<HttpClient>(url, options.version, options.trace);
                if options.use_proxy_environment {
                    transport.configure(&http::Options {
                        proxy_fallback: http::options::ProxyFallback::from_environment(),
                        ..Default::default()
                    })?;
                }
                Box::new(transport)
            }
        })
    }
}

pub use function::{connect, connect_with_environment};
