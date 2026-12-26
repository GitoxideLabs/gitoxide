//!
#![allow(clippy::empty_docs)]

use gix_hash::ObjectId;
pub use gix_object::Kind;

use crate::{Blob, Commit, Error, Id, Object, ObjectDetached, Result, Tag, Tree};

pub(crate) mod cache {
    pub use gix_pack::cache::object::MemoryCappedHashmap;
}

///
pub mod blob;
///
pub mod commit;
mod impls;
pub mod peel;
mod tag;
///
pub mod tree;

impl ObjectDetached {
    /// Infuse this owned object with `repo` access.
    pub fn attach(self, repo: &crate::Repository) -> Object<'_> {
        Object {
            id: self.id,
            kind: self.kind,
            data: self.data,
            repo,
        }
    }
}

impl std::fmt::Debug for ObjectDetached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use gix_object::Kind::*;
        let type_name = match self.kind {
            Blob => "Blob",
            Commit => "Commit",
            Tree => "Tree",
            Tag => "Tag",
        };
        write!(f, "{}({})", type_name, self.id)
    }
}

/// Consuming conversions to attached object kinds.
impl<'repo> Object<'repo> {
    pub(crate) fn from_data(
        id: impl Into<ObjectId>,
        kind: Kind,
        data: Vec<u8>,
        repo: &'repo crate::Repository,
    ) -> Self {
        Object {
            id: id.into(),
            kind,
            data,
            repo,
        }
    }

    /// Return the owning repository.
    pub fn repo(&self) -> &'repo crate::Repository {
        self.repo
    }

    /// Transform this object into a blob, or panic if it is none.
    pub fn into_blob(self) -> Blob<'repo> {
        self.try_into().expect("Object must be a blob")
    }

    /// Transform this object into a tree, or panic if it is none.
    pub fn into_tree(self) -> Tree<'repo> {
        self.try_into().expect("Object must be a tree")
    }

    /// Transform this object into a commit, or panic if it is none.
    pub fn into_commit(self) -> Commit<'repo> {
        self.try_into().expect("Object must be a commit")
    }

    /// Transform this object into a tag, or panic if it is none.
    pub fn into_tag(self) -> Tag<'repo> {
        self.try_into().expect("Object must be a tag")
    }

    /// Transform this object into a commit, or return an error if it has another kind.
    pub fn try_into_commit(self) -> Result<Commit<'repo>> {
        self.try_into().map_err(|this: Self| {
            Error::from_error(gix_error::validation(format!(
                "Object named {} was supposed to be of kind {}, but was kind {}.",
                this.id,
                Kind::Commit,
                this.kind
            )))
        })
    }

    /// Transform this object into a tag, or return an error if it has another kind.
    pub fn try_into_tag(self) -> Result<Tag<'repo>> {
        self.try_into().map_err(|this: Self| {
            Error::from_error(gix_error::validation(format!(
                "Object named {} was supposed to be of kind {}, but was kind {}.",
                this.id,
                Kind::Tag,
                this.kind
            )))
        })
    }

    /// Transform this object into a tree, or return an error if it has another kind.
    pub fn try_into_tree(self) -> Result<Tree<'repo>> {
        self.try_into().map_err(|this: Self| {
            Error::from_error(gix_error::validation(format!(
                "Object named {} was supposed to be of kind {}, but was kind {}.",
                this.id,
                Kind::Tree,
                this.kind
            )))
        })
    }

    /// Transform this object into a blob, or return an error if it has another kind.
    pub fn try_into_blob(self) -> Result<Blob<'repo>> {
        self.try_into().map_err(|this: Self| {
            Error::from_error(gix_error::validation(format!(
                "Object named {} was supposed to be of kind {}, but was kind {}.",
                this.id,
                Kind::Blob,
                this.kind
            )))
        })
    }
}

impl Object<'_> {
    /// Create an owned instance of this object, copying our data in the process.
    pub fn detached(&self) -> ObjectDetached {
        ObjectDetached {
            id: self.id,
            kind: self.kind,
            data: self.data.clone(),
        }
    }

    /// Sever the connection to the `Repository` and turn this instance into a standalone object.
    pub fn detach(self) -> ObjectDetached {
        self.into()
    }
}

