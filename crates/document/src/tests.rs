use super::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod note_conversion;

const MARKER_BYTES: usize = para::OBJ.len_utf8();

pub(crate) fn paragraph(input: &str) -> Paragraph {
    // Build the storage directly so assertions on edit operations do not
    // depend on the production paragraph-writing path.
    let text: String = input.split(para::OBJ).collect();
    let runs = if text.is_empty() { Vec::new() } else { vec![para::Run::new(text.len(), CharProps::default())] };
    Paragraph { text, runs, ..Paragraph::default() }
}

fn blocks(text: &str) -> Blocks {
    vec![para_block(paragraph(text))]
}

fn body_text(doc: &Document) -> String {
    doc.plain_text(StoryRef::Body)
}

fn body_paragraph_mut(doc: &mut Document, index: usize) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap()
}

fn list_item(text: &str, list: u32) -> Arc<Block> {
    let mut item = paragraph(text);
    item.props.numbering = Some(props::NumRef::new(list, 0));
    para_block(item)
}

fn list(doc: &mut Document, kind: ListKind) -> u32 {
    Arc::make_mut(&mut doc.numbering).add_list(kind)
}

fn configure_numbered_level(doc: &mut Document, options: impl FnOnce(&mut numbering::Level)) -> u32 {
    let id = list(doc, ListKind::Numbered);
    let abstract_id = doc.numbering.num(id).unwrap().abstract_id;
    let template = Arc::make_mut(&mut doc.numbering).abstracts.iter_mut().find(|item| item.id == abstract_id).unwrap();
    options(&mut template.levels[0]);
    id
}

fn within_time_budget(start: Instant) {
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_secs(10), "operation took {elapsed:?}");
}

#[test]
fn new_document_is_valid() {
    let doc = Document::default();
    let body = doc.story(StoryRef::Body).unwrap();
    assert_eq!(body.len(), 1);
    assert_eq!(doc.para_paths(StoryRef::Body), [Path::top(0)]);
    assert!(body_text(&doc).is_empty());
    assert_eq!(doc.sections().len(), 1);
}

#[test]
fn text_statistics_cover_scalar_count_and_word_boundaries() {
    exercise_word_count_through_body();
    exercise_word_delimiters();
    exercise_script_boundaries();
    exercise_character_totals();
}

fn exercise_word_count_through_body() {
    let sample = "Hello, world!\nThis is — a test 42.\n\n";
    let doc = Document::from_text(sample);
    assert_eq!((doc.word_count(), count_words(" -- ")), (7, 0));
}

fn exercise_word_delimiters() {
    for (sample, words) in [
        ("stopped—then", 2),
        ("pages 10–12", 3),
        ("a — b", 2),
        ("well-known", 1),
        ("well‑known", 1),
        ("don't", 1),
        ("don’t", 1),
        ("—", 0),
        ("word——word", 2),
    ] {
        assert_eq!(count_words(sample), words, "{sample}");
    }
}

fn exercise_character_totals() {
    for (sample, including_space, excluding_space) in [
        ("", 0, 0),
        ("Hello", 5, 5),
        ("Hello\nworld\r\n", 10, 10),
        ("a\tb", 3, 2),
        ("Hello world", 11, 10),
        ("a\tb c\u{a0}d", 7, 4),
        (" \n\r\t ", 3, 0),
        ("café 🚀", 6, 5),
    ] {
        assert_eq!((count_chars(sample), count_chars_no_spaces(sample)), (including_space, excluding_space), "{sample:?}");
    }
}

fn exercise_script_boundaries() {
    let cases = [
        ("我们今天去公园。", 7),
        ("Skaf Docs是一个文字处理器，很好用！", 13),
        ("ひらがなとカタカナ", 9),
        ("ｶﾀｶﾅ", 4),
        ("ｶﾞｷﾞ", 2),
        ("。、・「」", 0),
        ("안녕하세요 세계", 2),
    ];
    for (phrase, expected) in cases {
        assert_eq!(count_words(phrase), expected, "{phrase}");
    }
}

#[test]
fn number_labels_contribute_words_in_reading_order() {
    struct Example {
        config: fn(&mut numbering::Level),
        entries: &'static [&'static str],
        expected: usize,
    }
    let examples = [
        Example { config: |level| level.suffix = numbering::LevelSuffix::Nothing, entries: &["Apple", "Banana Cherry"], expected: 5 },
        Example {
            config: |level| {
                level.format = section::NumFormat::ChineseCounting;
                level.text = "第%1章".into();
                level.start = 12;
            },
            entries: &["总结"],
            expected: 3,
        },
        Example { config: |level| level.text = "Chapter %1—Opening".into(), entries: &["Intro"], expected: 4 },
        Example { config: |level| level.text = "Chapter %1–Opening".into(), entries: &["Intro"], expected: 4 },
    ];
    for example in examples {
        let mut doc = Document::new();
        let id = configure_numbered_level(&mut doc, example.config);
        doc.body = example.entries.iter().map(|name| list_item(name, id)).collect();
        assert_eq!(doc.word_count(), example.expected, "{:?}", example.entries);
    }

    let mut doc = Document::new();
    let numbered = list(&mut doc, ListKind::Numbered);
    let bullets = list(&mut doc, ListKind::Bullet);
    doc.body = [("Apple", numbered), ("Banana", numbered), ("Cherry", bullets), ("Date", bullets)].map(|(name, kind)| list_item(name, kind)).into();
    assert_eq!(doc.word_count(), 6);
    assert_eq!(body_text(&doc), "Apple\nBanana\nCherry\nDate");
}

#[test]
fn sections_and_section_mut() {
    let mut doc = Document::from_text("a\nb\nc");
    body_paragraph_mut(&mut doc, 0).section = Some(Box::new(SectionProps { landscape: true, ..Default::default() }));
    assert_eq!(doc.sections().iter().map(|(end, _)| *end).collect::<Vec<_>>(), [0, 2]);
    for (caret, section, margin) in [(0, 0, 10.), (2, 1, 20.)] {
        assert_eq!(doc.section_index_of(caret), section);
        doc.section_mut(caret).margin_left = margin;
    }
    assert_eq!((doc.sections()[0].1.margin_left, doc.last_section.margin_left), (10., 20.));
}

#[test]
fn parts_and_media() {
    let mut doc = Document::new();
    let header = doc.add_part(PartKind::Header, Vec::new());
    assert_eq!(doc.story(StoryRef::part(header)).unwrap().len(), 1);
    let names = [[1, 2, 3].as_slice(), &[1, 2, 3], &[4]].map(|bytes| doc.add_media(bytes.to_vec(), "png"));
    assert_eq!(names[0], names[1]);
    assert_ne!(names[0], names[2]);
}

