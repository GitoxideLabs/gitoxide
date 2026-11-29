use bstr::{BString, ByteSlice};
use gix_error::{Error, OptionExt, Result, ResultExt, bail, corruption, message, unsupported};
use gix_transport::Protocol;

use crate::{command::Feature, fetch::Response};

fn unknown_line(line: impl std::fmt::Debug) -> Error {
    message!("Encountered an unknown line prefix in {line:?}").corrupted_error()
}

/// An 'ACK' line received from the server.
#[derive(PartialEq, Eq, Debug, Hash, Ord, PartialOrd, Clone, Copy)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Acknowledgement {
    /// The contained `id` is in common.
    Common(gix_hash::ObjectId),
    /// The server is ready to receive more lines.
    Ready,
    /// The server isn't ready yet.
    Nak,
}

pub use gix_shallow::Update as ShallowUpdate;

/// A wanted-ref line received from the server.
#[derive(PartialEq, Eq, Debug, Hash, Ord, PartialOrd, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct WantedRef {
    /// The object id of the wanted ref, as seen by the server.
    pub id: gix_hash::ObjectId,
    /// The name of the ref, as requested by the client as a `want-ref` argument.
    pub path: BString,
}

/// Parse a `ShallowUpdate` from a packet payload received from the server.
///
/// Read exactly the hex width of the negotiated `object_hash` after the command and ignore any remaining bytes,
/// just as Git does. Return an error if the command is unknown or its ID is short or invalid.
pub fn shallow_update_from_line(line: &[u8], object_hash: gix_hash::Kind) -> Result<ShallowUpdate> {
    try_shallow_update_from_line(line, object_hash).unwrap_or_else(|| Err(unknown_line(line.as_bstr())))
}

fn try_shallow_update_from_line(line: &[u8], object_hash: gix_hash::Kind) -> Option<Result<ShallowUpdate>> {
    let (hex, update): (_, fn(_) -> _) = if let Some(hex) = line.strip_prefix(b"shallow ") {
        (hex, ShallowUpdate::Shallow)
    } else {
        (line.strip_prefix(b"unshallow ")?, ShallowUpdate::Unshallow)
    };
    Some(shallow_id_from_hex(hex, object_hash).map(update))
}

pub(crate) fn shallow_id_from_hex(hex: &[u8], object_hash: gix_hash::Kind) -> Result<gix_hash::ObjectId> {
    // Git decodes a fixed-width ID and does not inspect the remaining bytes.
    let hex = hex
        .get(..object_hash.len_in_hex())
        .ok_or_raise(|| corruption("Shallow object ID is shorter than the advertised hash length"))?;
    gix_hash::ObjectId::from_hex(hex).or_raise(|| corruption("Could not decode shallow object ID"))
}

impl Acknowledgement {
    /// Parse an `Acknowledgement` from a `line` as received to the server.
    pub fn from_line(line: &str) -> Result<Acknowledgement> {
        let mut tokens = line.trim_end().splitn(3, ' ');
        match (tokens.next(), tokens.next(), tokens.next()) {
            (Some(first), id, description) => Ok(match first {
                "ready" => Acknowledgement::Ready, // V2
                "NAK" => Acknowledgement::Nak,     // V1
                "ACK" => {
                    let id = match id {
                        Some(id) => gix_hash::ObjectId::from_hex(id.as_bytes())
                            .or_raise(|| message!("Encountered an unknown line prefix in {line:?}").corrupted())?,
                        None => return Err(unknown_line(line)),
                    };
                    if let Some(description) = description {
                        match description {
                            "common" => {}
                            "ready" => return Ok(Acknowledgement::Ready),
                            _ => return Err(unknown_line(line)),
                        }
                    }
                    Acknowledgement::Common(id)
                }
                _ => return Err(unknown_line(line)),
            }),
            (None, _, _) => Err(unknown_line(line)),
        }
    }
    /// Returns the hash of the acknowledged object if this instance acknowledges a common one.
    pub fn id(&self) -> Option<&gix_hash::ObjectId> {
        match self {
            Acknowledgement::Common(id) => Some(id),
            _ => None,
        }
    }
}

impl WantedRef {
    /// Parse a `WantedRef` from a `line` as received from the server.
    pub fn from_line(line: &str) -> Result<WantedRef> {
        match line.trim_end().split_once(' ') {
            Some((id, path)) => {
                let id = gix_hash::ObjectId::from_hex(id.as_bytes())
                    .or_raise(|| message!("Encountered an unknown line prefix in {line:?}").corrupted())?;
                Ok(WantedRef { id, path: path.into() })
            }
            None => Err(unknown_line(line)),
        }
    }
}

impl Response {
    /// Return true if the response has a pack which can be read next.
    pub fn has_pack(&self) -> bool {
        self.has_pack
    }

    /// Return an error if the given `features` don't contain the required ones (the ones this implementation needs)
    /// for the given `version` of the protocol.
    ///
    /// Even though technically any set of features supported by the server could work, we only implement the ones that
    /// make it easy to maintain all versions with a single code base that aims to be and remain maintainable.
    pub fn check_required_features(version: Protocol, features: &[Feature]) -> Result {
        match version {
            Protocol::V0 | Protocol::V1 => {
                let has = |name: &str| features.iter().any(|f| f.0 == name);
                // Let's focus on V2 standards, and simply not support old servers to keep our code simpler
                if !has("multi_ack_detailed") {
                    bail!(unsupported(
                        "Currently we require feature \"multi_ack_detailed\", which is not supported by the server",
                    ));
                }
                // It's easy to NOT do sideband for us, but then again, everyone supports it.
                // CORRECTION: If sideband is off, it would send the packfile without packet line encoding,
                // which is nothing we ever want to deal with (despite it being more efficient). In V2, this
                // is not even an option anymore, sidebands are always present.
                if !has("side-band") && !has("side-band-64k") {
                    bail!(unsupported(
                        "Currently we require feature \"side-band OR side-band-64k\", which is not supported by the server"
                    ));
                }
            }
            Protocol::V2 => {}
        }
        Ok(())
    }

    /// Return all acknowledgements parsed from the server response.
    pub fn acknowledgements(&self) -> &[Acknowledgement] {
        &self.acks
    }

    /// Return all shallow updates from the server.
    pub fn shallow_updates(&self) -> &[ShallowUpdate] {
        &self.shallows
    }

    /// Append `updates` obtained during a [handshake](mod@crate::handshake).
    ///
    /// In V2, these are received as part of the pack, but V1 sends them early, so we
    /// offer to re-integrate them here.
    pub fn append_v1_shallow_updates(&mut self, updates: Option<Vec<ShallowUpdate>>) {
        self.shallows.extend(updates.into_iter().flatten());
    }

    /// Return all wanted refs parsed from the server response.
    pub fn wanted_refs(&self) -> &[WantedRef] {
        &self.wanted_refs
    }
}

#[cfg(any(feature = "async-client", feature = "blocking-client"))]
impl Response {
    /// with a friendly server, we just assume that a non-ack line is a pack line
    /// which is our hint to stop here.
    fn parse_v1_ack_or_assume_pack(acks: &mut Vec<Acknowledgement>, peeked_line: &[u8]) -> bool {
        match Acknowledgement::from_line(&String::from_utf8_lossy(peeked_line)) {
            Ok(ack) => match ack.id() {
                Some(id) => {
                    if !acks.iter().any(|a| a.id() == Some(id)) {
                        acks.push(ack);
                    }
                }
                None => acks.push(ack),
            },
            Err(_) => return true,
        }
        false
    }
}

#[cfg(any(feature = "async-client", feature = "blocking-client"))]
mod io;
