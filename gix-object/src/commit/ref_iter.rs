use gix_error::{ErrorExt, OptionExt, Result, ensure};
use std::{borrow::Cow, ops::Range};

use bstr::BStr;
use gix_hash::{ObjectId, oid};

use crate::{
    CommitRefIter,
    commit::{decode, signature_field_name},
    parse,
    signature::SignedData,
};

#[derive(Copy, Clone)]
pub(crate) enum SignatureKind {
    Author,
    Committer,
}

#[derive(Default, Copy, Clone)]
pub(crate) enum State {
    #[default]
    Tree,
    Parents,
    Signature {
        of: SignatureKind,
    },
    Encoding,
    ExtraHeaders,
    Done,
}

/// Lifecycle
impl<'a> CommitRefIter<'a> {
    /// Create a commit iterator from the given `data`, using `object_hash` to know
    /// what kind of hash to expect for validation.
    pub fn from_bytes(data: &'a [u8], hash_kind: gix_hash::Kind) -> CommitRefIter<'a> {
        CommitRefIter {
            data,
            state: State::default(),
            hash_kind,
        }
    }
}

/// Access
impl<'a> CommitRefIter<'a> {
    /// Parse `data` as commit and return its active signature, along with bytes excluding both Git
    /// signature headers (`gpgsig` and `gpgsig-sha256`) as [`SignedData`], or `None` if the commit isn't signed
    /// for `hash_kind`. All hashes in `data` are parsed as `hash_kind`. Duplicate active signature headers
    /// are rejected as ambiguous.
    ///
    /// This allows the caller to validate the signature by passing the signed data along with the signature back to the program
    /// that created it.
    pub fn signature(data: &'a [u8], hash_kind: gix_hash::Kind) -> Result<Option<(Cow<'a, BStr>, SignedData<'a>)>> {
        let mut signature = None;
        let mut ranges = smallvec::SmallVec::<[Range<usize>; 2]>::new();

        let mut tokens = Self::from_bytes(data, hash_kind);
        while let Some(token) = tokens.next() {
            if let Token::ExtraHeader((name, value)) = token?
                && super::is_signature_field(name)
            {
                // A remaining continuation means parsing stopped before its missing LF.
                ensure!(!tokens.data.starts_with(parse::SPACE), crate::decode::empty_error());
                if name == signature_field_name(hash_kind) {
                    gix_error::ensure!(
                        signature.is_none(),
                        gix_error::validation("Duplicate active commit signature header")
                    );
                    signature = Some(value);
                }
                // The borrowed name starts at the signature field, after any ignored lines.
                let start = name.as_ptr().addr() - data.as_ptr().addr();
                ranges.push(start..data.len() - tokens.data.len());
            }
        }

        Ok(signature.and_then(|signature| SignedData::excluding(data, ranges).map(|data| (signature, data))))
    }

    /// Returns the object id of this commits tree if it is the first function called and if there is no error in decoding
    /// the data.
    ///
    /// Note that this method must only be called once or else will always return None while consuming a single token.
    /// Errors are coerced into options, hiding whether there was an error or not. The caller should assume an error if they
    /// call the method as intended. Such a squelched error cannot be recovered unless the objects data is retrieved and parsed again.
    /// `next()`.
    pub fn tree_id(&mut self) -> Result<ObjectId> {
        let tree_id = self.next().ok_or_raise(missing_field)??;
        Token::try_into_id(tree_id).ok_or_raise(missing_field)
    }

    /// Return all `parent_ids` as iterator.
    ///
    /// Parsing errors are ignored quietly.
    pub fn parent_ids(self) -> impl Iterator<Item = gix_hash::ObjectId> + 'a {
        self.filter_map(|t| match t {
            Ok(Token::Parent { id }) => Some(id),
            _ => None,
        })
    }

    /// Returns all signatures, first the author, then the committer, if there is no decoding error.
    ///
    /// Errors are coerced into options, hiding whether there was an error or not. The caller knows if there was an error or not
    /// if not exactly two signatures were iterable.
    /// Errors are not the common case - if an error needs to be detectable, use this instance as iterator.
    pub fn signatures(self) -> impl Iterator<Item = gix_actor::SignatureRef<'a>> + 'a {
        self.filter_map(|t| match t {
            Ok(Token::Author { signature } | Token::Committer { signature }) => Some(signature),
            _ => None,
        })
    }

