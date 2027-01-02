use crate::{
    config,
    config::tree::{Key, Remote, Section, SubSectionRequirement, http, keys},
};

const NAME_PARAMETER: Option<SubSectionRequirement> = Some(SubSectionRequirement::Parameter("name"));

impl Remote {
    /// The `remote.<name>.uploadpack` command.
    pub const UPLOAD_PACK: keys::Program =
        keys::Program::new_program("uploadpack", &config::Tree::REMOTE).with_subsection_requirement(NAME_PARAMETER);
    /// The `remote.<name>.receivepack` command.
    pub const RECEIVE_PACK: keys::Program =
        keys::Program::new_program("receivepack", &config::Tree::REMOTE).with_subsection_requirement(NAME_PARAMETER);
    /// The `remote.<name>.prune` key.
    pub const PRUNE: keys::Boolean =
        keys::Boolean::new_boolean("prune", &config::Tree::REMOTE).with_subsection_requirement(NAME_PARAMETER);
    /// The `remote.<name>.pruneTags` key.
    pub const PRUNE_TAGS: keys::Boolean =
        keys::Boolean::new_boolean("pruneTags", &config::Tree::REMOTE).with_subsection_requirement(NAME_PARAMETER);
    /// The `remote.pushDefault` key
    pub const PUSH_DEFAULT: keys::RemoteName = keys::RemoteName::new_remote_name("pushDefault", &config::Tree::REMOTE);
    /// The `remote.<name>.tagOpt` key
    pub const TAG_OPT: TagOpt = TagOpt::new_with_validate("tagOpt", &config::Tree::REMOTE, validate::TagOpt)
        .with_subsection_requirement(Some(SubSectionRequirement::Parameter("name")));
    /// The `remote.<name>.url` key
    pub const URL: keys::Url =
        keys::Url::new_url("url", &config::Tree::REMOTE).with_subsection_requirement(NAME_PARAMETER);
    /// The `remote.<name>.pushUrl` key
    pub const PUSH_URL: keys::Url =
        keys::Url::new_url("pushUrl", &config::Tree::REMOTE).with_subsection_requirement(NAME_PARAMETER);
    /// The `remote.<name>.fetch` key
    pub const FETCH: keys::FetchRefSpec = keys::FetchRefSpec::new_fetch_refspec("fetch", &config::Tree::REMOTE)
        .with_subsection_requirement(NAME_PARAMETER);
    /// The `remote.<name>.push` key
    pub const PUSH: keys::PushRefSpec =
        keys::PushRefSpec::new_push_refspec("push", &config::Tree::REMOTE).with_subsection_requirement(NAME_PARAMETER);
    /// The `remote.<name>.mirror` key for selecting same-name push destinations in mirror mode.
    pub const MIRROR: keys::Boolean =
        keys::Boolean::new_boolean("mirror", &config::Tree::REMOTE).with_subsection_requirement(NAME_PARAMETER);
    /// The `remote.<name>.proxy` key
    pub const PROXY: keys::String =
        keys::String::new_string("proxy", &config::Tree::REMOTE).with_subsection_requirement(NAME_PARAMETER);
    /// The `remote.<name>.proxyAuthMethod` key.
    pub const PROXY_AUTH_METHOD: http::ProxyAuthMethod =
        http::ProxyAuthMethod::new_proxy_auth_method("proxyAuthMethod", &config::Tree::REMOTE)
            .with_subsection_requirement(NAME_PARAMETER)
            .with_deviation("implemented like git, but never actually tried");
}

impl Section for Remote {
    fn name(&self) -> &str {
        "remote"
    }

    fn keys(&self) -> &[&dyn Key] {
        &[
            &Self::UPLOAD_PACK,
            &Self::RECEIVE_PACK,
            &Self::PRUNE,
            &Self::PRUNE_TAGS,
            &Self::PUSH_DEFAULT,
            &Self::TAG_OPT,
            &Self::URL,
            &Self::PUSH_URL,
            &Self::FETCH,
            &Self::PUSH,
            &Self::MIRROR,
            &Self::PROXY,
            &Self::PROXY_AUTH_METHOD,
        ]
    }
}

/// The `remote.<name>.tagOpt` key type.
pub type TagOpt = keys::Any<validate::TagOpt>;

mod tag_opts {
    use gix_error::bail;

    use crate::{Result, bstr::ByteSlice, config, config::tree::remote::TagOpt, remote};

    impl TagOpt {
        /// Try to interpret `value` as tag option.
        ///
        /// # Note
        ///
        /// It's heavily biased towards the git command-line unfortunately, and the only
        /// value of its kind. Maybe in future more values will be supported which are less
        /// about passing them to a sub-process.
        pub fn try_into_tag_opt(&'static self, value: impl gix_utils::AsBStr) -> Result<remote::fetch::Tags> {
            let value = value.as_bstr();
            Ok(match value.as_bstr().as_bytes() {
                b"--tags" => remote::fetch::Tags::All,
                b"--no-tags" => remote::fetch::Tags::None,
                _ => {
                    bail!(config::key::error_with_value(
                        self,
                        "Invalid configuration value",
                        value,
                    ));
                }
            })
        }
    }
}

pub mod validate {

    use crate::{Result, bstr::BStr, config::tree::keys::Validate};

    pub struct TagOpt;
    impl Validate for TagOpt {
        fn validate(&self, value: &BStr) -> Result {
            super::Remote::TAG_OPT.try_into_tag_opt(value)?;
            Ok(())
        }
    }
}
