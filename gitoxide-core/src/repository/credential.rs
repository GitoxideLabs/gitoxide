use gix::{
    Result,
    error::{OptionExt, ResultExt, message},
};
#[derive(Default)]
pub struct Options {
    pub config: Vec<gix::bstr::BString>,
    #[cfg(unix)]
    pub cache_daemon: Option<gix::credentials::program::cache::DaemonCommand>,
}

pub fn function(
    repo: Option<gix::Repository>,
    action: gix::credentials::program::main::Action,
    options: Options,
) -> Result<()> {
    use gix::credentials::program::main::Action::*;
    gix::credentials::program::main(
        Some(action.as_str().into()),
        std::io::stdin(),
        std::io::stdout(),
        gix::credentials::protocol::ContextOptions::default(),
        |action, context| -> Result<_> {
            let url_from_fields;
            let url = if let Some(url) = &context.url {
                url
            } else {
                url_from_fields = context.to_url().ok_or_raise(|| {
                    gix::error::validation("Either 'url' field or both 'protocol' and 'host' fields must be provided")
                })?;
                &url_from_fields
            };
            let (mut cascade, _action, prompt_options) = match &repo {
                Some(repo) => repo.config_snapshot().credential_helpers(url.as_ref()),
                None => {
                    let config = gix::config(
                        None,
                        &gix::open::Options::default().cli_overrides(options.config.clone()),
                    )
                    .or_raise(|| message("Could not load global configuration"))?;
                    gix::config::credential_helpers(
                        url.as_ref(),
                        &config,
                        false,    /* lenient config */
                        |_| true, /* section filter */
                        gix::open::permissions::Environment::all(),
                        false, /* use http path (let configuration decide) */
                    )
                }
            }
            .or_raise(|| message("Could not configure credential helpers"))?;
            #[cfg(unix)]
            if let Some(command) = &options.cache_daemon {
                for program in &mut cascade.programs {
                    program.cache_daemon = Some(command.clone());
                }
            }
            cascade
                .invoke(
                    match action {
                        Get => gix::credentials::helper::Action::Get(context),
                        Erase => gix::credentials::helper::Action::Erase(context.to_bstring()),
                        Store => gix::credentials::helper::Action::Store(context.to_bstring()),
                    },
                    prompt_options,
                )
                .map(|outcome| outcome.and_then(|outcome| (&outcome.next).try_into().ok()))
        },
    )?;
    Ok(())
}
