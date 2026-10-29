use std::{ops::DerefMut, path::PathBuf};

use gix_error::{ResultExt, bail, message};
use gix_odb::store::RefreshMode;
use gix_protocol::fetch::{Arguments, UnrequestedShallowUpdates, negotiate};
#[cfg(feature = "async-network-client")]
use gix_transport::client::async_io::Transport;
#[cfg(feature = "blocking-network-client")]
use gix_transport::client::blocking_io::Transport;

use crate::{
    Result,
    config::{
        cache::util::ApplyLeniency,
        tree::{Clone, Fetch},
    },
    remote::{
        connection::fetch::{PrepareDetached, config},
        fetch,
        fetch::{Outcome, Prepare, RefLogMessage, Status, negotiate::Algorithm, outcome, refs},
    },
};

impl<T> Prepare<'_, '_, T>
where
    T: Transport,
{
    /// Receive the pack and perform the operation as configured by git via `git-config` or overridden by various builder methods.
    /// Return `Ok(Outcome)` with an [`Outcome::status`] indicating if a change was made or not.
    ///
    /// Note that when in dry-run mode, we don't read the pack the server prepared, which leads the server to be hung up on unexpectedly.
    ///
    /// ### Negotiation
    ///
    /// "fetch.negotiationAlgorithm" describes algorithms `git` uses currently, with the default being `consecutive` and `skipping` being
    /// experimented with.
    /// Only alternates whose canonical path ends in `objects` can contribute refs from their parent repository.
    ///
    /// ### Pack `.keep` files
    ///
    /// That packs that are freshly written to the object database are vulnerable to garbage collection for the brief time that
    /// it takes between them being placed and the respective references to be written to disk which binds their objects to the
    /// commit graph, making them reachable.
    ///
    /// To circumvent this issue, a `.keep` file is created before any pack related file (i.e. `.pack` or `.idx`) is written,
    /// which indicates the garbage collector (like `git maintenance`, `git gc`) to leave the corresponding pack file alone.
    ///
    /// If there were any ref updates or the received pack was empty, the `.keep` file will be deleted automatically leaving
    /// in its place at `write_pack_bundle.keep_path` a `None`.
    /// However, if no ref-update happened the path will still be present in `write_pack_bundle.keep_path` and is expected to be handled by the caller.
    /// A known application for this behaviour is in `remote-helper` implementations which should send this path via `lock <path>` to stdout
    /// to inform git about the file that it will remove once it updated the refs accordingly.
    ///
    /// ### Deviation
    ///
    /// When **updating refs**, the `git-fetch` docs state the following:
    ///
    /// > Unlike when pushing with git-push, any updates outside of refs/{tags,heads}/* will be accepted without + in the refspec (or --force),
    /// > whether that’s swapping e.g. a tree object for a blob, or a commit for another commit that’s doesn’t have the previous commit
    /// > as an ancestor etc.
    ///
    /// We explicitly don't special case those refs and expect the caller to take control. Note that by its nature,
    /// force only applies to refs pointing to commits and if they don't, they will be updated either way in our
    /// implementation as well.
    ///
    /// ### Async Mode Shortcoming
    ///
    /// Currently, the entire process of resolving a pack is blocking the executor. This can be fixed using the `blocking` crate, but it
    /// didn't seem worth the tradeoff of having more complex code.
    ///
    /// ### Configuration
    ///
    /// - `gitoxide.userAgent` is read to obtain the application user agent for git servers and for HTTP servers as well.
    /// - A `gitoxide.core.shallowFile` or `GIT_SHALLOW_FILE` override is not supported, even if the fetch would not update the boundary.
    ///
    #[gix_protocol::bisync::bisync]
    pub async fn receive<P>(self, progress: P, should_interrupt: &(dyn Fn() -> bool + Sync)) -> Result<Outcome>
    where
        P: gix_utils::progress::NestedProgress,
        P::SubProgress: 'static,
    {
        self.receive_with_remote_progress(progress, |_, _| Ok(()), should_interrupt)
            .await
    }

    /// Like [`Self::receive()`], additionally forwarding unmodified server sideband packets.
    ///
    /// `remote_progress(is_error, bytes)` sees bytes before progress parsing, including partial
    /// lines and non-UTF-8 data. Returning an error stops the transfer and preserves its cause.
    #[gix_protocol::bisync::bisync]
    pub async fn receive_with_remote_progress<P>(
        self,
        progress: P,
        remote_progress: impl FnMut(bool, &[u8]) -> std::io::Result<()>,
        should_interrupt: &(dyn Fn() -> bool + Sync),
    ) -> Result<Outcome>
    where
        P: gix_utils::progress::NestedProgress,
        P::SubProgress: 'static,
    {
        let Prepare { inner, repo } = self;
        inner
            .receive_with_remote_progress(repo, progress, remote_progress, should_interrupt, false)
            .await
    }
}