fn bitmap_fixture(index: u32) -> Vec<u8> {
    [vec![7; 256], index.to_le_bytes().to_vec()].concat()
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews the measured time")]
fn many_distinct_media_add_in_linear_time() {
    let mut doc = Document::default();
    let timer = Instant::now();
    let total = 40_000;
    for image in (0..total).map(bitmap_fixture) {
        doc.add_media(image, "png");
    }
    assert_eq!(doc.media.len(), total as usize);
    assert_eq!(doc.add_media(bitmap_fixture(0), "png"), "image1.png");
    let from_package = vec![9, 9];
    doc.media.insert("direct.png".into(), Arc::new(from_package.clone()));
    assert_eq!(doc.add_media(from_package, "png"), "direct.png");
    within_time_budget(timer);
    let snapshot = Document { media_index: MediaIndex::default(), ..doc.clone() };
    assert_eq!(doc, snapshot);
}

#[test]
fn editing_generated_media_in_a_snapshot_leaves_its_owner_independent() {
    let pixels = vec![18, 27];
    let mut original = Document::new();
    let key = original.add_generated_media(pixels.clone(), "png");

    let mut snapshot = original.clone();
    snapshot.discard_unused_generated_media(&key);
    assert!(original.media.contains_key(&key));
    assert!(!snapshot.media.contains_key(&key));

    let replacement = snapshot.add_generated_media(pixels.clone(), "png");
    assert_ne!(replacement, key);
    assert_eq!(original.add_media(pixels, "jpeg"), key);
    original.discard_unused_generated_media(&key);
    assert!(snapshot.media.contains_key(&replacement));
    assert!(original.media.is_empty());
}

#[test]
fn media_keys_skip_taken_names_once() {
    let mut doc = Document::default();
    doc.media.extend((2..2_002u32).map(|id| (format!("image{id}.png"), Arc::new(id.to_le_bytes().to_vec()))));
    let inserted = [0, 1, 2].map(|value| doc.add_media(vec![value], "png"));
    assert_eq!(inserted, ["image2002.png", "image2003.png", "image2004.png"]);
}

#[test]
fn free_ids_skip_taken_ones_instead_of_overflowing() {
    const END: u32 = u32::MAX;
    let cases: &[(Option<u32>, &[u32], u32, Option<u32>)] = &[
        (None, &[], 1, Some(1)),
        (Some(7), &[3, 7], 1, Some(8)),
        (Some(0), &[0], 1, Some(1)),
        (Some(END), &[1, 2, 4, END], 1, Some(3)),
        (Some(END), &[END, 1, 0, 1], 0, Some(2)),
        (Some(END), &[END, END - 1, END - 2], END - 2, None),
    ];
    for &(maximum, taken, lower, next) in cases {
        assert_eq!(free_id(maximum, taken.iter().copied(), lower), next, "{taken:?}, minimum {lower}");
    }
}

#[test]
fn parts_and_lists_after_the_largest_ids_take_free_ones() {
    let mut doc = Document::default();
    let used = [0, 1, u32::MAX].map(|id| {
        let part = Part::new(PartKind::Header, blocks(&id.to_string()), Default::default());
        doc.parts.insert(id, part.clone());
        (id, part)
    });
    assert_eq!(doc.try_add_part(PartKind::Comment, Blocks::new()), Ok(2));
    assert_eq!(doc.add_part(PartKind::Footer, Blocks::new()), 3);
    for (id, recorded) in used {
        assert_eq!(doc.parts[&id], recorded);
    }

    list(&mut doc, ListKind::Bullet);
    list(&mut doc, ListKind::Bullet);
    let lists = Arc::make_mut(&mut doc.numbering);
    lists.abstracts[1].id = u32::MAX;
    let remote = &mut lists.nums[1];
    (remote.id, remote.abstract_id) = (u32::MAX, u32::MAX);
    let import = lists.clone();
    assert_eq!(lists.try_add_list(ListKind::Numbered), Ok(2));
    assert_eq!(lists.num(2).unwrap().abstract_id, 1);
    assert_eq!(lists.abstract_of(2).unwrap().levels, numbering::levels_for(ListKind::Numbered));
    assert_eq!(lists.restart(2), Some(3));
    assert_eq!(lists.num(3).unwrap().abstract_id, 1);
    assert!(lists.abstracts.starts_with(&import.abstracts));
    assert!(lists.nums.starts_with(&import.nums));
}

#[test]
fn clone_is_shallow() {
    let original = Document::from_text("a\nb");
    let mut copy = original.clone();
    let shares = |copy: &Document, index: usize| Arc::ptr_eq(&original.body[index], &copy.body[index]);
    assert!(shares(&copy, 0));
    copy.insert_text(&Pos::body(1, 0), "x", &CharProps::default()).unwrap();
    assert_eq!([shares(&copy, 0), shares(&copy, 1)], [true, false]);
    assert_eq!(body_text(&original), "a\nb");
}

fn make_bold(doc: &mut Document) {
    doc.format_range(&Pos::body(0, 0), &Pos::body(0, 5), &|prop| prop.bold = Some(true)).unwrap();
}

#[test]
fn same_content_sees_every_change() {
    let baseline = Document::from_text("Hello\nWorld");
    let mutations: [(&str, fn(&mut Document)); 11] = [
        ("paragraph text", |doc| {
            doc.insert_text(&Pos::body(0, 0), "x", &CharProps::default()).unwrap();
        }),
        ("range formatting", make_bold),
        ("style", |doc| Arc::make_mut(&mut doc.styles).get_mut("Normal").unwrap().chr.bold = Some(true)),
        ("numbering", |doc| {
            list(doc, ListKind::Numbered);
        }),
        ("settings", |doc| doc.settings.track_changes = true),
        ("metadata", |doc| doc.core.title = "Draft".into()),
        ("header", |doc| {
            doc.add_part(PartKind::Header, blocks(""));
        }),
        ("picture", |doc| {
            doc.media.insert("i.png".into(), Arc::new(vec![1, 2, 3]));
        }),
        ("revision", |doc| doc.revisions.push(Revision::new(RevisionKind::Insert, "Mira", "2026-10-23T00:00:00Z"))),
        ("comment", |doc| {
            doc.comments.insert(1, Comment { author: "Mira".into(), ..Default::default() });
        }),
        ("glossary", |doc| doc.glossary.push(BuildingBlock { name: "Sign-off".into(), ..Default::default() })),
    ];
    assert!(baseline.same_content(&baseline.clone()));
    for (property, edit) in mutations {
        let mut copy = baseline.clone();
        edit(&mut copy);
        assert!(!baseline.same_content(&copy), "content equality ignored {property}");
    }
    let mut touched = baseline.clone();
    body_paragraph_mut(&mut touched, 0).touch();
    assert!(baseline.same_content(&touched));

    let mut with_table = Document::from_text("Hello");
    with_table.body.insert(0, Arc::new(Block::Grid(Table::new(2, 2, 200.))));
    let mut copy = with_table.clone();
    Arc::make_mut(&mut copy.body[0]);
    assert!(!Arc::ptr_eq(&with_table.body[0], &copy.body[0]));
    assert!(with_table.same_content(&copy));
    if let Block::Grid(table) = Arc::make_mut(&mut copy.body[0]) {
        table.rows[1].cells[1].blocks = blocks("x");
    }
    assert!(!with_table.same_content(&copy));
}

#[test]
fn json_round_trip() {
    let mut source = Document::from_text("Hello\nWorld");
    make_bold(&mut source);
    let encoded = serde_json::to_vec(&source).unwrap();
    let recovered: Document = serde_json::from_slice(&encoded).unwrap();
    let text = body_text(&recovered);
    let first = recovered.para(StoryRef::Body, &Path::top(0)).unwrap();
    assert_eq!((text.as_str(), first.runs[0].props.bold), ("Hello\nWorld", Some(true)));
}

#[test]
fn ensure_nonempty_repairs() {
    let mut doc = Document { body: vec![Arc::new(Block::Grid(Table::new(1, 1, 100.)))], ..Document::default() };
    doc.ensure_nonempty();
    assert!(doc.body.last().unwrap().as_para().is_some());
}

fn drawing(id: u32, story: Option<u32>, kind: para::ShapeKind) -> InlineObject {
    InlineObject::Shape {
        extra: connector::ShapeExtra { id, ..Default::default() },
        kind,
        story,
        w: 50.,
        h: 20.,
        stroke_width: 0.,
        fill: None,
        stroke: None,
        freeform: None,
        effects: Default::default(),
        float: Default::default(),
    }
}

pub(crate) fn text_box(story: u32) -> InlineObject {
    drawing(0, Some(story), para::ShapeKind::TextBox)
}

fn rectangle(id: u32, story: Option<u32>) -> InlineObject {
    drawing(id, story, para::ShapeKind::Rectangle)
}

fn group(children: Vec<InlineObject>) -> InlineObject {
    let members = children
        .into_iter()
        .map(|obj| para::GroupChild {
            obj,
            x: 0.,
            y: 0.,
            #[cfg(feature = "reader-schema")]
            link: None,
        })
        .collect();
    InlineObject::Group { children: members, canvas: None, w: 100., h: 100., ch_w: 100., ch_h: 100., float: Default::default() }
}

fn grouped(mut drawing: InlineObject, depth: usize) -> InlineObject {
    for _ in 0..depth {
        drawing = group(vec![drawing]);
    }
    drawing
}

fn add_boxes<const N: usize>(doc: &mut Document, names: [&str; N]) -> [u32; N] {
    names.map(|text| doc.add_part(PartKind::TextBox, blocks(text)))
}

fn part_caret(story: u32) -> Pos {
    Pos::new(StoryRef::part(story), Path::top(0), 0)
}

fn place(doc: &mut Document, caret: Pos, object: InlineObject) -> Pos {
    doc.insert_object(&caret, object, &CharProps::default()).unwrap()
}

fn place_in_story(doc: &mut Document, at: Option<u32>, object: InlineObject) {
    place(doc, at.map_or(Pos::body(0, 0), part_caret), object);
}

fn after_pruning(doc: &mut Document, removed: usize, remaining: &[u32]) {
    assert_eq!(doc.prune_text_boxes(), removed);
    assert!(doc.parts.keys().copied().eq(remaining.iter().copied()));
}

fn set_link(doc: &mut Document, source: u32, target: u32) {
    doc.parts.get_mut(&source).unwrap().body.next = Some(target);
}

fn nested_tables(mut blocks: Blocks, depth: usize) -> Blocks {
    for _ in 0..depth {
        let mut table = Table::new(1, 1, 100.);
        table.rows[0].cells[0].blocks = blocks;
        blocks = vec![Arc::new(Block::Grid(table))];
    }
    blocks
}

#[test]
fn media_lookup_resumes_after_nested_empty_cells_and_visits_note_stories() {
    let mut doc = Document::default();
    let key = doc.add_generated_media(vec![7, 17, 8], "png");
    let mut grid = Table::new(2, 2, 120.);
    grid.rows[0].cells[0].blocks = nested_tables(Vec::new(), 3);
    grid.rows[1].cells[1].props.picture = Some(Box::new(props::CellPicture { media: key.clone(), ..Default::default() }));
    let mut notice = nested_tables(blocks("first"), 2);
    notice.push(Arc::new(Block::Grid(grid)));
    doc.endnote_separators.continuation_notice = Some(notice);
    doc.discard_unused_generated_media(&key);
    assert!(doc.media.contains_key(&key));
    doc.endnote_separators.continuation_notice = None;
    doc.discard_unused_generated_media(&key);
    assert!(!doc.media.contains_key(&key));
}

fn with_drawing(text: &str, item: InlineObject) -> Blocks {
    let mut anchor = paragraph(text);
    anchor.insert_object(0, item, &CharProps::default()).unwrap();
    vec![para_block(anchor)]
}

fn box_anchor(story: u32, id: u32) -> Blocks {
    with_drawing("cell", drawing(id, Some(story), para::ShapeKind::TextBox))
}

fn footnote(id: u32) -> InlineObject {
    InlineObject::NoteRef { id, kind: para::NoteKind::Footnote, custom: String::new() }
}

#[test]
fn text_box_anchor_finds_the_owning_shape() {
    let mut doc = Document::from_text("Before after");
    let [id] = add_boxes(&mut doc, ["Inside"]);
    place_in_story(&mut doc, None, drawing(0, None, para::ShapeKind::TextBox));
    let anchor_end = place(&mut doc, Pos::body(0, 10), text_box(id));
    assert_eq!([doc.text_box_anchor(id), doc.text_box_anchor(id + 1)], [Some(anchor_end), None]);
}

#[test]
fn word_count_including_notes_counts_used_boxes_and_notes_only() {
    let mut doc = Document::from_text("one two");
    let [outer, inner, _orphan] = add_boxes(&mut doc, ["three four", "five", "orphan words here"]);
    let note = doc.add_part(PartKind::Footnote, blocks("six seven"));
    let header = doc.add_part(PartKind::Header, blocks("header words"));
    doc.add_part(PartKind::Comment, blocks("comment words"));

    place(&mut doc, Pos::body(0, 3), text_box(outer));
    place_in_story(&mut doc, Some(outer), text_box(inner));
    place_in_story(&mut doc, None, footnote(note));
    place_in_story(&mut doc, None, text_box(header));
    let order = [StoryRef::Body, StoryRef::part(note), StoryRef::part(outer), StoryRef::part(inner)];
    assert_eq!(doc.counted_stories(), order);
    assert_eq!((doc.word_count(), doc.word_count_including_notes()), (2, 7));
}

#[test]
fn counted_stories_survive_self_nested_boxes() {
    let mut doc = Document::from_text("a");
    let [id] = add_boxes(&mut doc, ["b"]);
    for host in [None, Some(id)] {
        place_in_story(&mut doc, host, text_box(id));
    }
    assert_eq!(doc.word_count_including_notes(), 2);
}

#[test]
fn prune_text_boxes_drops_only_unshown_ones() {
    let mut doc = Document::from_text("body");
    after_pruning(&mut doc, 0, &[]);
    let [shown, child, dead, dead_child] = add_boxes(&mut doc, ["shown", "inside shown", "deleted box", "inside the deleted box"]);
    let header = doc.add_part(PartKind::Header, blocks("header"));
    let [in_header] = add_boxes(&mut doc, ["box in the header"]);
    for (host, target) in [(None, shown), (Some(shown), child), (Some(dead), dead_child), (Some(header), in_header)] {
        place_in_story(&mut doc, host, text_box(target));
    }
    let keep = [shown, child, header, in_header];
    after_pruning(&mut doc, 2, &keep);
    after_pruning(&mut doc, 0, &keep);
}

#[test]
fn prune_text_boxes_follows_chain_links_transitively() {
    let mut doc = Document::from_text("body");
    let [head, middle, tail, nested, cycle_a, cycle_b, orphan, orphan_next, broken] = add_boxes(
        &mut doc,
        ["head", "continuation", "tail", "nested in continuation", "cycle a", "cycle b", "unreached head", "unreached tail", "dangling link"],
    );
    for (drawing_id, anchored) in [(1, head), (2, cycle_a), (3, broken)] {
        doc.body.extend(box_anchor(anchored, drawing_id));
    }
    doc.parts.get_mut(&middle).unwrap().blocks.extend(box_anchor(nested, 4));
    for (parent, child) in [(head, middle), (middle, tail), (cycle_a, cycle_b), (cycle_b, cycle_a), (orphan, orphan_next), (broken, 9999)] {
        set_link(&mut doc, parent, child);
    }

    let live = [head, middle, tail, nested, cycle_a, cycle_b, broken];
    after_pruning(&mut doc, 2, &live);
    let links = [head, middle, broken].map(|part| doc.parts[&part].body.next);
    assert_eq!(links, [Some(middle), Some(tail), None]);
    assert_eq!([middle, tail].map(|id| doc.plain_text(StoryRef::part(id))), ["continuation\ncell", "tail"]);
    after_pruning(&mut doc, 0, &live);
}

#[test]
fn prune_text_boxes_preserves_preexisting_dangling_link_when_nothing_pruned() {
    let mut doc = Document::from_text("body");
    let live @ [head, tail, broken] = add_boxes(&mut doc, ["head", "tail", "dangling"]);
    for (index, id) in [head, tail, broken].into_iter().enumerate() {
        doc.body.extend(box_anchor(id, index as u32 + 1));
    }
    set_link(&mut doc, head, tail);
    set_link(&mut doc, broken, 9999);
    after_pruning(&mut doc, 0, &live);
    assert_eq!([head, broken].map(|id| doc.parts[&id].body.next), [Some(tail), Some(9999)]);
}

#[test]
fn prune_text_boxes_keeps_separator_anchored_boxes_and_chains() {
    let mut doc = Document::from_text("body");
    let [separator, follower, notice, orphan] =
        add_boxes(&mut doc, ["in footnote separator", "chained from separator box", "in endnote notice", "unshown"]);
    set_link(&mut doc, separator, follower);
    doc.footnote_separators.separator = Some(with_drawing("", text_box(separator)));
    doc.endnote_separators.continuation_notice = Some(with_drawing("", text_box(notice)));
    let retained = [separator, follower, notice];
    after_pruning(&mut doc, 1, &retained);
    assert!(doc.story(StoryRef::part(orphan)).is_none());
    assert_eq!(doc.parts[&separator].body.next, Some(follower));
    after_pruning(&mut doc, 0, &retained);
}

#[test]
fn nested_group_text_boxes_are_collected_and_slots_repointed_in_order() {
    let mut mixed = group(vec![
        text_box(1),
        drawing(0, None, para::ShapeKind::TextBox),
        grouped(text_box(2), 1),
        group(vec![grouped(text_box(3), 1), text_box(4)]),
        grouped(text_box(5), 39),
    ]);
    assert_eq!(mixed.text_boxes(), [1, 2, 3, 4, 5]);
    let slots = mixed.text_box_slots();
    assert_eq!(slots.len(), 6);
    slots.into_iter().flatten().for_each(|value| *value += 100);
    assert_eq!(mixed.text_boxes(), [101, 102, 103, 104, 105]);
}

#[test]
fn prune_text_boxes_keeps_nested_group_boxes_and_drops_unreachable() {
    let mut doc = Document::from_text("body");
    let [level_two, level_three, level_forty, linked, orphan, orphan_child] =
        add_boxes(&mut doc, ["depth 2", "depth 3", "depth 40", "linked follower", "unreachable", "inside unreachable"]);
    set_link(&mut doc, level_two, linked);
    set_link(&mut doc, level_three, 9999);
    for (depth, target) in [(2, level_two), (3, level_three), (40, level_forty), (2, linked)] {
        place_in_story(&mut doc, None, grouped(text_box(target), depth));
    }
    place_in_story(&mut doc, Some(orphan), grouped(text_box(orphan_child), 2));

    let retained = [level_two, level_three, level_forty, linked];
    after_pruning(&mut doc, 2, &retained);
    assert_eq!([level_two, level_three, level_forty].map(|id| doc.plain_text(StoryRef::part(id))), ["depth 2", "depth 3", "depth 40"]);
    assert_eq!([level_two, level_three].map(|id| doc.parts[&id].body.next), [Some(linked), None]);
    after_pruning(&mut doc, 0, &retained);
}

#[test]
fn prune_text_boxes_terminates_on_cyclic_nested_group_stories() {
    let mut doc = Document::from_text("body");
    let [visible_a, visible_b, hidden_a, hidden_b] = add_boxes(&mut doc, ["a", "b", "dead c", "dead d"]);
    for (owner, child) in [(None, visible_a), (Some(visible_a), visible_b), (Some(hidden_a), hidden_b), (Some(hidden_b), hidden_a)] {
        place_in_story(&mut doc, owner, grouped(text_box(child), 2));
    }
    place_in_story(&mut doc, Some(visible_b), grouped(group(vec![text_box(visible_a), text_box(visible_b)]), 2));
    after_pruning(&mut doc, 2, &[visible_a, visible_b]);
    assert_eq!(doc.counted_stories(), [StoryRef::Body, StoryRef::part(visible_a), StoryRef::part(visible_b)]);
}

#[test]
fn adopting_relinks_lists_in_deeply_nested_tables() {
    let mut destination = Document::from_text("ours");
    let mut source = Document::from_text("theirs");
    let local_id = list(&mut destination, ListKind::Bullet);
    let source_id = list(&mut source, ListKind::Bullet);
    assert_eq!(local_id, source_id);
    source.body = nested_tables(vec![list_item("item", source_id)], 20);
    let mut imported = Vec::new();
    for block in destination.adopt(source).blocks {
        edit::each_para(&block, 0, &mut |paragraph| {
            if let Some(reference) = paragraph.props.numbering {
                imported.push(reference.num());
            }
        });
    }
    assert_eq!(imported.len(), 1);
    assert_ne!(imported[0], local_id);
}

#[test]
fn adopting_a_table_keeps_the_author_of_a_merge_in_earlier_cell_formatting() {
    use props::{CellMergeChange, CellProps, MergeMark, PropChange};
    let revision = |author| Revision::new(RevisionKind::Format, author, "");
    let mut target = Document::default();
    target.revisions.push(revision("Destination editor"));
    let mut source = Document { revisions: ["Merge editor", "First formatter", "Last formatter"].map(revision).into(), ..Document::default() };

    let merge = CellMergeChange::new(0, Some(MergeMark::Restart), None);
    let initial = CellProps { merge_change: Some(merge), ..CellProps::default() };
    let history = CellProps { fmt_change: PropChange::boxed(1, initial), merge_change: Some(merge.with_revision(3)), ..CellProps::default() };
    let mut table = Table::new(1, 1, 100.);
    table.rows[0].cells[0].props.fmt_change = PropChange::boxed(2, history);
    source.body = vec![Arc::new(Block::Grid(table))];

    let imported = target.adopt(source);
    let Block::Grid(table) = &imported.blocks[0] else { panic!("missing imported table") };
    let latest = table.rows[0].cells[0].props.fmt_change.as_deref().unwrap();
    let older = latest.edit.previous.fmt_change.as_deref().unwrap();
    let old_merge = older.edit.previous.merge_change.unwrap();
    let author = |id| target.revisions[id as usize].author.as_str();
    assert_eq!((author(old_merge.rev), author(older.edit.revision)), ("Merge editor", "First formatter"));
    assert_eq!(old_merge.current(), Some(MergeMark::Restart));
    assert!(latest.edit.previous.merge_change.is_none(), "missing source revision");
}

#[test]
fn text_boxes_shown_from_deeply_nested_tables_are_kept() {
    let mut doc = Document::from_text("body");
    let [depth_seventeen, depth_forty, inner] = add_boxes(&mut doc, ["17 tables down", "40 tables down", "deep in a box"]);
    let outer = doc.add_part(PartKind::TextBox, nested_tables(box_anchor(inner, 0), 18));
    let [in_header] = add_boxes(&mut doc, ["deep in a header"]);
    let header = doc.add_part(PartKind::Header, nested_tables(box_anchor(in_header, 0), 20));
    let [unshown] = add_boxes(&mut doc, ["shown nowhere"]);
    doc.body.extend(nested_tables(box_anchor(depth_seventeen, 0), 17));
    doc.body.extend(nested_tables(box_anchor(depth_forty, 7), 40));
    doc.body.extend(box_anchor(outer, 0));

    let remain = [depth_seventeen, depth_forty, inner, outer, in_header, header];
    after_pruning(&mut doc, 1, &remain);
    assert!(doc.story(StoryRef::part(unshown)).is_none());
    after_pruning(&mut doc, 0, &remain);
    let expected = [StoryRef::Body, StoryRef::part(depth_seventeen), StoryRef::part(depth_forty), StoryRef::part(outer), StoryRef::part(inner)];
    assert_eq!(doc.counted_stories(), expected);
    assert_eq!(doc.next_shape_id(), 8);
}

#[test]
fn a_deeply_nested_table_is_copied_with_its_text_boxes() {
    let mut source = Document::from_text("body");
    let [origin] = add_boxes(&mut source, ["deep box"]);
    source.body.extend(nested_tables(box_anchor(origin, 0), 17));
    let fragment = source.body_fragment();
    assert!(fragment.parts.keys().copied().eq([origin]));

    let mut target = Document::default();
    let [collision] = add_boxes(&mut target, ["its own box"]);
    assert_eq!(collision, origin);
    target.body = box_anchor(collision, 0);
    target.insert_fragment(&target.end_of(StoryRef::Body), &fragment).unwrap();
    let mut contents = Vec::new();
    target.objects_in_reading_order(&mut |drawing| {
        if let Some(id) = drawing.text_box() {
            contents.push(target.plain_text(StoryRef::part(id)));
        }
    });
    assert_eq!(contents, ["its own box", "deep box"]);
}

#[test]
fn notes_in_text_box_follow_nested_boxes_once() {
    let mut doc = Document::default();
    let [outer, inner] = add_boxes(&mut doc, ["", ""]);
    let [first, second] = [(); 2].map(|()| doc.add_part(PartKind::Footnote, Blocks::new()));
    for (host, object) in [(outer, text_box(outer)), (outer, text_box(inner)), (outer, footnote(first)), (inner, footnote(second))] {
        place_in_story(&mut doc, Some(host), object);
    }
    assert_eq!(doc.notes_in_text_box(outer), [first, second]);
    assert_eq!(doc.notes_in_text_box(inner), [second]);
    assert!(doc.notes_in_text_box(first).is_empty());
}

fn field(instruction: &str) -> InlineObject {
    InlineObject::FieldStart {
        instr: instruction.into(),
        dirty: false,
        locked: false,
        #[cfg(feature = "reader-schema")]
        form: String::new(),
    }
}

fn attach_markers(paragraph: &mut Paragraph, markers: impl IntoIterator<Item = (usize, InlineObject)>) {
    let format = CharProps::default();
    for (offset, object) in markers {
        paragraph.insert_object(offset, object, &format).unwrap();
    }
}

#[test]
fn field_ranges_pair_across_paragraphs_and_nest() {
    use InlineObject::FieldEnd;
    const OUTER: &str = "ADDIN ZOTERO_ITEM CSL_CITATION {}";
    const INNER: &str = "ADDIN inner";
    const BIBLIOGRAPHY: &str = "ADDIN ZOTERO_BIBL {} CSL_BIBLIOGRAPHY";
    let mut doc = Document::from_text("See (Smith 2020).\nBib one\nBib two");
    let first = body_paragraph_mut(&mut doc, 0);
    let close_outer = first.len() - 1 + MARKER_BYTES;
    attach_markers(first, [(4, field(OUTER)), (close_outer, FieldEnd), (7, field(INNER)), (10, FieldEnd)]);
    place(&mut doc, Pos::body(1, 0), field(BIBLIOGRAPHY));
    let end = doc.end_of(StoryRef::Body);
    place(&mut doc, end, FieldEnd);

    let ranges = doc.field_ranges(StoryRef::Body);
    assert_eq!(ranges.len(), 3);
    assert!(ranges[0].instr.starts_with("ADDIN ZOTERO_ITEM"));
    assert_eq!((ranges[0].start.off, ranges[0].depth), (4, 0));
    assert_eq!((ranges[1].instr.as_str(), ranges[1].depth), (INNER, 1));
    assert_eq!([&ranges[2].start.path, &ranges[2].end.path], [&Path::top(1), &Path::top(2)]);
    assert!(!doc.has_unbalanced_field_ranges());
    assert_eq!(doc.balance_field_ranges(), 0);
    assert_eq!(body_text(&doc), "See (Smith 2020).\nBib one\nBib two");
}

#[test]
fn a_field_spanning_a_table_does_not_pair_with_its_cell_markers() {
    use InlineObject::FieldEnd;
    let mut doc = Document::from_text("before\nafter");
    let mut cell = paragraph("inside");
    attach_markers(&mut cell, [(0, FieldEnd), (MARKER_BYTES, field("orphan cell start"))]);
    let mut table = Table::new(1, 1, 100.0);
    table.rows[0].cells[0].blocks = vec![para_block(cell)];
    doc.body.insert(1, Arc::new(Block::Grid(table)));
    place(&mut doc, Pos::body(0, 0), field("outer field"));
    place(&mut doc, Pos::body(2, "after".len()), FieldEnd);

    let ranges = doc.field_ranges(StoryRef::Body);
    assert_eq!(ranges.len(), 1);
    assert_eq!((ranges[0].instr.as_str(), &ranges[0].start.path, &ranges[0].end.path), ("outer field", &Path::top(0), &Path::top(2)));
    assert!(doc.has_unbalanced_field_ranges());
    assert_eq!(doc.balance_field_ranges(), 2);
    assert!(!doc.has_unbalanced_field_ranges());
    assert_eq!(doc.field_ranges(StoryRef::Body), ranges);
    assert_eq!(doc.para(StoryRef::Body, &Path(vec![1, 0, 0, 0])).unwrap().text, "inside");
}

#[test]
fn orphan_field_markers_are_removed() {
    use InlineObject::FieldEnd;
    let mut doc = Document::from_text("ab\ncd");
    attach_markers(body_paragraph_mut(&mut doc, 0), [(0, FieldEnd), (1 + MARKER_BYTES, field("ADDIN x")), (2 + 2 * MARKER_BYTES, FieldEnd)]);
    place(&mut doc, Pos::body(1, 1), field("ADDIN open"));
    assert!(doc.has_unbalanced_field_ranges());
    assert_eq!(doc.balance_field_ranges(), 2);
    assert!(!doc.has_unbalanced_field_ranges());
    let instructions: Vec<_> = doc.field_ranges(StoryRef::Body).into_iter().map(|range| range.instr).collect();
    assert_eq!(instructions, ["ADDIN x"]);
    assert_eq!(body_text(&doc), "ab\ncd");
}

#[test]
fn custom_props_set_get_remove() {
    let mut doc = Document::default();
    const STORED_KEY: &str = "ZOTERO_PREF_1";
    assert!(doc.custom_prop(STORED_KEY).is_none());
    for (key, value) in [(STORED_KEY, "<data/>"), ("Other", "x"), ("zotero_pref_1", "<data2/>")] {
        doc.set_custom_prop(key, value);
    }
    assert_eq!(doc.custom_props.len(), 2);
    assert_eq!(doc.custom_props[0].name, STORED_KEY);
    assert_eq!(doc.custom_prop("Zotero_Pref_1"), Some("<data2/>"));
    let removal = [(); 2].map(|()| doc.remove_custom_prop("other"));
    assert_eq!(removal, [true, false]);
    assert_eq!(doc.custom_props.len(), 1);
}

fn markers(n: usize) -> String {
    para::OBJ.to_string().repeat(n)
}

fn run(text: &str, props: CharProps) -> Run {
    Run::new(text.len(), props)
}

fn raw_paragraph(text: String, objects: Vec<InlineObject>, props: CharProps) -> Paragraph {
    let formatting = run(&text, props);
    Paragraph { text, objects, runs: vec![formatting], ..Paragraph::new() }
}

fn marker_block(objects: Vec<InlineObject>) -> Arc<Block> {
    para_block(raw_paragraph(markers(objects.len()), objects, CharProps::default()))
}

fn control_start(block: bool) -> InlineObject {
    InlineObject::ControlStart { control: Box::new(ContentControl { block, ..Default::default() }) }
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews the measured time")]
fn object_walks_are_linear_in_the_paragraph() {
    use InlineObject::{BookmarkStart, FieldEnd, PermEnd, PermStart};
    let total = 40_000;
    let mut markers = Vec::with_capacity(total * 5);
    for id in 0..total as u32 {
        markers.extend([
            BookmarkStart { name: format!("b{id}") },
            field("ADDIN x"),
            PermStart { id, group: "everyone".into(), editor: String::new() },
        ]);
    }
    markers.extend((0..total as u32).flat_map(|id| [FieldEnd, PermEnd { id }]));
    let mut doc = Document { body: vec![marker_block(markers)], ..Document::default() };
    let start = Instant::now();
    assert_eq!([doc.bookmarks().len(), doc.field_ranges(StoryRef::Body).len()], [total; 2]);
    let ranges = doc.perm_ranges();
    assert_eq!(ranges.len(), total);
    assert!(ranges.into_iter().all(|range| range.end.off > range.start.off));
    assert!(doc.text_box_anchor(7).is_none());
    let first_end = total * 3 * MARKER_BYTES;
    assert_eq!(doc.past_field_ends(&Pos::body(0, first_end)), Pos::body(0, first_end + MARKER_BYTES));
    within_time_budget(start);

    doc.body[0] = marker_block(vec![FieldEnd; total]);
    let start = Instant::now();
    let final_caret = Pos::body(0, total * MARKER_BYTES);
    assert_eq!(doc.past_field_ends(&Pos::body(0, 0)), final_caret);
    doc.body[0] = marker_block((0..total).map(|_| control_start(true)).collect());
    assert_eq!(doc.typing_pos(&final_caret), final_caret);
    within_time_budget(start);
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews the measured time")]
fn deleting_across_many_lone_control_markers_is_not_quadratic() {
    let mut doc = Document::from_text("before\n\nafter");
    doc.body[1] = marker_block((0..3_000).map(|_| control_start(false)).collect());
    let start = Pos::body(0, 3);
    let end = Pos::body(2, 2);
    let clock = Instant::now();
    assert_eq!(doc.delete_range(&start, &end).unwrap(), start);
    assert_eq!(body_text(&doc), "befter");
    within_time_budget(clock);
}

#[test]
fn control_markers_kept_are_sorted() {
    let mut doc = Document::from_text("before");
    for _ in 0..6 {
        doc.body.extend([marker_block(vec![control_start(false), control_start(false)]), marker_block(vec![InlineObject::ControlEnd; 2])]);
    }
    doc.body.extend(blocks("after"));
    let after_marker = |line| Pos::body(line, MARKER_BYTES);
    for (from, to) in [(after_marker(2), after_marker(11)), (after_marker(1), after_marker(12)), (after_marker(3), Pos::body(8, 0))] {
        let markers = doc.kept_control_markers(&from, &to);
        assert!(!markers.is_empty(), "{from:?}..{to:?}");
        assert!(markers.windows(2).all(|pair| pair[0] < pair[1]), "out of order or repeated: {markers:?}");
    }
}

fn table_controls(name: &str, opens: usize, closes: usize) -> Arc<Block> {
    let mut table = Table::new(1, 1, 100.);
    table.boundary.edit().open = (0..opens).map(|num| ContentControl { tag: format!("{name}_{num}"), ..Default::default() }).collect();
    table.boundary.edit().end_markers.set(closes as u32);
    Arc::new(Block::Grid(table))
}

fn table_orphans(doc: &Document) -> Vec<(Path, usize, bool)> {
    let (mut paragraphs, mut tables) = (Vec::new(), Vec::new());
    crate::control::orphans(&doc.body, &mut Vec::new(), 0, &mut paragraphs, &mut tables);
    assert!(paragraphs.is_empty());
    tables
}

fn table_at(doc: &Document, index: usize) -> &Table {
    let Block::Grid(table) = doc.body[index].as_ref() else { panic!("expected table at block {index}") };
    table
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews the measured time")]
fn lone_table_open_markers_linear_time() {
    let mut doc = Document::default();
    let count = 2_000;
    doc.body.insert(0, table_controls("ctrl", count, 0));
    let start = Instant::now();
    let found = table_orphans(&doc);
    assert!(found.into_iter().eq((0..count).map(|ordinal| (Path::top(0), ordinal, true))));
    assert!(doc.has_unbalanced_controls());
    assert_eq!(doc.balance_controls(), count);
    assert!(!doc.has_unbalanced_controls());
    within_time_budget(start);
    assert!(table_at(&doc, 0).boundary.markers().open.is_empty());
}

#[test]
fn lone_table_open_markers_mixed_tables_and_paired() {
    let mut doc = Document { body: vec![table_controls("t0", 3, 1), table_controls("t1", 2, 0)], ..Document::default() };
    let unmatched = [0, 1].into_iter().flat_map(|table| [0, 1].map(move |control| (Path::top(table), control, true))).collect::<Vec<_>>();
    assert_eq!(table_orphans(&doc), unmatched);
    assert_eq!(doc.balance_controls(), 4);
    assert!(!doc.has_unbalanced_controls());
    let first = table_at(&doc, 0).boundary.markers();
    assert_eq!((first.open.len(), first.open[0].tag.as_str(), first.end_markers.raw()), (1, "t0_2", 1));
    let second = table_at(&doc, 1).boundary.markers();
    assert_eq!((second.open.len(), second.end_markers.raw()), (0, 0));
}

fn missing_part(part: String, story: String) -> MissingPicture {
    MissingPicture::new(part, story, MissingPictureReason::MissingPart)
}

#[test]
fn missing_picture_names_are_capped_at_a_char_boundary() {
    let mut doc = Document::default();
    let long = "é".repeat(5_000);
    doc.missing_pictures.push(missing_part(long.clone(), long));
    let item = &doc.missing_pictures.list[0];
    assert_eq!([item.part(), item.story()].map(|name| name.chars().count()), [1_024; 2]);
}

#[test]
fn missing_pictures_are_capped_deduplicated_and_not_content() {
    let pristine = Document::default();
    let mut doc = pristine.clone();
    let report = |index| missing_part(format!("p{index}"), "word/document.xml".into());
    for duplicate in [0, 0] {
        doc.missing_pictures.push(report(duplicate));
    }
    assert_eq!(doc.missing_pictures.list.len(), 1);
    for id in 1..MAX_MISSING_PICTURES + 3 {
        doc.missing_pictures.push(report(id));
    }
    assert_eq!((doc.missing_pictures.list.len(), doc.missing_pictures.truncated), (MAX_MISSING_PICTURES, true));
    assert_eq!(doc, pristine);
    assert!(doc.same_content(&pristine));
    assert!(!serde_json::to_string(&doc).unwrap().contains("p0"));
    assert_eq!(MissingPictureReason::ExternalTarget.label(), "external target");
}

fn check_run_lengths(p: &Paragraph) {
    assert_eq!(p.runs.iter().map(|run| run.len).sum::<usize>(), p.text.len(), "run bytes must cover the text");
}

fn sample_fields() -> Document {
    let mut doc = Document::from_text("abc");
    attach_markers(body_paragraph_mut(&mut doc, 0), [(1, field("A")), (2 + MARKER_BYTES, field("B"))]);
    doc
}

#[test]
fn normalize_runs_reconciles_objects_with_markers() {
    let expected = [field("A"), field("B")];
    let cases = [true, false];
    for surplus_object in cases {
        let mut doc = sample_fields();
        let p = body_paragraph_mut(&mut doc, 0);
        if surplus_object {
            p.objects.push(field("C"));
        } else {
            p.text.push(para::OBJ);
            p.runs[0].len += MARKER_BYTES;
        }
        doc.normalize_runs();
        let p = body_paragraph_mut(&mut doc, 0);
        assert_eq!(p.text.matches(para::OBJ).count(), expected.len());
        assert_eq!(p.objects, expected);
        check_run_lengths(p);
        if !surplus_object {
            p.delete(1, 1 + MARKER_BYTES).unwrap();
            assert_eq!(p.objects, [field("B")]);
        }
    }

    let mut doc = sample_fields();
    let p = body_paragraph_mut(&mut doc, 0);
    p.objects.push(field("Surplus"));
    p.runs[0].len = 1;
    let imported = doc.body.clone();
    doc.footnote_separators.continuation_notice = Some(imported.clone());
    doc.endnote_separators.separator = Some(imported.clone());
    doc.glossary.push(BuildingBlock { name: "Quick Parts example".into(), blocks: imported, ..Default::default() });
    doc.normalize_runs();
    for story in
        [doc.footnote_separators.continuation_notice.as_ref().unwrap(), doc.endnote_separators.separator.as_ref().unwrap(), &doc.glossary[0].blocks]
    {
        let p = story[0].as_para().unwrap();
        assert_eq!(p.objects, expected);
        check_run_lengths(p);
    }

    let steps = |extra: usize| {
        let mut p = raw_paragraph(format!("{}x", markers(extra + 1)), vec![field("A")], CharProps::default());
        crate::work::count(|| {
            p.reconcile_objects();
            assert_eq!(p.text, format!("{}x", para::OBJ));
            std::hint::black_box(&p);
        })
    };
    let [small, large] = [2_000, 16_000].map(steps);
    assert!(small > 0, "expected work instrumentation");
    assert!(large as f64 <= small as f64 * 12., "2,000 markers took {small} steps, 16,000 took {large}");
}

#[test]
fn reconcile_objects_drops_many_unmatched_markers_in_one_pass() {
    let gap = markers(50_000);
    let kept = para::OBJ;
    let mut p = raw_paragraph(format!("{kept}x{kept}{gap}y{gap}z"), vec![field("A"), field("B")], CharProps::default());
    p.reconcile_objects();
    assert_eq!(p.text, format!("{kept}x{kept}yz"));
    assert_eq!(p.objects, [field("A"), field("B")]);
    check_run_lengths(&p);
}

#[test]
fn reconcile_objects_keeps_every_matched_object() {
    let count = 100_050;
    let mut p = raw_paragraph(markers(count), vec![field("A"); count], CharProps::default());
    p.reconcile_objects();
    assert_eq!((p.objects.len(), p.text.matches(para::OBJ).count()), (count, count));
    check_run_lengths(&p);
}

fn rich_fixture<const N: usize>(segments: [(String, CharProps); N]) -> Paragraph {
    let mut p = Paragraph::new();
    for (text, props) in segments {
        p.runs.push(run(&text, props));
        p.text.push_str(&text);
    }
    p
}

#[test]
fn reconcile_objects_keeps_run_props_across_several_runs() {
    let plain = CharProps::default();
    let bold = CharProps { bold: Some(true), ..CharProps::default() };
    let italic = CharProps { italic: Some(true), ..CharProps::default() };
    let glyph = para::OBJ;
    let mut p = rich_fixture([
        (format!("a{glyph}b{glyph}"), plain.clone()),
        (markers(2), bold),
        (format!("{glyph}c{glyph}"), italic.clone()),
        ("d".into(), plain.clone()),
    ]);
    p.objects.push(field("A"));
    p.reconcile_objects();
    assert_eq!(p.text, format!("a{glyph}bcd"));
    assert_eq!(p.objects, [field("A")]);
    assert_eq!(p.runs, [run(&format!("a{glyph}b"), plain.clone()), run("c", italic), run("d", plain)]);
}

#[test]
fn reconcile_objects_marker_on_run_boundary_shrinks_the_right_run() {
    let plain = CharProps::default();
    let bold = CharProps { bold: Some(true), ..CharProps::default() };
    let mut p = rich_fixture([("ab".into(), plain.clone()), (format!("{}cd", para::OBJ), bold.clone())]);
    p.reconcile_objects();
    assert_eq!(p.text, "abcd");
    assert_eq!(p.runs, [run("ab", plain), run("cd", bold)]);
}

#[test]
fn reconcile_objects_all_unmatched_markers_empties_the_paragraph() {
    let style = CharProps { bold: Some(true), ..CharProps::default() };
    let mut p = raw_paragraph(markers(3), Vec::new(), style.clone());
    p.mark.ins = Some(7);
    p.reconcile_objects();
    assert_eq!((p.text.len(), p.objects.len(), p.runs.len()), (0, 0, 0));
    assert_eq!(p.mark, CharProps { ins: Some(7), ..style });
}

#[test]
fn next_shape_id_accounts_for_shapes_in_nested_groups() {
    let mut doc = Document::from_text("body");
    place_in_story(&mut doc, None, grouped(rectangle(1, None), 2));
    assert_eq!(doc.next_shape_id(), 2);
    let siblings = group(vec![rectangle(42, None), grouped(rectangle(99, None), 35)]);
    place_in_story(&mut doc, None, grouped(siblings, 5));
    assert_eq!(doc.next_shape_id(), 100);
    let header = doc.add_part(PartKind::Header, blocks("hdr"));
    place_in_story(&mut doc, Some(header), grouped(rectangle(150, None), 3));
    assert_eq!(doc.next_shape_id(), 151);
}

fn assert_next_id(doc: &Document, expected: u32, in_use: &[u32]) {
    let allocated = doc.next_shape_id();
    assert_ne!(allocated, 0);
    assert!(!in_use.contains(&allocated), "reused existing drawing ID {allocated}");
    assert_eq!(allocated, expected);
}

#[test]
fn next_shape_id_preserves_flat_group_and_ungrouped_allocation() {
    let mut doc = Document::from_text("body");
    assert_next_id(&doc, 1, &[]);
    place_in_story(&mut doc, None, rectangle(0, None));
    assert_eq!(doc.next_shape_id(), 1);
    for id in [3, 7] {
        place_in_story(&mut doc, None, rectangle(id, None));
    }
    assert_eq!(doc.next_shape_id(), 8);
    place_in_story(&mut doc, None, group(vec![rectangle(12, None), rectangle(4, None)]));
    assert_eq!(doc.next_shape_id(), 13);
    place_in_story(&mut doc, None, grouped(rectangle(u32::MAX, None), 2));
    assert_next_id(&doc, 1, &[3, 4, 7, 12, u32::MAX]);
}

#[test]
fn next_shape_id_avoids_reissuing_u32_max_on_overflow() {
    let mut doc = Document::from_text("body");
    let max = u32::MAX;
    place_in_story(&mut doc, None, rectangle(max - 1, None));
    assert_next_id(&doc, max, &[max - 1]);
    let header = doc.add_part(PartKind::Header, blocks("hdr"));
    for (host, id, depth) in [(None, 1, 0), (Some(header), 2, 2), (None, max, 3)] {
        place_in_story(&mut doc, host, grouped(rectangle(id, None), depth));
    }
    let mut reserved = vec![1, 2, max - 1, max];
    for expected in [3, 4] {
        assert_next_id(&doc, expected, &reserved);
        let fresh = doc.next_shape_id();
        place_in_story(&mut doc, None, grouped(rectangle(fresh, None), 2));
        reserved.push(fresh);
    }
}

#[test]
fn next_shape_id_terminates_on_cyclic_nested_group_stories() {
    let mut doc = Document::from_text("body");
    let [a, b] = add_boxes(&mut doc, ["a", "b"]);
    for (owner, id, child) in [(None, 5, a), (Some(a), 10, b), (Some(b), 25, a)] {
        place_in_story(&mut doc, owner, grouped(rectangle(id, Some(child)), 2));
    }
    assert_next_id(&doc, 26, &[5, 10, 25]);
}

#[test]
fn next_shape_id_accounts_for_shapes_in_note_separators() {
    let mut doc = Document::from_text("body");
    let drawing = |id, depth| with_drawing("sep", grouped(rectangle(id, None), depth));

    doc.footnote_separators.separator = Some(drawing(1, 0));
    assert_next_id(&doc, 2, &[1]);

    doc.footnote_separators.continuation_separator = Some(drawing(2, 2));
    doc.footnote_separators.continuation_notice = Some(nested_tables(drawing(5, 0), 1));
    assert_next_id(&doc, 6, &[1, 2, 5]);

    doc.endnote_separators.separator = Some(drawing(9, 0));
    assert_next_id(&doc, 10, &[1, 2, 5, 9]);

    doc.endnote_separators.continuation_separator = Some(drawing(14, 3));
    assert_next_id(&doc, 15, &[1, 2, 5, 9, 14]);

    doc.endnote_separators.continuation_notice = Some(drawing(u32::MAX, 2));
    assert_next_id(&doc, 3, &[1, 2, 5, 9, 14, u32::MAX]);
}
