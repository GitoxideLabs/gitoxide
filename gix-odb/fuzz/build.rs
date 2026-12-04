use std::{env, fs::File, path::PathBuf};

fn main() -> gix_testtools::Result {
    println!("cargo::rerun-if-changed=../tests/fixtures/make_odb_scenarios.sh");
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo provides a build output directory"));
    let fixture = gix_testtools::tempfile::tempdir()?;
    gix_testtools::invoke_bash(
        fixture.path(),
        concat!(
            "export GIT_DEFAULT_HASH=sha256\n",
            include_str!("../tests/fixtures/make_odb_scenarios.sh")
        ),
    );
    gix_testtools::write_fixture_tar(
        fixture.path(),
        File::create(output.join("make_odb_scenarios_sha256.tar"))?,
    )?;
    Ok(())
}
