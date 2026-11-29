use std::io;

#[crate::bisync::only_async]
use crate::transport::client::async_io::ExtendedBufRead;
#[crate::bisync::only_sync]
use crate::transport::client::blocking_io::ExtendedBufRead;
#[crate::bisync::only_async]
use futures_lite::io::AsyncBufReadExt;
use gix_error::{Error, ErrorExt, OptionExt, Result, ResultExt, bail, corruption, message};
use gix_transport::{Protocol, client, client::MessageKind};

use crate::fetch::{
    Response,
    response::{Acknowledgement, ShallowUpdate, WantedRef, shallow_update_from_line, try_shallow_update_from_line},
};

#[crate::bisync::bisync]
async fn parse_v2_section<'a, T>(
    line: &mut String,
    reader: &mut impl ExtendedBufRead<'a>,
    res: &mut Vec<T>,
    parse: impl Fn(&str) -> Result<T>,
) -> Result<bool> {
    line.clear();
    while reader.readline_str(line).await.map_err(read_error)? != 0 {
        res.push(parse(line)?);
        line.clear();
    }
    Ok(end_of_v2_message(reader))
}

#[crate::bisync::bisync]
async fn parse_v2_shallow_section<'a>(
    reader: &mut (impl ExtendedBufRead<'a> + Unpin),
    shallows: &mut Vec<ShallowUpdate>,
    object_hash: gix_hash::Kind,
) -> Result<bool> {
    loop {
        // `fill_buf()` yields one packet payload after sideband handling, without requiring UTF-8.
        let line = reader.fill_buf().await.map_err(read_error)?;
        if line.is_empty() {
            return Ok(end_of_v2_message(reader));
        }
        let update = shallow_update_from_line(line, object_hash);
        let len = line.len();
        reader.consume(len);
        shallows.push(update?);
    }
}

fn end_of_v2_message<'a>(reader: &mut impl ExtendedBufRead<'a>) -> bool {
    if reader.stopped_at() == Some(MessageKind::Delimiter) {
        reader.reset(Protocol::V2);
        false
    } else {
        true
    }
}

