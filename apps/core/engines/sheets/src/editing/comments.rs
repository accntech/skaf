//! Cell notes and threaded comments stored in workbook package parts.
use std::{collections::BTreeMap, sync::Arc};

use opc::{LazyPackage, Rels};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use xml_tree::{Canonical, Doctype, El, Local, Node, Options};

use super::{Coord, grid, part_name, qualified, session::clipboard_metadata::{ClipboardComment, ClipboardMessage}};
use crate::Error;

mod package;
use package::CommentPart;
pub(super) use package::PartEdits;

const NAMESPACE: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";
const NAMES: Canonical<'static> = Canonical::new(&[("tc", NAMESPACE)]);
const LOCAL_AUTHOR: &str = "Skaf";

pub(super) fn create_note(
    position: Coord,
    text: &str,
    worksheet: &str,
    bytes: &[u8],
    edits: &PartEdits,
) -> Result<(CellComment, PartEdits), Error> {
    create_note_record(position, text, LOCAL_AUTHOR, false, worksheet, bytes, edits)
}

fn create_note_record(
    position: Coord,
    text: &str,
    author: &str,
    replace: bool,
    worksheet: &str,
    bytes: &[u8],
    edits: &PartEdits,
) -> Result<(CellComment, PartEdits), Error> {
    grid::coordinate(position.0, position.1)?;
    let mut package = LazyPackage::open(bytes, &super::PACKAGE_LIMITS)?;
    let mut changes = PartEdits::default();
    let (path, mut notes) =
        changes.open_or_create(&mut package, edits, worksheet, CommentPart::LegacyNote)?;
    if notes.child(Local("authors")).is_none() {
        let authors = El::new(qualified(&notes, "authors"));
        notes.children.insert(0, authors.into());
    }
    let authors = notes
        .child_mut(Local("authors"))
        .ok_or(Error::Edit("The note author list is missing."))?;
    let encoded_author = grid::encode_text(author);
    let author_id = authors
        .children(Local("author"))
        .position(|entry| entry.text() == encoded_author);
    let author_id = author_id.unwrap_or_else(|| {
        let index = authors.children(Local("author")).count();
        authors.push(El::new(qualified(authors, "author")).with_text(encoded_author));
        index
    });
    if notes.child(Local("commentList")).is_none() {
        let list = El::new(qualified(&notes, "commentList"));
        insert_before_extensions(&mut notes, list);
    }
    let list = notes
        .child_mut(Local("commentList"))
        .ok_or(Error::Edit("The note list is missing."))?;
    let existing = list.children.iter().position(|node| {
        matches!(node, Node::El(el) if el.is(Local("comment")) && location(el) == Some(position))
    });
    if existing.is_some() && !replace {
        return Err(Error::Edit("This cell already has a note."));
    }
    let mut note = El::new(qualified(list, "comment"))
        .with_attr("ref", grid::reference(position))
        .with_attr("authorId", author_id);
    note.push(note_text(&note, text));
    if let Some(index) = existing {
        list.children[index] = note.into();
    } else {
        list.push(note);
    }
    changes.add_note_shape(
        &mut package,
        edits,
        worksheet,
        position,
        list.children(Local("comment")).filter_map(location),
    )?;
    changes.set(path.clone(), &notes)?;
    let comment = CellComment {
        root: CommentMessage {
            author: Some(author.to_owned()),
            text: text.to_owned(),
            timestamp: None,
        },
        replies: Vec::new(),
        part: path.into(),
        thread_id: None,
        editable: true,
        resolved: false,
    };
    Ok((comment, changes))
}

/// Create the threaded record together with its drawing and fallback note.
pub(super) fn create_thread(
    position: Coord,
    text: &str,
    workbook: &str,
    worksheet: &str,
    bytes: &[u8],
    edits: &PartEdits,
) -> Result<(CellComment, PartEdits), Error> {
    let snapshot = ClipboardComment {
        root: ClipboardMessage {
            author: Some(LOCAL_AUTHOR.to_owned()),
            text: text.to_owned(),
            timestamp: Some(OffsetDateTime::now_utc().format(&Rfc3339).map_err(|_| Error::Edit("Invalid comment date."))?),
        },
        replies: vec![],
        threaded: true,
        resolved: false,
    };
    paste_comment(position, &snapshot, workbook, worksheet, bytes, edits, None)
}

