use std::path::Path;

use gix_error::{Result, ResultExt, bail, message, validation};
use gix_fs::{FileStamp, SharedPermissions, Symlinks};
use gix_parallel::{Mutable, lock};
use gix_utils::progress::DynNestedProgress;

use crate::fetch::{
    Arguments, Context, Negotiate, NegotiateOutcome, Options, Outcome, ProgressId, Shallow, Tags,
    UnrequestedShallowUpdates, negotiate, response::ShallowUpdate,
};
#[crate::bisync::only_async]
use crate::transport::client::async_io::{ExtendedBufRead, HandleProgress, Transport};
#[crate::bisync::only_sync]
use crate::transport::client::blocking_io::{ExtendedBufRead, HandleProgress, Transport};

/// Perform one fetch operation, relying on a `transport`.
/// `negotiate` is used to run the negotiation of objects that should be contained in the pack, *if* one is to be received.
/// `progress` reports the operation's progress, and `should_interrupt` returns `true` to request cancellation.
///
/// `consume_pack(pack_read, progress, should_interrupt) -> Result<bool>` reads the pack sent by the server.
/// It receives a blocking reader, even in an async fetch, and can poll the same `should_interrupt` predicate
/// to stop pack processing early.
///
/// The return value controls whether `fetch` drains the stream after the callback: `Ok(true)` lets `fetch`
/// read any remaining bytes and the final flush packet, while `Ok(false)` skips draining. Leaving unread
/// data in the stream can prevent `transport` from performing more operations or ending the interaction cleanly.
///
/// The `Context` and `Options` further define parts of this `fetch` operation.
///
/// As opposed to a full `git fetch`, this operation does *not*…
///
/// * …update local refs
/// * …end the interaction after the fetch
///
/// **Note that the interaction will never be ended**, even on error or failure, leaving it up to the caller to do that, maybe
/// with the help of [`SendFlushOnDrop`](crate::SendFlushOnDrop) which can wrap `transport`.
/// Generally, the `transport` is left in a state that allows for more commands to be run.
///
/// Return `Ok(None)` if there was nothing to do because all remote refs are at the same state as they are locally,
/// or there was nothing wanted, or `Ok(Some(outcome))` to inform about all the changes that were made.
#[crate::bisync::bisync]
pub async fn fetch<P, T>(
    negotiate: &mut impl Negotiate,
    consume_pack: impl FnOnce(
        &mut dyn std::io::BufRead,
        &mut dyn DynNestedProgress,
        &(dyn Fn() -> bool + Sync),
    ) -> Result<bool>,
    progress: P,
    should_interrupt: &(dyn Fn() -> bool + Sync),
    context: Context<'_, T>,
    options: Options<'_>,
) -> Result<Option<Outcome>>
where
    P: gix_utils::progress::NestedProgress,
    P::SubProgress: 'static,
    T: Transport,
{
    fetch_with_remote_progress(
        negotiate,
        consume_pack,
        progress,
        should_interrupt,
        context,
        options,
        |_, _| Ok(()),
    )
    .await
}

/// Like [`fetch()`], additionally passing each raw sideband packet to `remote_progress`.
///
/// The callback receives an error flag and the original bytes, before progress parsing.
/// Packets can contain partial lines, multiple lines, or non-UTF-8 data. A callback error
/// stops the transfer and is preserved in the returned error, including when reading the
/// pack fails as a result. Normal structured progress reporting remains active.
#[crate::bisync::bisync]
pub async fn fetch_with_remote_progress<P, T>(
    negotiate: &mut impl Negotiate,
    consume_pack: impl FnOnce(
        &mut dyn std::io::BufRead,
        &mut dyn DynNestedProgress,
        &(dyn Fn() -> bool + Sync),
    ) -> Result<bool>,
    progress: P,
    should_interrupt: &(dyn Fn() -> bool + Sync),
    context: Context<'_, T>,
    options: Options<'_>,
    remote_progress: impl FnMut(bool, &[u8]) -> std::io::Result<()>,
) -> Result<Option<Outcome>>
where
    P: gix_utils::progress::NestedProgress,
    P::SubProgress: 'static,
    T: Transport,
{
    let state = Mutable::new(RemoteProgress {
        callback: remote_progress,
        error: None,
    });
    let result = fetch_inner(
        negotiate,
        consume_pack,
        progress,
        should_interrupt,
        context,
        options,
        &state,
    )
    .await;
    if let Some(error) = lock(&state).error.take() {
        return Err(error).or_raise(|| message("Remote fetch progress callback failed"));
    }
    result
}