impl Response {
    /// Parse a response of the given `version` of the protocol from `reader`.
    ///
    /// `object_hash` is the negotiated object format and determines the hex width of `shallow` and `unshallow` IDs.
    ///
    /// `client_expects_pack` is only relevant for V1 connections. Set it when the client sent `done` or negotiated `no-done`,
    /// so that `ready` followed by `NAK` allows us to keep parsing until the pack. Otherwise `NAK` ends the round.
    /// This way of doing things allows us to exploit knowledge about more recent versions of the protocol, which keeps code easier
    /// and more localized without having to support all the cruft that there is.
    ///
    /// `wants_to_negotiate` should be `false` for clones which is when we don't have sent any haves. The reason for this flag to exist
    /// is to predict how to parse V1 output only, and neither `client_expects_pack` nor `wants_to_negotiate` are relevant for V2.
    /// This ugliness is in place to avoid having to resort to an [an even more complex ugliness](https://github.com/git/git/blob/9e49351c3060e1fa6e0d2de64505b7becf157f28/fetch-pack.c#L583-L594)
    /// that `git` has to use to predict how many acks are supposed to be read. We also genuinely hope that this covers it all….
    #[crate::bisync::bisync]
    pub async fn from_line_reader<'a>(
        version: Protocol,
        object_hash: gix_hash::Kind,
        reader: &mut (impl ExtendedBufRead<'a> + Unpin),
        client_expects_pack: bool,
        wants_to_negotiate: bool,
    ) -> Result<Response> {
        match version {
            Protocol::V0 | Protocol::V1 => {
                let mut line = String::new();
                let mut acks = Vec::<Acknowledgement>::new();
                let mut shallows = Vec::<ShallowUpdate>::new();
                let mut saw_ready = false;
                let has_pack = 'lines: loop {
                    line.clear();
                    let peeked_line = match reader.peek_data_line().await {
                        Some(Ok(Ok(line))) => line,
                        // This special case (hang/block forever) deals with a single NAK being a legitimate EOF sometimes
                        // Note that this might block forever in stateful connections as there it's not really clear
                        // if something will be following or not by just looking at the response. Instead you have to know
                        // [a lot](https://github.com/git/git/blob/9e49351c3060e1fa6e0d2de64505b7becf157f28/fetch-pack.c#L583-L594)
                        // to deal with this correctly.
                        // For now this is acceptable, as V2 can be used as a workaround, which also is the default.
                        Some(Err(err)) if err.kind() == io::ErrorKind::UnexpectedEof => break 'lines false,
                        Some(Err(err)) => return Err(read_error(err)),
                        Some(Ok(Err(err))) => return Err(transport_error(err)),
                        None => {
                            // maybe we saw a shallow flush packet, let's reset and retry
                            debug_assert_eq!(
                                reader.stopped_at(),
                                Some(MessageKind::Flush),
                                "If this isn't a flush packet, we don't know what's going on"
                            );
                            reader.readline_str(&mut line).await.map_err(read_error)?;
                            reader.reset(Protocol::V1);
                            match reader.peek_data_line().await {
                                Some(Ok(Ok(line))) => line,
                                Some(Err(err)) => return Err(read_error(err)),
                                Some(Ok(Err(err))) => return Err(transport_error(err)),
                                None => break 'lines false, // EOF
                            }
                        }
                    };

                    if let Some(update) = try_shallow_update_from_line(peeked_line, object_hash) {
                        shallows.push(update?);
                        // V1 shallow lines are not sidebanded. Consume the packet without validating the ignored suffix.
                        reader
                            .readline()
                            .await
                            .ok_or_raise(|| corruption("Could not read the peeked shallow packet"))?
                            .map_err(read_error)?
                            .or_raise(|| message("Failed to read the shallow packet"))?;
                    } else {
                        if Response::parse_v1_ack_or_assume_pack(&mut acks, peeked_line) {
                            break 'lines true;
                        }
                        assert_ne!(
                            reader.readline_str(&mut line).await.map_err(read_error)?,
                            0,
                            "consuming a peeked line works"
                        );
                    }
                    // With no-done negotiated, ready promises a pack even before the client sends done.
                    saw_ready |= matches!(acks.last(), Some(Acknowledgement::Ready));
                    if let Some(Acknowledgement::Nak) = acks.last().filter(|_| !client_expects_pack || !saw_ready) {
                        if !wants_to_negotiate {
                            continue;
                        }
                        break 'lines false;
                    }
                };
                Ok(Response {
                    acks,
                    shallows,
                    wanted_refs: vec![],
                    has_pack,
                })
            }
            Protocol::V2 => {
                // NOTE: We only read acknowledgements and scrub to the pack file, until we have use for the other features
                let mut line = String::new();
                reader.reset(Protocol::V2);
                let mut acks = Vec::<Acknowledgement>::new();
                let mut shallows = Vec::<ShallowUpdate>::new();
                let mut wanted_refs = Vec::<WantedRef>::new();
                let has_pack = 'section: loop {
                    line.clear();
                    if reader.readline_str(&mut line).await.map_err(read_error)? == 0 {
                        return Err(read_error(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "Could not read message headline",
                        )));
                    }

                    match line.trim_end() {
                        "acknowledgments" => {
                            if parse_v2_section(&mut line, reader, &mut acks, Acknowledgement::from_line).await? {
                                break 'section false;
                            }
                        }
                        "shallow-info" => {
                            if parse_v2_shallow_section(reader, &mut shallows, object_hash).await? {
                                break 'section false;
                            }
                        }
                        "wanted-refs" => {
                            if parse_v2_section(&mut line, reader, &mut wanted_refs, WantedRef::from_line).await? {
                                break 'section false;
                            }
                        }
                        "packfile" => {
                            // what follows is the packfile itself, which can be read with a sideband enabled reader
                            break 'section true;
                        }
                        _ => {
                            bail!("Unknown or unsupported header: {line:?}".corrupted());
                        }
                    }
                };
                Ok(Response {
                    acks,
                    shallows,
                    wanted_refs,
                    has_pack,
                })
            }
        }
    }
}

fn read_error(err: io::Error) -> Error {
    let err = if err.kind() == io::ErrorKind::Other {
        match err.into_inner() {
            Some(err) => match err.downcast::<gix_transport::packetline::read::Error>() {
                Ok(err) => {
                    return (*err).and_raise(message("Failed to read from line reader"));
                }
                Err(err) => io::Error::other(err),
            },
            None => io::ErrorKind::Other.into(),
        }
    } else {
        err
    };
    transport_error(err.into())
}

fn transport_error(err: client::Error) -> Error {
    err.and_raise(message("Failed to read from line reader"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn line_reader_io_preserves_classification() {
        let err = super::read_error(std::io::ErrorKind::ConnectionAborted.into());
        insta::assert_debug_snapshot!(err, "connection failures remain retryable while reading packet lines", @"
        Failed to read from line reader

        Caused by:
            0: An IO error occurred when talking to the server
            1: connection aborted
        ");
        assert!(
            err.can_retry_lenient(),
            "connection failures remain retryable while reading packet lines"
        );
        assert!(!err.can_retry(), "connection failures require the lenient policy");
        assert!(
            !err.is_retryable(),
            "wrapping I/O does not add an explicit retry marker"
        );

        let err = super::read_error(std::io::ErrorKind::OutOfMemory.into());
        insta::assert_debug_snapshot!(err, "memory exhaustion isn't retryable by the conservative policy", @"
        Failed to read from line reader

        Caused by:
            0: An IO error occurred when talking to the server
            1: out of memory
        ");
        assert!(
            !err.can_retry(),
            "memory exhaustion isn't retryable by the conservative policy"
        );
        assert!(err.can_retry_lenient(), "the lenient policy includes memory exhaustion");
        assert!(
            err.is_resource_exhausted(),
            "the allocation failure remains recognizable"
        );
    }
}