pub(super) fn paste_comment(
    position: Coord,
    snapshot: &ClipboardComment,
    workbook: &str,
    worksheet: &str,
    bytes: &[u8],
    edits: &PartEdits,
    existing: Option<&CellComment>,
) -> Result<(CellComment, PartEdits), Error> {
    let validate = |message: &ClipboardMessage| {
        let text = message.text.as_str();
        if text.is_empty() || text.encode_utf16().count() > formats::sheet::MAX_CELL_CHARS
            || !text.chars().all(xml_tree::is_xml_char)
            || message.author.as_ref().is_some_and(|author| {
                author.len() > 1024 || !author.chars().all(xml_tree::is_xml_char)
            })
        {
            return Err(Error::Edit("The clipboard contains an invalid comment."));
        }
        Ok(())
    };
    validate(&snapshot.root)?;
    for reply in &snapshot.replies {
        validate(reply)?;
    }
    let author = snapshot.root.author.as_deref().unwrap_or_default();
    let (mut comment, mut changes) =
        create_note_record(position, &snapshot.root.text, author, existing.is_some(), worksheet, bytes, edits)?;
    let mut package = LazyPackage::open(bytes, &super::PACKAGE_LIMITS)?;
    let old_id = existing.and_then(|comment| comment.thread_id.as_deref());
    let clear_old_thread = |thread: &mut El| {
        if let Some(id) = old_id {
            thread.children.retain(|node| {
                !matches!(node, Node::El(el) if el.is(Local("threadedComment"))
                    && (el.attr("id") == Some(id) || el.attr("parentId") == Some(id)))
            });
        }
    };
    if !snapshot.threaded {
        if let Some(existing) = existing.filter(|_| old_id.is_some()) {
            let mut thread = read_part(&mut package, &existing.part, edits)?;
            clear_old_thread(&mut thread);
            changes.set(existing.part.to_string(), &thread)?;
        }
        return Ok((comment, changes));
    }
    let (people_path, mut people) =
        changes.open_or_create(&mut package, edits, workbook, CommentPart::People)?;
    let (thread_path, mut thread) =
        changes.open_or_create(&mut package, edits, worksheet, CommentPart::Thread)?;
    clear_old_thread(&mut thread);
    let id = new_guid();
    let mut copy_message = |template: &ClipboardMessage, parent: Option<&str>| -> Result<CommentMessage, Error> {
        let author = template.author.as_deref().unwrap_or_default();
        let user = if author == LOCAL_AUTHOR { "local" } else { "clipboard" };
        let timestamp = template.timestamp.as_deref()
            .map(|date| OffsetDateTime::parse(date, &Rfc3339).map_err(|_| Error::Edit("Invalid comment date.")))
            .transpose()?;
        let text = El::new(qualified(&thread, "text")).with_text(grid::encode_text(&template.text));
        let mut message = El::new(qualified(&thread, "threadedComment"))
            .with_attr("ref", grid::reference(position))
            .with_attr("personId", person_id(&mut people, user, author))
            .with_attr("id", parent.map_or_else(|| id.clone(), |_| new_guid()))
            .with_child(text);
        if let Some(timestamp) = timestamp {
            message.set_attr("dT", timestamp.format(&Rfc3339).map_err(|_| Error::Edit("Invalid comment date."))?);
        }
        if let Some(parent) = parent {
            message.set_attr("parentId", parent);
        } else if snapshot.resolved {
            message.set_attr("done", 1);
        }
        insert_before_extensions(&mut thread, message);
        Ok(CommentMessage { author: template.author.clone(), text: template.text.clone(), timestamp })
    };
    comment.root = copy_message(&snapshot.root, None)?;
    for reply in &snapshot.replies {
        comment.replies.push(copy_message(reply, Some(&id))?);
    }
    let mut notes = read_part(&mut package, &comment.part, &changes)?;
    mark_note_placeholder(&mut notes, position, &id)?;
    changes.set(comment.part.to_string(), &notes)?;
    changes.set(people_path, &people)?;
    changes.set(thread_path.clone(), &thread)?;
    comment.thread_id = Some(id);
    comment.part = thread_path.into();
    comment.resolved = snapshot.resolved;
    Ok((comment, changes))
}