struct RemoteProgress<F> {
    callback: F,
    error: Option<std::io::Error>,
}

#[crate::bisync::bisync]
async fn fetch_inner<P, T, F>(
    negotiate: &mut impl Negotiate,
    consume_pack: impl FnOnce(
        &mut dyn std::io::BufRead,
        &mut dyn DynNestedProgress,
        &(dyn Fn() -> bool + Sync),
    ) -> Result<bool>,
    mut progress: P,
    should_interrupt: &(dyn Fn() -> bool + Sync),
    Context {
        handshake,
        transport,
        user_agent,
        trace_packetlines,
    }: Context<'_, T>,
    Options {
        shallow_file,
        shared_repository_permissions,
        shallow,
        tags,
        filter,
        unrequested_shallow_updates,
    }: Options<'_>,
    remote_progress: &Mutable<RemoteProgress<F>>,
) -> Result<Option<Outcome>>
where
    P: gix_utils::progress::NestedProgress,
    P::SubProgress: 'static,
    T: Transport,
    F: FnMut(bool, &[u8]) -> std::io::Result<()>,
{
    let _span = gix_trace::coarse!("gix_protocol::fetch()");
    let v1_shallow_updates = handshake.v1_shallow_updates.take();
    let protocol_version = handshake.server_protocol_version;

    let fetch = crate::Command::Fetch;
    let fetch_features = {
        let mut f = fetch.default_features(protocol_version, &handshake.capabilities);
        f.push(user_agent);
        f
    };

    crate::fetch::Response::check_required_features(protocol_version, &fetch_features)?;
    let sideband_all = fetch_features.iter().any(|(n, _)| *n == "sideband-all");
    let no_done = fetch_features.iter().any(|(n, _)| *n == "no-done");
    let mut arguments = Arguments::new(protocol_version, fetch_features, trace_packetlines);
    if let Some(filter) = filter {
        if arguments.can_use_filter() {
            arguments.filter(filter.as_str());
        } else {
            progress.info("Server does not support object filtering; receiving all objects".into());
        }
    }
    if matches!(tags, Tags::Included) {
        if !arguments.can_use_include_tag() {
            bail!(gix_error::unsupported(
                "Server lack feature \"include-tag\": To make this work we would have to implement another pass to fetch attached tags separately"
            ));
        }
        arguments.use_include_tag();
    }
    let object_hash = super::refmap::init::extract_object_hash(&handshake.capabilities)?;
    let ShallowState {
        commits: shallow_commits,
        lock: mut shallow_lock,
        stamp: shallow_stamp,
    } = add_shallow_args(
        &mut arguments,
        shallow,
        &shallow_file,
        object_hash,
        shared_repository_permissions,
    )?;

    let negotiate_span = gix_trace::detail!(
        "negotiate",
        protocol_version = handshake.server_protocol_version as usize
    );
    let action = negotiate
        .mark_complete_and_common_ref()
        .or_raise(|| message("Failed to prepare fetch negotiation"))?;
    let mut previous_response = None::<crate::fetch::Response>;
    match &action {
        negotiate::Action::NoChange | negotiate::Action::SkipToRefUpdate => Ok(None),
        negotiate::Action::MustNegotiate {
            remote_ref_target_known,
        } => {
            if !negotiate.add_wants(&mut arguments, remote_ref_target_known) {
                return Ok(None);
            }
            let mut rounds = Vec::new();
            let is_stateless = arguments.is_stateless(!transport.connection_persists_across_multiple_requests());
            let mut state = negotiate::one_round::State::new(is_stateless);
            let reader = 'negotiation: loop {
                let _round = gix_trace::detail!("negotiate round", round = rounds.len() + 1);
                progress.step();
                progress.set_name(format!("negotiate (round {})", rounds.len() + 1));
                if should_interrupt() {
                    bail!(
                        "We were unable to figure out what objects the server should send after {} round(s)"
                            .cancelled(),
                        rounds.len()
                    );
                }

                let (round, is_done) = negotiate
                    .one_round(&mut state, &mut arguments, previous_response.as_ref())
                    .or_raise(|| message("Failed to negotiate objects with the server"))?;
                rounds.push(round);
                let mut reader = arguments
                    .send(transport, is_done)
                    .await
                    .or_raise(|| message("Failed to send fetch arguments"))?;
                if sideband_all {
                    setup_remote_progress(&mut progress, &mut reader, should_interrupt, remote_progress);
                }
                let response = crate::fetch::Response::from_line_reader(
                    protocol_version,
                    object_hash,
                    &mut reader,
                    is_done || no_done,
                    !is_done,
                )
                .await
                .or_raise(|| message("Could not decode server reply"))?;
                let has_pack = response.has_pack();
                previous_response = Some(response);
                if has_pack {
                    progress.step();
                    progress.set_name("receiving pack".into());
                    if !sideband_all {
                        setup_remote_progress(&mut progress, &mut reader, should_interrupt, remote_progress);
                    }
                    break 'negotiation reader;
                }
            };
            // This needs drop if tracing is compiled in. We just don't know it.
            #[allow(clippy::drop_non_drop)]
            drop(negotiate_span);

            let mut previous_response = previous_response.expect("knowledge of a pack means a response was received");
            previous_response.append_v1_shallow_updates(v1_shallow_updates);
            let shallow_updates = previous_response.shallow_updates();
            if !shallow_updates.is_empty() && shallow_lock.is_none() {
                match unrequested_shallow_updates {
                    UnrequestedShallowUpdates::Reject => {
                        bail!(validation(
                            "Receiving objects from shallow remotes is prohibited due to the value of `clone.rejectShallow`"
                        ));
                    }
                    UnrequestedShallowUpdates::Accept => {
                        let lock = acquire_shallow_lock(&shallow_file, shared_repository_permissions)?;
                        let current = FileStamp::at(&shallow_file, Symlinks::Follow)
                            .or_raise(|| message("Could not recheck the 'shallow' file under lock"))?;
                        if current != shallow_stamp {
                            bail!(validation("The 'shallow' file changed during fetch negotiation"));
                        }
                        shallow_lock = Some(lock);
                    }
                    UnrequestedShallowUpdates::KeepLocal => {
                        let boundary_change = || {
                            validation("The remote requires changing shallow boundaries, but no change was requested")
                        };
                        let mut remote_shallow_roots = Vec::new();
                        for update in shallow_updates {
                            let ShallowUpdate::Shallow(commit_id) = update else {
                                bail!(boundary_change());
                            };
                            if !shallow_commits.as_ref().is_some_and(|commits| {
                                commits.head == *commit_id || commits.tail.binary_search(commit_id).is_ok()
                            }) {
                                remote_shallow_roots.push(*commit_id);
                            }
                        }
                        if !remote_shallow_roots.is_empty()
                            && !negotiate.has_local_commit_history(&remote_shallow_roots, should_interrupt)?
                        {
                            bail!(boundary_change());
                        }
                    }
                }
            }

            let (mut reader, may_read_to_end) =
                consume_received_pack(reader, consume_pack, &mut progress, should_interrupt)?;

            if may_read_to_end {
                // Assure the final flush packet is consumed.
                let has_read_to_end = reader.stopped_at().is_some();
                if !has_read_to_end {
                    read_remaining(&mut reader)
                        .await
                        .or_raise(|| message("Failed to read remaining bytes in stream"))?;
                }
            }
            drop(reader);

            if let Some(shallow_lock) = shallow_lock
                && !shallow_updates.is_empty()
            {
                gix_shallow::write(shallow_lock, shallow_commits, shallow_updates).or_raise(|| {
                    message("Could not write 'shallow' file to incorporate remote updates after fetching")
                })?;
            }
            Ok(Some(Outcome {
                last_response: previous_response,
                negotiate: NegotiateOutcome { action, rounds },
            }))
        }
    }
}