impl<T> PrepareDetached<'_, T>
where
    T: Transport,
{
    #[gix_protocol::bisync::bisync]
    pub(crate) async fn receive<P>(
        self,
        repo: &crate::Repository,
        progress: P,
        should_interrupt: &(dyn Fn() -> bool + Sync),
        is_initial_clone: bool,
    ) -> Result<Outcome>
    where
        P: gix_utils::progress::NestedProgress,
        P::SubProgress: 'static,
    {
        self.receive_with_remote_progress(repo, progress, |_, _| Ok(()), should_interrupt, is_initial_clone)
            .await
    }

    #[gix_protocol::bisync::bisync]
    pub(crate) async fn receive_with_remote_progress<P>(
        mut self,
        repo: &crate::Repository,
        progress: P,
        remote_progress: impl FnMut(bool, &[u8]) -> std::io::Result<()>,
        should_interrupt: &(dyn Fn() -> bool + Sync),
        is_initial_clone: bool,
    ) -> Result<Outcome>
    where
        P: gix_utils::progress::NestedProgress,
        P::SubProgress: 'static,
    {
        if repo.shallow_file_override().is_some() {
            bail!(gix_error::unsupported(
                "Fetching with a shallow-file override is not supported; unset GIT_SHALLOW_FILE or gitoxide.core.shallowFile"
            ));
        }

        let ref_map = &self.ref_map;
        if !self.missing_refs_allowed && ref_map.is_missing_required_mapping() {
            let mut specs = ref_map.refspecs.clone();
            specs.extend(ref_map.extra_refspecs.clone());
            bail!(gix_error::validation(format!(
                "None of the refspec(s) {} matched any of the {} refs on the remote",
                specs
                    .iter()
                    .map(|spec| spec.to_ref().instruction().to_bstring().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                ref_map.remote_refs.len()
            )));
        }

        let mut con = self.con.take().expect("receive() can only be called once");
        let mut handshake = con.handshake.take().expect("receive() can only be called once");

        let expected_object_hash = repo.object_hash();
        if ref_map.object_hash != expected_object_hash {
            bail!(
                "Cannot fetch from a remote that uses {} while local repository uses {expected_object_hash} for object hashes".unsupported(),
                ref_map.object_hash
            );
        }

        let reject_shallow = Clone::REJECT_SHALLOW
            .enrich_error(
                repo.config
                    .resolved
                    .boolean_filter("clone.rejectShallow", repo.filter_config_section()),
            )
            .or_raise(|| message("Could not obtain configuration to learn if shallow remotes should be rejected"))?
            .unwrap_or(false);
        let fetch_options = gix_protocol::fetch::Options {
            shared_repository_permissions: repo.config.shared_repository_permissions,
            shallow_file: repo.common_dir().join("shallow"),
            shallow: &self.shallow,
            tags: con.remote.fetch_tags,
            unrequested_shallow_updates: if reject_shallow {
                UnrequestedShallowUpdates::Reject
            } else if is_initial_clone {
                UnrequestedShallowUpdates::Accept
            } else {
                UnrequestedShallowUpdates::KeepLocal
            },
        };
        let context = gix_protocol::fetch::Context {
            handshake: &mut handshake,
            transport: &mut con.transport.inner,
            user_agent: repo.config.user_agent_tuple(),
            trace_packetlines: con.trace,
        };

        let negotiator = repo
            .config
            .resolved
            .string(Fetch::NEGOTIATION_ALGORITHM)
            .map(|n| Fetch::NEGOTIATION_ALGORITHM.try_into_negotiation_algorithm(n))
            .transpose()
            .with_leniency(repo.config.lenient_config)?
            .unwrap_or(Algorithm::Consecutive)
            .into_negotiator();
        let graph_repo = {
            let mut r = repo.clone();
            // assure that checking for unknown server refs doesn't trigger ODB refreshes.
            r.objects.refresh = RefreshMode::Never;
            // we cache everything of importance in the graph and thus don't need an object cache.
            r.objects.unset_object_cache();
            r
        };
        let commit_graph = graph_repo.commit_graph_if_enabled().ok().flatten();
        let mut graph = graph_repo
            .revision_graph_with_commit_graph(None)?
            .with_owned_commit_graph(commit_graph);
        let alternates = repo.objects.store_ref().alternate_db_paths()?;
        let mut negotiate = Negotiate {
            repo: &graph_repo,
            refs: &graph_repo.refs,
            graph: &mut graph,
            alternates,
            ref_map,
            shallow: &self.shallow,
            tags: con.remote.fetch_tags,
            negotiator,
            open_options: repo.options.clone_with_trust(),
        };

        let write_pack_options = gix_pack::bundle::write::Options {
            decode_limits: repo.objects.store_ref().decode_limits(),
            thread_limit: config::index_threads(repo)?,
            index_version: config::pack_index_version(repo)?,
            iteration_mode: gix_pack::data::input::Mode::Verify,
            compression: repo.config.loose_compression,
            shared_repository_permissions: repo.config.shared_repository_permissions,
            pack_sync_method: repo.config.fsync.method_for(crate::config::fsync::Components::PACK),
            index_sync_method: repo
                .config
                .fsync
                .method_for(crate::config::fsync::Components::PACK_METADATA),
        };
        let mut write_pack_bundle = None;

        let res = gix_protocol::fetch_with_remote_progress(
            &mut negotiate,
            |reader, progress, should_interrupt| -> Result<bool> {
                let mut may_read_to_end = false;
                write_pack_bundle = if matches!(self.dry_run, fetch::DryRun::No) {
                    let res = gix_pack::Bundle::write_to_directory(
                        reader,
                        Some(&repo.objects.store_ref().path().join("pack")),
                        progress,
                        should_interrupt,
                        Some(Box::new({
                            let repo = repo.clone();
                            repo.objects
                        })),
                        repo.object_hash(),
                        write_pack_options,
                    )
                    .or_raise(|| message("Failed to write the received pack"))?;
                    repo.objects.store_ref().mark_disk_state_stale();
                    may_read_to_end = true;
                    Some(res)
                } else {
                    None
                };
                Ok(may_read_to_end)
            },
            progress,
            should_interrupt,
            context,
            fetch_options,
            remote_progress,
        )
        .await?;
        let negotiate = res.map(|v| outcome::Negotiate {
            graph: graph.detach(),
            rounds: v.negotiate.rounds,
        });

        if matches!(handshake.server_protocol_version, gix_protocol::transport::Protocol::V2) {
            gix_protocol::indicate_end_of_interaction(&mut con.transport.inner, con.trace)
                .await
                .ok();
        }

        let pruned = if self.prune {
            repo.prune_fetch_refs(
                &self.ref_map,
                fetch::prune::Options {
                    dry_run: matches!(self.dry_run, fetch::DryRun::Yes),
                },
            )?
        } else {
            Vec::new()
        };
        let update_refs = refs::update(
            repo,
            self.reflog_message
                .take()
                .unwrap_or_else(|| RefLogMessage::Prefixed { action: "fetch".into() }),
            &self.ref_map.mappings,
            con.remote.fetch_refspecs(),
            &self.ref_map.extra_refspecs,
            con.remote.fetch_tags,
            self.dry_run,
            self.write_packed_refs,
        )?;

        if let Some(bundle) = write_pack_bundle.as_mut()
            && (!update_refs.edits.is_empty() || bundle.index.num_objects == 0)
            && let Some(path) = bundle.keep_path.take()
        {
            std::fs::remove_file(&path).or_raise(|| message!("Failed to remove .keep file at {:?}", path.display()))?;
        }

        let out = Outcome {
            handshake,
            pruned,
            ref_map: std::mem::take(&mut self.ref_map),
            status: match write_pack_bundle {
                Some(write_pack_bundle) => Status::Change {
                    write_pack_bundle,
                    update_refs,
                    negotiate: negotiate.expect("if we have a pack, we always negotiated it"),
                },
                None => Status::NoPackReceived {
                    dry_run: matches!(self.dry_run, fetch::DryRun::Yes),
                    negotiate,
                    update_refs,
                },
            },
        };
        Ok(out)
    }
}

struct Negotiate<'a, 'b, 'c> {
    repo: &'a crate::Repository,
    refs: &'a gix_ref::file::Store,
    graph: &'a mut gix_negotiate::Graph<'b, 'c>,
    alternates: Vec<PathBuf>,
    ref_map: &'a gix_protocol::fetch::RefMap,
    shallow: &'a gix_protocol::fetch::Shallow,
    tags: gix_protocol::fetch::Tags,
    negotiator: Box<dyn gix_negotiate::Negotiator>,
    open_options: crate::open::Options,
}