pub(super) fn clear_comment(
    position: Coord, existing: &CellComment, worksheet: &str, bytes: &[u8], edits: &PartEdits,
) -> Result<PartEdits, Error> {
    let mut package = LazyPackage::open(bytes, &super::PACKAGE_LIMITS)?;
    let mut changes = PartEdits::default();
    if let Some(id) = &existing.thread_id {
        let mut thread = read_part(&mut package, &existing.part, edits)?;
        thread.children.retain(|node| !matches!(node, Node::El(el) if el.is(Local("threadedComment"))
            && (el.attr("id") == Some(id) || el.attr("parentId") == Some(id))));
        changes.set(existing.part.to_string(), &thread)?;
    }
    if let Some(path) = edits.existing_note_part(&mut package, worksheet)? {
        let mut notes = read_part(&mut package, &path, edits)?;
        if let Some(list) = notes.child_mut(Local("commentList")) {
            list.children.retain(|node| !matches!(node, Node::El(el) if el.is(Local("comment")) && location(el) == Some(position)));
        }
        changes.set(path, &notes)?;
        changes.remove_note_shape(&mut package, edits, worksheet, position)?;
    }
    Ok(changes)
}

#[derive(Clone, Debug)]
pub struct CommentMessage {
    pub author: Option<String>,
    pub text: String,
    pub timestamp: Option<OffsetDateTime>,
}

#[derive(Clone, Debug)]
pub struct CellComment {
    pub root: CommentMessage,
    pub replies: Vec<CommentMessage>,
    part: Arc<str>,
    thread_id: Option<String>,
    editable: bool,
    resolved: bool,
}

impl CellComment {
    pub fn can_edit(&self) -> bool {
        self.editable
    }

    pub fn is_thread(&self) -> bool {
        self.thread_id.is_some()
    }

    pub fn is_resolved(&self) -> bool {
        self.resolved
    }
}

fn related_part(package: &LazyPackage<'_>, rels: &Rels, kind: &str) -> Option<String> {
    let rel = rels
        .list
        .iter()
        .find(|rel| rel.kind() == kind && !rel.external)?;
    part_name(package, &rel.target)
}

fn threaded_options() -> Options<'static> {
    Options {
        doctype: Doctype::Reject,
        ..Options::canonical(&NAMES).strict()
    }
}

#[derive(Debug)]
pub(super) struct People {
    names: BTreeMap<String, String>,
}

impl People {
    pub(super) fn load(package: &mut LazyPackage<'_>, workbook: &str) -> Option<Self> {
        let rels = package.rels(workbook).ok()?;
        let part = related_part(package, &rels, "person")?;
        let root = package.read_xml(&part, &threaded_options()).ok()??;
        if !root.is("tc:personList") {
            return None;
        }
        let names = root
            .children("tc:person")
            .filter_map(|person| {
                let id = person.attr("id")?.to_ascii_lowercase();
                let name = grid::decode_text(person.attr("displayName")?);
                (!name.trim().is_empty()).then_some((id, name))
            })
            .collect();
        Some(Self { names })
    }
}

fn location(comment: &El) -> Option<Coord> {
    grid::cell_ref(comment.attr("ref")?).ok()
}