    /// Returns the committer signature if there is no decoding error.
    pub fn committer(mut self) -> Result<gix_actor::SignatureRef<'a>> {
        self.find_map(|t| match t {
            Ok(Token::Committer { signature }) => Some(Ok(signature)),
            Err(err) => Some(Err(err)),
            _ => None,
        })
        .ok_or_raise(missing_field)?
    }

    /// Returns the author signature if there is no decoding error.
    ///
    /// It may contain white space surrounding it, and is exactly as parsed.
    pub fn author(mut self) -> Result<gix_actor::SignatureRef<'a>> {
        self.find_map(|t| match t {
            Ok(Token::Author { signature }) => Some(Ok(signature)),
            Err(err) => Some(Err(err)),
            _ => None,
        })
        .ok_or_raise(missing_field)?
    }

    /// Returns the message if there is no decoding error.
    ///
    /// The message borrows all bytes after the blank line that separates it from the headers.
    /// The separator is excluded, but any leading or trailing whitespace in the message is preserved.
    ///
    /// The message is empty if the header block reaches EOF. This method checks that the remaining
    /// header lines end in LF and contain no NUL, without allocating to unfold multi-line values.
    pub fn message(mut self) -> Result<&'a BStr> {
        while !self.data.is_empty() {
            if let Token::Message(message) = Self::parse_token::<true>(&mut self.data, &mut self.state, self.hash_kind)?
            {
                return Ok(message);
            }
        }
        Ok(Default::default())
    }
}

fn missing_field() -> gix_error::Message {
    crate::decode::empty_error()
}

impl<'a> CommitRefIter<'a> {
    fn parse_token<const SKIP_EXTRA_HEADERS: bool>(
        input: &mut &'a [u8],
        state: &mut State,
        hash_kind: gix_hash::Kind,
    ) -> Result<Token<'a>> {
        use State::*;
        let parse_id = |hex: &[u8]| {
            ensure!(hex.len() == hash_kind.len_in_hex(), crate::decode::empty_error());
            ObjectId::from_hex(hex).map_err(|_| crate::decode::empty_error().raise())
        };
        Ok(match state {
            Tree => {
                let id = parse::header_field(input, b"tree", parse_id)?;
                *state = State::Parents;
                Token::Tree { id }
            }
            Parents => {
                if input.starts_with(b"parent ") {
                    let id = parse::header_field(input, b"parent", parse_id)?;
                    Token::Parent { id }
                } else {
                    *state = State::Signature {
                        of: SignatureKind::Author,
                    };
                    Self::parse_token::<SKIP_EXTRA_HEADERS>(input, state, hash_kind)?
                }
            }
            Signature { of } => {
                let who = *of;
                let field_name = match of {
                    SignatureKind::Author => {
                        *of = SignatureKind::Committer;
                        &b"author"[..]
                    }
                    SignatureKind::Committer => {
                        *state = State::Encoding;
                        &b"committer"[..]
                    }
                };
                let signature = parse::header_field(input, field_name, parse::signature)?;
                match who {
                    SignatureKind::Author => Token::Author { signature },
                    SignatureKind::Committer => Token::Committer { signature },
                }
            }
            Encoding => {
                *state = State::ExtraHeaders;
                if !SKIP_EXTRA_HEADERS && let Some(encoding) = decode::encoding(input)? {
                    Token::Encoding(encoding)
                } else {
                    Self::parse_token::<SKIP_EXTRA_HEADERS>(input, state, hash_kind)?
                }
            }
            ExtraHeaders => {
                if SKIP_EXTRA_HEADERS {
                    parse::skip_header_block(input)?;
                } else if let Some((name, value)) = parse::next_header_field(input)? {
                    return Ok(Token::ExtraHeader((name, value.unfold())));
                }
                *state = State::Done;
                Token::Message(decode::message(input)?)
            }
            Done => unreachable!("completed iterators have no data to parse"),
        })
    }
}

impl<'a> Iterator for CommitRefIter<'a> {
    type Item = Result<Token<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.data.is_empty() && !matches!(self.state, State::Encoding | State::ExtraHeaders) {
            return None;
        }
        let token = Self::parse_token::<false>(&mut self.data, &mut self.state, self.hash_kind);
        if token.is_err() {
            self.data = &[];
            self.state = State::Done;
        }
        Some(token)
    }
}

/// A token returned by the [commit iterator][CommitRefIter].
#[expect(missing_docs)]
#[derive(PartialEq, Eq, Debug, Hash, Ord, PartialOrd, Clone)]
pub enum Token<'a> {
    Tree {
        id: ObjectId,
    },
    Parent {
        id: ObjectId,
    },
    /// A person who authored the content of the commit.
    Author {
        signature: gix_actor::SignatureRef<'a>,
    },
    /// A person who committed the authors work to the repository.
    Committer {
        signature: gix_actor::SignatureRef<'a>,
    },
    Encoding(&'a BStr),
    ExtraHeader((&'a BStr, Cow<'a, BStr>)),
    Message(&'a BStr),
}

impl Token<'_> {
    /// Return the object id of this token if it's a [tree][Token::Tree] or a [parent commit][Token::Parent].
    pub fn id(&self) -> Option<&oid> {
        match self {
            Token::Tree { id } | Token::Parent { id } => Some(id.as_ref()),
            _ => None,
        }
    }

    /// Return the owned object id of this token if it's a [tree][Token::Tree] or a [parent commit][Token::Parent].
    pub fn try_into_id(self) -> Option<ObjectId> {
        match self {
            Token::Tree { id } | Token::Parent { id } => Some(id),
            _ => None,
        }
    }
}