impl gix_protocol::fetch::Negotiate for Negotiate<'_, '_, '_> {
    fn mark_complete_and_common_ref(&mut self) -> Result<gix_protocol::fetch::negotiate::Action> {
        negotiate::mark_complete_and_common_ref(
            &self.repo.objects,
            self.refs,
            {
                let alternates = std::mem::take(&mut self.alternates);
                let open_options = self.open_options.clone_with_trust();
                move || {
                    Ok(alternates
                        .into_iter()
                        .filter(|path| path.ends_with("objects"))
                        .filter_map(move |path| {
                            crate::open_opts(path.parent()?, open_options.clone_without_trust().open_path_as_is(true))
                                .ok()
                        })
                        .map(|repo| (repo.refs, repo.objects)))
                }
            },
            self.negotiator.deref_mut(),
            &mut *self.graph,
            self.ref_map,
            self.shallow,
            negotiate::make_refmapping_ignore_predicate(self.tags, self.ref_map),
        )
    }

    fn add_wants(&mut self, arguments: &mut Arguments, remote_ref_target_known: &[bool]) -> bool {
        negotiate::add_wants(
            &self.repo.objects,
            arguments,
            self.ref_map,
            remote_ref_target_known,
            self.shallow,
            negotiate::make_refmapping_ignore_predicate(self.tags, self.ref_map),
        )
    }

    fn has_local_commit_history(
        &mut self,
        commit_ids: &[gix_hash::ObjectId],
        should_interrupt: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool> {
        let result = self
            .repo
            .rev_walk(commit_ids.iter().copied())
            .use_commit_graph(false)
            .all()?
            .try_for_each(|item| {
                if should_interrupt() {
                    bail!(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "Checking the history of remote shallow boundaries was interrupted",
                    ));
                }
                item.map(|_| ())
            });
        match result {
            Ok(()) => Ok(true),
            // The walk treats local shallow commits as roots, so their missing parents don't count.
            Err(err) if err.is_not_found() => Ok(false),
            Err(err) => Err(err),
        }
    }

    fn one_round(
        &mut self,
        state: &mut negotiate::one_round::State,
        arguments: &mut Arguments,
        previous_response: Option<&gix_protocol::fetch::Response>,
    ) -> Result<(negotiate::Round, bool)> {
        negotiate::one_round(
            self.negotiator.deref_mut(),
            &mut *self.graph,
            state,
            arguments,
            previous_response,
        )
    }
}