pub(super) fn load(
    package: &mut LazyPackage<'_>,
    sheet: &str,
    people: Option<&People>,
) -> BTreeMap<Coord, CellComment> {
    let Ok(rels) = package.rels(sheet) else {
        return BTreeMap::new();
    };
    let mut comments = load_notes(package, &rels).unwrap_or_default();
    let Some(part) = related_part(package, &rels, "threadedComment") else {
        return comments;
    };
    let Ok(Some(root)) = package.read_xml(&part, &threaded_options()) else {
        return comments;
    };
    if !root.is("tc:ThreadedComments") {
        return comments;
    }
    let part: Arc<str> = part.into();
    let message = |el: &El| CommentMessage {
        author: el
            .attr("personId")
            .and_then(|id| people?.names.get(&id.to_ascii_lowercase()))
            .cloned(),
        text: grid::decode_text(&el.child_text("tc:text").unwrap_or_default()),
        timestamp: el.attr("dT").and_then(|value| {
            OffsetDateTime::parse(value, &Rfc3339)
                .ok()
                .map(|date| date.to_offset(UtcOffset::UTC))
        }),
    };
    let mut roots = BTreeMap::new();
    for el in root
        .children("tc:threadedComment")
        .filter(|el| !el.has_attr("parentId"))
    {
        let (Some(id), Some(coord)) = (el.attr("id"), location(el)) else {
            continue;
        };
        roots.insert(id.to_ascii_lowercase(), coord);
        comments.insert(
            coord,
            CellComment {
                root: message(el),
                replies: Vec::new(),
                part: part.clone(),
                thread_id: Some(id.to_owned()),
                // Editing text would invalidate stored mention offsets.
                editable: el.child("tc:mentions").is_none(),
                resolved: el.flag("done", false),
            },
        );
    }
    for el in root.children("tc:threadedComment") {
        if let Some(parent) = el.attr("parentId")
            && let Some(coord) = roots.get(&parent.to_ascii_lowercase())
            && let Some(thread) = comments.get_mut(coord)
        {
            thread.replies.push(message(el));
        }
    }
    comments
}

fn load_notes(package: &mut LazyPackage<'_>, rels: &Rels) -> Option<BTreeMap<Coord, CellComment>> {
    let part = related_part(package, rels, "comments")?;
    let root = package.read_xml(&part, &super::options()).ok()??;
    if !root.is("x:comments") {
        return None;
    }
    let authors: Vec<_> = root
        .child("x:authors")
        .into_iter()
        .flat_map(|list| list.children("x:author"))
        .map(|author| grid::decode_text(&author.text()))
        .collect();
    let part: Arc<str> = part.into();
    Some(
        root.child("x:commentList")?
            .children("x:comment")
            .filter_map(|el| {
                let coord = location(el)?;
                let author = el
                    .attr("authorId")
                    .and_then(|id| id.parse::<usize>().ok())
                    .and_then(|id| authors.get(id));
                let placeholder = author.is_some_and(|name| name.contains("tc={"));
                let author = author
                    .filter(|name| !placeholder && !name.trim().is_empty())
                    .cloned();
                let text = el
                    .child("x:text")
                    .map(grid::rich_string)
                    .unwrap_or_default();
                Some((
                    coord,
                    CellComment {
                        root: CommentMessage {
                            author,
                            text,
                            timestamp: None,
                        },
                        replies: Vec::new(),
                        part: part.clone(),
                        thread_id: None,
                        editable: !placeholder,
                        resolved: false,
                    },
                ))
            })
            .collect(),
    )
}

