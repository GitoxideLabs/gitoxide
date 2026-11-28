use std::{borrow::Cow, collections::HashMap};

use bstr::{BStr, BString};

use crate::{
    File,
    file::{self, SectionId, SectionLookup},
    lookup::existing::Missing,
    parse::section,
};

/// Return the key for looking up the section `name`, which is in lower-case as section names are case-insensitive.
///
/// It's borrowed if `name` is in lower-case already.
fn lookup_key(name: &BStr) -> Cow<'_, BStr> {
    if name.iter().any(u8::is_ascii_uppercase) {
        Cow::Owned(name.to_ascii_lowercase().into())
    } else {
        Cow::Borrowed(name)
    }
}

/// Private helper functions
impl File {
    /// Adds a new section to the config file, returning the section id of the newly added section.
    pub(crate) fn push_section_internal(&mut self, mut section: file::SectionData) -> SectionId {
        let new_section_id = self.allocate_section_id();
        section.id = new_section_id;

        let lookup_name = lookup_key(section.header.name.as_bstr_in(&self.backing)).into_owned();
        let subsection_name = section.header.subsection_name(&self.backing).map(ToOwned::to_owned);
        self.sections.insert(new_section_id, section);
        let lookup = self.section_lookup_tree.entry(lookup_name).or_default();
        lookup.all.push(new_section_id);
        match subsection_name {
            Some(name) => lookup.by_subsection.entry(name).or_default().push(new_section_id),
            None => lookup.without_subsection.push(new_section_id),
        }
        self.section_order.push(new_section_id);
        new_section_id
    }

    /// Inserts `section` at position `order` of the section order, and maintains correct ordering in all lookup
    /// structures. `is_earlier(id)` tells if the section with `id` is located before `order`.
    pub(crate) fn insert_section_at(
        &mut self,
        mut section: file::SectionData,
        order: usize,
        is_earlier: impl Fn(&SectionId) -> bool,
    ) -> SectionId {
        let new_section_id = self.allocate_section_id();
        section.id = new_section_id;
        let lookup_name = lookup_key(section.header.name.as_bstr_in(&self.backing)).into_owned();
        let subsection_name = section.header.subsection_name(&self.backing).map(ToOwned::to_owned);
        self.sections.insert(new_section_id, section);
        self.section_order.insert(order, new_section_id);

        let lookup = self.section_lookup_tree.entry(lookup_name).or_default();
        insert_id_in_order(&mut lookup.all, &is_earlier, new_section_id);
        let ids = match subsection_name {
            Some(name) => lookup.by_subsection.entry(name).or_default(),
            None => &mut lookup.without_subsection,
        };
        insert_id_in_order(ids, &is_earlier, new_section_id);
        new_section_id
    }

    /// Returns the mapping between section and subsection name to section ids.
    pub(crate) fn section_ids_by_name_and_subname<'a>(
        &'a self,
        section_name: &str,
        subsection_name: Option<&BStr>,
    ) -> Result<impl ExactSizeIterator<Item = SectionId> + DoubleEndedIterator + 'a + use<'a>, Missing> {
        let lookup = self
            .section_lookup_tree
            .get(lookup_key(section_name.into()).as_ref())
            .ok_or(Missing::Section)?;
        match subsection_name {
            Some(name) => lookup.by_subsection.get(name),
            None => (!lookup.without_subsection.is_empty()).then_some(&lookup.without_subsection),
        }
        .map(|ids| ids.iter().copied())
        .ok_or(Missing::Subsection)
    }

    pub(crate) fn section_ids_by_name<'a>(
        &'a self,
        section_name: &str,
    ) -> Option<impl Iterator<Item = SectionId> + 'a + use<'a>> {
        let lookup = self.section_lookup_tree.get(lookup_key(section_name.into()).as_ref())?;
        Some(lookup.all.iter().copied())
    }

    fn allocate_section_id(&mut self) -> SectionId {
        let id = SectionId(self.next_section_id);
        self.next_section_id += 1;
        id
    }

    pub(crate) fn section_order_position(&self, id: SectionId) -> usize {
        self.section_order
            .iter()
            .position(|candidate| *candidate == id)
            .expect("each section-id is present in section order")
    }
}

pub(crate) fn remove_section_id_from_lookup(
    lookup_tree: &mut HashMap<BString, SectionLookup>,
    section_name: &BStr,
    subsection_name: Option<&BStr>,
    section_id: SectionId,
) {
    let section_name = lookup_key(section_name);
    let lookup = lookup_tree
        .get_mut(section_name.as_ref())
        .expect("lookup cache contains the section to be changed");
    remove_id(&mut lookup.all, section_id);
    match subsection_name {
        Some(name) => {
            let ids = lookup
                .by_subsection
                .get_mut(name)
                .expect("lookup cache contains the subsection to be changed");
            remove_id(ids, section_id);
            if ids.is_empty() {
                lookup.by_subsection.remove(name);
            }
        }
        None => remove_id(&mut lookup.without_subsection, section_id),
    }
    if lookup.all.is_empty() {
        lookup_tree.remove(section_name.as_ref());
    }
}

pub(crate) fn set_section_header(
    section_data: &mut file::SectionData,
    backing: &[u8],
    lookup_tree: &mut HashMap<BString, SectionLookup>,
    section_order: &[SectionId],
    header: section::HeaderData,
) {
    let old_name = section_data.header.name.as_bstr_in(backing);
    let old_subsection_name = section_data.header.subsection_name(backing);
    let new_name = header.name.as_bstr_in(backing);
    let new_subsection_name = header.subsection_name(backing);

    if !old_name.eq_ignore_ascii_case(new_name) || old_subsection_name != new_subsection_name {
        remove_section_id_from_lookup(lookup_tree, old_name, old_subsection_name, section_data.id);
        insert_section_id_into_lookup(
            lookup_tree,
            section_order,
            new_name,
            new_subsection_name.map(ToOwned::to_owned),
            section_data.id,
        );
    }
    section_data.header = header;
}

pub(crate) fn insert_section_id_into_lookup(
    lookup_tree: &mut HashMap<BString, SectionLookup>,
    section_order: &[SectionId],
    section_name: &BStr,
    subsection_name: Option<BString>,
    section_id: SectionId,
) {
    let order = section_order
        .iter()
        .position(|id| *id == section_id)
        .expect("section-id is present in section order");
    let lookup = lookup_tree.entry(lookup_key(section_name).into_owned()).or_default();
    let earlier_sections = &section_order[..order];
    let is_earlier = |id: &SectionId| earlier_sections.contains(id);
    insert_id_in_order(&mut lookup.all, is_earlier, section_id);
    let ids = match subsection_name {
        Some(name) => lookup.by_subsection.entry(name).or_default(),
        None => &mut lookup.without_subsection,
    };
    insert_id_in_order(ids, is_earlier, section_id);
}

fn insert_id_in_order(ids: &mut file::SectionIds, is_earlier: impl Fn(&SectionId) -> bool, section_id: SectionId) {
    let position = ids.partition_point(is_earlier);
    ids.insert(position, section_id);
}

fn remove_id(ids: &mut file::SectionIds, section_id: SectionId) {
    let position = ids
        .iter()
        .position(|candidate| *candidate == section_id)
        .expect("lookup cache contains the section-id to be changed");
    ids.remove(position);
}