#[crate::bisync::only_async]
fn consume_received_pack<R>(
    reader: R,
    consume: impl FnOnce(&mut dyn std::io::BufRead, &mut dyn DynNestedProgress, &(dyn Fn() -> bool + Sync)) -> Result<bool>,
    progress: &mut dyn DynNestedProgress,
    should_interrupt: &(dyn Fn() -> bool + Sync),
) -> Result<(R, bool)>
where
    R: crate::futures_io::AsyncBufRead + Unpin,
{
    let mut reader = crate::futures_lite::io::BlockOn::new(reader);
    let may_read_to_end = consume(&mut reader, progress, should_interrupt)
        .or_raise(|| message("Failed to consume the pack sent by the remote"))?;
    Ok((reader.into_inner(), may_read_to_end))
}

#[crate::bisync::only_sync]
fn consume_received_pack<R>(
    mut reader: R,
    consume: impl FnOnce(&mut dyn std::io::BufRead, &mut dyn DynNestedProgress, &(dyn Fn() -> bool + Sync)) -> Result<bool>,
    progress: &mut dyn DynNestedProgress,
    should_interrupt: &(dyn Fn() -> bool + Sync),
) -> Result<(R, bool)>
where
    R: std::io::BufRead,
{
    let may_read_to_end = consume(&mut reader, progress, should_interrupt)
        .or_raise(|| message("Failed to consume the pack sent by the remote"))?;
    Ok((reader, may_read_to_end))
}