pub(super) fn edit(
    comment: &mut CellComment,
    location: Coord,
    text: &str,
    worksheet: &str,
    bytes: &[u8],
    edits: &PartEdits,
) -> Result<PartEdits, Error> {
    if !comment.can_edit() {
        return Err(Error::Edit("This comment cannot be edited."));
    }
    let mut package = LazyPackage::open(bytes, &super::PACKAGE_LIMITS)?;
    let mut part = read_part(&mut package, &comment.part, edits)?;
    if let Some(id) = &comment.thread_id {
        let root = part
            .elements_mut()
            .find(|el| el.local() == "threadedComment" && el.attr("id") == Some(id))
            .ok_or(Error::Edit("The comment is missing."))?;
        let text = El::new(qualified(root, "text")).with_text(grid::encode_text(text));
        replace_text(root, text);
    } else {
        let note = part
            .child_mut(Local("commentList"))
            .and_then(|list| {
                list.elements_mut()
                    .find(|el| el.local() == "comment" && self::location(el) == Some(location))
            })
            .ok_or(Error::Edit("The note is missing."))?;
        let text = note_text(note, text);
        replace_text(note, text);
    }
    let mut changes = PartEdits::default();
    changes.set(comment.part.to_string(), &part)?;
    if let Some(id) = &comment.thread_id
        && let Some(path) = edits.existing(&mut package, worksheet, CommentPart::LegacyNote)?
    {
        let mut notes = read_part(&mut package, &path, edits)?;
        let marker = format!("tc={id}");
        let marker_index = notes.child(Local("authors")).and_then(|authors|
            authors.children(Local("author")).position(|author| author.text().eq_ignore_ascii_case(&marker))
        );
        if let Some(note) = notes.child_mut(Local("commentList")).and_then(|list| {
            list.elements_mut().find(|el| self::location(el) == Some(location) && (
                el.attr_local("uid").is_some_and(|uid| uid.eq_ignore_ascii_case(id))
                || marker_index.is_some_and(|index| el.attr("authorId").and_then(|v| v.parse::<usize>().ok()) == Some(index))
            ))
        }) && let Some(fallback) = note.child(Local("text")) {
            // Some producers include an explanatory header and replies in the fallback.
            // Update the original root text in place without dropping that transcript.
            let original = grid::decode_text(&fallback.deep_text());
            if original.contains(&comment.root.text) {
                let revised = original.replacen(&comment.root.text, text, 1);
                replace_text(note, note_text(note, &revised));
                changes.set(path, &notes)?;
            }
        }
    }
    comment.root.text = text.to_owned();
    Ok(changes)
}

fn note_text(note: &El, text: &str) -> El {
    El::new(qualified(note, "text")).with_child(
        El::new(qualified(note, "t"))
            .with_attr("xml:space", "preserve")
            .with_text(grid::encode_text(text)),
    )
}

pub(super) fn reply(
    comment: &mut CellComment,
    location: Coord,
    text: &str,
    workbook: &str,
    worksheet: &str,
    bytes: &[u8],
    edits: &PartEdits,
) -> Result<PartEdits, Error> {
    if comment.is_resolved() || (!comment.is_thread() && !comment.can_edit()) {
        return Err(Error::Edit("This comment does not accept replies."));
    }
    let mut package = LazyPackage::open(bytes, &super::PACKAGE_LIMITS)?;
    let mut changes = PartEdits::default();
    let (people_path, mut people) =
        changes.open_or_create(&mut package, edits, workbook, CommentPart::People)?;
    let (path, mut thread) =
        changes.open_or_create(&mut package, edits, worksheet, CommentPart::Thread)?;
    let original_people = people.children.len();
    let cell = grid::reference(location);
    let parent = if let Some(id) = &comment.thread_id {
        id.clone()
    } else {
        let id = new_guid();
        let author = person_id(
            &mut people,
            "legacy-note",
            comment.root.author.as_deref().unwrap_or_default(),
        );
        let root = El::new(qualified(&thread, "threadedComment"))
            .with_attr("ref", &cell)
            .with_attr("personId", author)
            .with_attr("id", &id)
            .with_child(
                El::new(qualified(&thread, "text"))
                    .with_text(grid::encode_text(&comment.root.text)),
            );
        insert_before_extensions(&mut thread, root);

        let mut notes = read_part(&mut package, &comment.part, edits)?;
        mark_note_placeholder(&mut notes, location, &id)?;
        changes.set(comment.part.to_string(), &notes)?;
        id
    };
    let timestamp = OffsetDateTime::now_utc();
    let formatted = timestamp
        .format(&Rfc3339)
        .map_err(|_| Error::Edit("Invalid comment date."))?;
    let author = person_id(&mut people, "local", LOCAL_AUTHOR);
    let message = El::new(qualified(&thread, "threadedComment"))
        .with_attr("ref", cell)
        .with_attr("dT", formatted)
        .with_attr("personId", author)
        .with_attr("id", new_guid())
        .with_attr("parentId", &parent)
        .with_child(El::new(qualified(&thread, "text")).with_text(grid::encode_text(text)));
    insert_before_extensions(&mut thread, message);
    changes.set(path.clone(), &thread)?;
    if people.children.len() != original_people {
        changes.set(people_path, &people)?;
    }
    comment.part = path.into();
    comment.thread_id = Some(parent);
    comment.replies.push(CommentMessage {
        author: Some(LOCAL_AUTHOR.to_owned()),
        text: text.to_owned(),
        timestamp: Some(timestamp),
    });
    Ok(changes)
}