/// Conversions to detached, lower-level object types.
impl<'repo> Object<'repo> {
    /// Obtain a fully parsed commit whose fields reference our data buffer,
    ///
    /// # Panic
    ///
    /// - this object is not a commit
    /// - the commit could not be decoded
    pub fn to_commit_ref(&self) -> gix_object::CommitRef<'_> {
        self.try_to_commit_ref().expect("BUG: need a commit")
    }

    /// Obtain a fully parsed commit whose fields reference our data buffer.
    pub fn try_to_commit_ref(&self) -> Result<gix_object::CommitRef<'_>> {
        gix_object::Data::new(&self.data, self.kind, self.id.kind())
            .decode()?
            .into_commit()
            .ok_or_else(|| {
                Error::from_error(gix_error::validation(format!(
                    "Expected object type {}, but got {}",
                    gix_object::Kind::Commit,
                    self.kind
                )))
            })
    }

    /// Decode this commit and obtain its exact signed bytes in one parsing pass.
    ///
    /// See [`gix_object::CommitRef::from_bytes_with_signed_data()`] for the signature selection.
    pub fn try_to_commit_ref_with_signed_data(
        &self,
    ) -> Result<(gix_object::CommitRef<'_>, Option<gix_object::signature::SignedData<'_>>)> {
        if self.kind != Kind::Commit {
            return Err(Error::from_error(gix_error::validation(format!(
                "Expected object type {}, but got {}",
                Kind::Commit,
                self.kind
            ))));
        }
        gix_object::CommitRef::from_bytes_with_signed_data(&self.data, self.id.kind())
    }

    /// Obtain an iterator over commit tokens like in [`to_commit_iter()`][Object::try_to_commit_ref_iter()].
    ///
    /// # Panic
    ///
    /// - this object is not a commit
    pub fn to_commit_ref_iter(&self) -> gix_object::CommitRefIter<'_> {
        gix_object::Data::new(&self.data, self.kind, self.id.kind())
            .try_into_commit_iter()
            .expect("BUG: This object must be a commit")
    }

    /// Obtain a commit token iterator from the data in this instance, if it is a commit.
    pub fn try_to_commit_ref_iter(&self) -> Option<gix_object::CommitRefIter<'_>> {
        gix_object::Data::new(&self.data, self.kind, self.id.kind()).try_into_commit_iter()
    }

    /// Obtain a tag token iterator from the data in this instance.
    ///
    /// # Panic
    ///
    /// - this object is not a tag
    pub fn to_tag_ref_iter(&self) -> gix_object::TagRefIter<'_> {
        gix_object::Data::new(&self.data, self.kind, self.id.kind())
            .try_into_tag_iter()
            .expect("BUG: this object must be a tag")
    }

    /// Obtain a tag token iterator from the data in this instance.
    ///
    /// # Panic
    ///
    /// - this object is not a tag
    pub fn try_to_tag_ref_iter(&self) -> Option<gix_object::TagRefIter<'_>> {
        gix_object::Data::new(&self.data, self.kind, self.id.kind()).try_into_tag_iter()
    }

    /// Obtain a tag object from the data in this instance.
    ///
    /// # Panic
    ///
    /// - this object is not a tag
    /// - the tag could not be decoded
    pub fn to_tag_ref(&self) -> gix_object::TagRef<'_> {
        self.try_to_tag_ref().expect("BUG: need tag")
    }

    /// Obtain a fully parsed tag object whose fields reference our data buffer.
    pub fn try_to_tag_ref(&self) -> Result<gix_object::TagRef<'_>> {
        gix_object::Data::new(&self.data, self.kind, self.id.kind())
            .decode()?
            .into_tag()
            .ok_or_else(|| {
                gix_error::message!("Expected object type {}, but got {}", gix_object::Kind::Tag, self.kind)
                    .validation_error()
            })
    }

    /// Return the attached id of this object.
    pub fn id(&self) -> Id<'repo> {
        Id::from_id(self.id, self.repo)
    }
}
