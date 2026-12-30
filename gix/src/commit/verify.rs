use crate::error::{ResultExt, message};
use crate::{
    Error, Result,
    config::tree::{Gpg, gpg},
};

pub use gix_object::signature::{
    Format,
    verify::{Outcome, Status, TrustLevel},
};

pub(crate) fn verify(commit: &crate::Commit<'_>) -> Result<Option<Outcome>> {
    let Some((signature, signed_data)) = commit.signature()? else {
        return Ok(None);
    };
    let config = commit.repo.config_snapshot();
    let minimum_trust = config
        .plumbing()
        .string_filter(Gpg::MIN_TRUST_LEVEL, commit.repo.filter_config_section())
        .map(|value| Gpg::MIN_TRUST_LEVEL.try_into_trust_level(value))
        .transpose()?
        .unwrap_or_default();
    let format = Format::from_signature(&signature)
        .ok_or_else(|| message("The signature format is unsupported").corrupted_error())?;
    let program = super::signature_program(&config, format)
        .or_raise(|| message("Could not interpolate the configured signature-verification program path"))?;
    let options = match format {
        Format::OpenPgp => gix_object::signature::verify::Options::OpenPgp {
            program,
            program_arguments: Vec::new(),
            environment: Vec::new(),
            minimum_trust,
        },
        Format::X509 => gix_object::signature::verify::Options::X509 {
            program,
            program_arguments: Vec::new(),
            environment: Vec::new(),
            minimum_trust,
        },
        Format::Ssh => {
            let allowed_signers = super::ssh_path(&config, gpg::Ssh::ALLOWED_SIGNERS_FILE)
                .or_raise(|| message("Could not resolve gpg.ssh.allowedSignersFile"))?
                .ok_or_else(|| {
                    Error::from_error(message(
                        "gpg.ssh.allowedSignersFile must be configured for SSH signature verification",
                    ))
                })?;
            let revocation_file = super::ssh_path(&config, gpg::Ssh::REVOCATION_FILE)
                .or_raise(|| message("Could not resolve gpg.ssh.revocationFile"))?
                // Git uses lstat here. Leave dangling links and other unusable lists for ssh-keygen to reject.
                .filter(
                    |path| !matches!(path.symlink_metadata(), Err(err) if err.kind() == std::io::ErrorKind::NotFound),
                );
            gix_object::signature::verify::Options::Ssh {
                program,
                program_arguments: Vec::new(),
                environment: Vec::new(),
                allowed_signers,
                revocation_file,
                verify_time: commit.time()?,
                minimum_trust,
            }
        }
    };
    let outcome = signed_data
        .verify(&signature, options)
        .or_raise(|| message("Could not verify the commit signature"))?;
    Ok(Some(outcome))
}