fn person_id(people: &mut El, user: &str, author: &str) -> String {
    let encoded = grid::encode_text(author);
    if let Some(id) = people
        .children(Local("person"))
        .find(|person| {
            person.attr("providerId") == Some(LOCAL_AUTHOR)
                && person.attr("userId") == Some(user)
                && person.attr("displayName") == Some(&encoded)
        })
        .and_then(|person| person.attr("id"))
    {
        return id.to_owned();
    }
    let id = new_guid();
    let person = El::new(qualified(people, "person"))
        .with_attr("id", &id)
        .with_attr("displayName", encoded)
        .with_attr("providerId", LOCAL_AUTHOR)
        .with_attr("userId", user);
    insert_before_extensions(people, person);
    id
}

fn mark_note_placeholder(notes: &mut El, position: Coord, id: &str) -> Result<(), Error> {
    let author_name = qualified(notes, "author");
    if notes.child(Local("authors")).is_none() {
        let authors = El::new(qualified(notes, "authors"));
        notes.children.insert(0, authors.into());
    }
    let authors = notes.child_mut(Local("authors")).unwrap();
    let index = authors.children(Local("author")).count();
    // Keep the old note and its drawing as a fallback for readers without threads.
    authors.push(El::new(author_name).with_text(format!("tc={id}")));
    let note = notes
        .child_mut(Local("commentList"))
        .and_then(|list| {
            list.elements_mut()
                .find(|note| note.is(Local("comment")) && location(note) == Some(position))
        })
        .ok_or(Error::Edit("The note is missing."))?;
    note.remove_attr("uid");
    note.set_attr("xmlns:xr", "http://schemas.microsoft.com/office/spreadsheetml/2014/revision");
    note.set_attr("xr:uid", id);
    note.set_attr("authorId", index);
    Ok(())
}

fn replace_text(parent: &mut El, new: El) {
    if let Some(old) = parent.child_mut(Local("text")) {
        *old = new;
    } else {
        parent.children.insert(0, new.into());
    }
}

fn insert_before_extensions(parent: &mut El, child: El) {
    let index = parent
        .children
        .iter()
        .position(|node| matches!(node, Node::El(el) if el.local() == "extLst"))
        .unwrap_or(parent.children.len());
    parent.children.insert(index, child.into());
}

fn read_part(package: &mut LazyPackage<'_>, part: &str, edits: &PartEdits) -> Result<El, Error> {
    let data = match edits.bytes.get(part) {
        Some(staged) => std::borrow::Cow::Borrowed(staged.as_ref()),
        None => std::borrow::Cow::Owned(
            package
                .read(part)?
                .ok_or(Error::Edit("A comment part is missing."))?,
        ),
    };
    Ok(opc::editable_xml(part, &data, &NAMES)?.0)
}

fn encode_part(root: &El) -> Result<Arc<[u8]>, Error> {
    let bytes = opc::encode_xml(root);
    if bytes.len() as u64 > super::PACKAGE_LIMITS.max_part {
        return Err(Error::Edit(
            "The comments exceed the workbook part size limit.",
        ));
    }
    Ok(bytes.into())
}

fn new_guid() -> String {
    format!(
        "{{{}}}",
        uuid::Uuid::new_v4().to_string().to_ascii_uppercase()
    )
}