#[crate::bisync::only_async]
async fn read_remaining(reader: &mut (impl crate::futures_io::AsyncRead + Unpin)) -> std::io::Result<()> {
    crate::futures_lite::io::copy(reader, &mut crate::futures_lite::io::sink())
        .await
        .map(|_| ())
}

#[crate::bisync::only_sync]
fn read_remaining(reader: &mut impl std::io::Read) -> std::io::Result<()> {
    std::io::copy(reader, &mut std::io::sink()).map(|_| ())
}

fn acquire_shallow_lock(
    shallow_file: &Path,
    shared_repository_permissions: SharedPermissions,
) -> Result<gix_lock::File> {
    gix_lock::File::acquire_to_update_resource(
        shallow_file,
        gix_lock::acquire::Fail::Immediately,
        None,
        shared_repository_permissions,
    )
    .or_raise(|| message("'shallow' file could not be locked in preparation for writing changes"))
}

struct ShallowState {
    commits: Option<nonempty::NonEmpty<gix_hash::ObjectId>>,
    lock: Option<gix_lock::File>,
    stamp: Option<FileStamp>,
}

fn add_shallow_args(
    args: &mut Arguments,
    shallow: &Shallow,
    shallow_file: &std::path::Path,
    object_hash: gix_hash::Kind,
    shared_repository_permissions: SharedPermissions,
) -> Result<ShallowState> {
    let expect_change = *shallow != Shallow::NoChange;
    let shallow_lock = expect_change
        .then(|| acquire_shallow_lock(shallow_file, shared_repository_permissions))
        .transpose()?;

    let (shallow_commits, stamp) = match FileStamp::open(shallow_file, Symlinks::Follow)
        .or_raise(|| message("Could not open 'shallow' file to send current shallow boundary"))?
    {
        Some((file, stamp)) => (gix_shallow::read_from(file, object_hash)?, Some(stamp)),
        None => (None, None),
    };
    if (shallow_commits.is_some() || expect_change) && !args.can_use_shallow() {
        // NOTE: if this is an issue, we can always unshallow the repo ourselves.
        bail!(validation(
            "Server lack feature \"shallow\": shallow clones need server support to remain shallow, otherwise bigger than expected packs are sent effectively unshallowing the repository"
        ));
    }
    if let Some(shallow_commits) = &shallow_commits {
        for commit in shallow_commits.iter() {
            args.shallow(commit);
        }
    }
    match shallow {
        Shallow::NoChange => {}
        Shallow::DepthAtRemote(commits) => args.deepen(commits.get() as usize),
        Shallow::Deepen(commits) => {
            args.deepen(*commits as usize);
            args.deepen_relative();
        }
        Shallow::Since { cutoff } => {
            args.deepen_since(cutoff.seconds);
        }
        Shallow::Exclude {
            remote_refs,
            since_cutoff,
        } => {
            if let Some(cutoff) = since_cutoff {
                args.deepen_since(cutoff.seconds);
            }
            for ref_ in remote_refs {
                args.deepen_not(ref_.as_ref().as_bstr());
            }
        }
    }
    Ok(ShallowState {
        commits: shallow_commits,
        lock: shallow_lock,
        stamp,
    })
}

fn setup_remote_progress<'a, F: FnMut(bool, &[u8]) -> std::io::Result<()>>(
    progress: &mut dyn gix_utils::progress::DynNestedProgress,
    reader: &mut Box<dyn ExtendedBufRead<'a> + Unpin + 'a>,
    should_interrupt: &'a (dyn Fn() -> bool + Sync),
    callback: &'a Mutable<RemoteProgress<F>>,
) {
    reader.set_progress_handler_raw(Some(Box::new({
        let mut remote_progress = progress.add_child_with_id("remote".to_string(), ProgressId::RemoteProgress.into());
        move |is_err: bool, data: &[u8]| {
            let mut state = lock(callback);
            if state.error.is_some() {
                return std::ops::ControlFlow::Break(());
            }
            if let Err(error) = (state.callback)(is_err, data) {
                state.error = Some(error);
                return std::ops::ControlFlow::Break(());
            }
            drop(state);
            let text = data.strip_suffix(b"\n").unwrap_or(data);
            crate::RemoteProgress::translate_to_progress(is_err, text, &mut remote_progress);
            if should_interrupt() {
                std::ops::ControlFlow::Break(())
            } else {
                std::ops::ControlFlow::Continue(())
            }
        }
    }) as HandleProgress<'a>));
}
