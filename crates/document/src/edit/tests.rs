use super::*;
use crate::{
    Rgb, StoryRef, Table,
    para::NoteKind,
    props::Align,
    styles::{Style, StyleKind},
    tests::paragraph as content,
};

fn doc(lines: &[&str]) -> Document {
    let mut document = Document::new();
    if !lines.is_empty() {
        document.body = lines.iter().flat_map(|line| line.split('\n')).map(|line| para_block(content(line.trim_end_matches('\r')))).collect();
    }
    document
}

fn fixtures_grid(rows: usize, cols: usize, labels: impl IntoIterator<Item = impl AsRef<str>>) -> Table {
    let mut grid = Table::new(rows, cols, 180.);
    for (label, cell) in labels.into_iter().zip(grid.rows.iter_mut().flat_map(|row| &mut row.cells)) {
        cell.blocks[0] = para_block(content(label.as_ref()));
    }
    grid
}

#[test]
fn crossed_paragraph_paths_equal_the_filtered_story_walk() {
    let mut document = doc(&["north", "south", "east", "west", "tail"]);
    let mut outer = fixtures_grid(3, 2, ["a", "b", "c", "d", "e", "f"]);
    let mut inner = fixtures_grid(2, 2, ["zero", "one", "two", "three"]);
    inner.rows[1].cells[0].blocks.push(para_block(content("next")));
    outer.rows[1].cells[1].blocks.insert(0, Arc::new(Block::Grid(inner)));
    document.insert_block(StoryRef::Body, &Path::top(2), Block::Grid(outer)).unwrap();
    document.insert_block(StoryRef::Body, &Path::top(4), Block::Grid(fixtures_grid(1, 3, ["g", "h", "i"]))).unwrap();
    let paths = document.para_paths(StoryRef::Body);
    for (i, first) in paths.iter().enumerate() {
        for (j, last) in paths.iter().enumerate() {
            let middle = &paths[i.min(j)..=i.max(j)];
            let anchor = Pos::new(StoryRef::Body, first.clone(), 0);
            let focus = Pos::new(StoryRef::Body, last.clone(), 0);
            assert_eq!(document.paths_between(&anchor, &focus), middle);
        }
    }
}

#[test]
fn basic_range_operations_preserve_content_and_carets() {
    let mut document = doc(&["hello   world"]);
    let point = Pos::body(0, 5);
    let tail = document.split_paragraph(&point).unwrap();
    assert_eq!(tail, Pos::body(1, 0));
    assert_eq!(document.plain_text(StoryRef::Body), "hello\n   world");
    assert_eq!(document.delete_range(&tail, &point).unwrap(), point);
    assert_eq!(document.plain_text(StoryRef::Body), "hello   world");

    let mut document = doc(&["elm", "beech", "yew"]);
    assert_eq!(document.delete_range(&Pos::body(2, 1), &Pos::body(0, 1)).unwrap(), Pos::body(0, 1));
    assert_eq!(document.plain_text(StoryRef::Body), "eew");
    assert_eq!(document.body.len(), 1);

    let mut document = doc(&["wind", "rain"]);
    document.format_range(&Pos::body(0, 1), &Pos::body(1, 2), &|style| style.bold = Some(true)).unwrap();
    for (index, expected) in [[None, Some(true), Some(true), Some(true)], [Some(true), Some(true), None, None]].into_iter().enumerate() {
        let paragraph = document.para_at(&Pos::body(index, 0)).unwrap();
        let found = std::array::from_fn(|byte| paragraph.props_of_char(byte).bold);
        assert_eq!(found, expected);
    }

    let mut document = doc(&["dawn", "night", "river"]);
    let excerpt = document.copy_range(&Pos::body(0, 2), &Pos::body(2, 3));
    assert_eq!(excerpt.plain_text(), "wn\nnight\nriv");
    assert_eq!(document.insert_fragment(&Pos::body(2, 5), &excerpt).unwrap(), Pos::body(4, 3));
    assert_eq!(document.plain_text(StoryRef::Body), "dawn\nnight\nriverwn\nnight\nriv");
    assert_eq!(document.insert_fragment(&Pos::body(0, 0), &Fragment::from_text("red ")).unwrap(), Pos::body(0, 4));
    assert!(document.plain_text(StoryRef::Body).starts_with("red dawn"));
}

#[test]
fn failed_range_validation_never_changes_the_document() {
    let mut document = doc(&["good", "éclair", "tail"]);
    document.insert_block(StoryRef::Body, &Path::top(2), Block::Grid(fixtures_grid(2, 1, ["left", "right"]))).unwrap();
    let original = document.clone();
    let start = Pos::body(0, 1);
    for end in [Pos::body(50, 0), Pos::body(1, 99), Pos::body(1, 1)] {
        assert!(document.delete_range(&start, &end).is_err());
        assert_eq!(document, original);
    }
    let cell = Pos::new(StoryRef::Body, Path(vec![2, 1, 0, 0]), 0);
    assert!(document.delete_range(&Pos::body(0, 99), &cell).is_err());
    assert_eq!(document, original);
}

#[test]
fn deleting_section_breaks_uses_the_nearest_inherited_headers_and_footers() {
    use crate::section::{HeaderSet, SectionProps};
    let header = |id| HeaderSet { default: Some(id), ..Default::default() };
    let mut document = doc(&["start", "middle", "finish"]);
    let layout = SectionProps { margin_left: 112., ..Default::default() };
    let parts = [
        SectionProps { headers: header(17), footers: header(19), ..Default::default() },
        SectionProps { headers: header(18), ..Default::default() },
        layout.clone(),
    ];
    for (index, properties) in parts.into_iter().enumerate() {
        document.para_mut(StoryRef::Body, &Path::top(index)).unwrap().section = Some(Box::new(properties));
    }
    assert_eq!(document.sections().len(), 4);
    document.delete_range(&Pos::body(0, 5), &Pos::body(2, 0)).unwrap();
    assert_eq!(document.plain_text(StoryRef::Body), "startfinish");
    let remaining = document.sections();
    assert_eq!(remaining.len(), 2);
    assert_eq!(*remaining[0].1, SectionProps { headers: header(18), footers: header(19), ..layout });
}

fn shade_style(document: &mut Document, name: &str, kind: crate::StyleKind, color: Rgb) {
    Arc::make_mut(&mut document.styles).upsert(crate::Style {
        id: name.into(),
        name: name.into(),
        kind,
        para: ParaProps { shading: Some(color), ..Default::default() },
        ..Default::default()
    });
}

#[test]
fn paste_resolves_background_by_destination_and_paste_shape() {
    const SOURCE: Rgb = Rgb(61, 62, 63);
    const BASE: Rgb = Rgb(35, 36, 37);
    let cases = [
        ("", 1, false, true, None, Some(SOURCE), Some(SOURCE)),
        ("seed", 1, false, true, None, None, None),
        ("", 2, true, true, None, Some(SOURCE), Some(SOURCE)),
        ("seed", 2, false, false, Some(BASE), None, Some(BASE)),
        ("seed", 2, false, true, Some(BASE), Some(BASE), Some(BASE)),
        ("", 2, false, true, None, None, Some(SOURCE)),
    ];
    for (initial, count, align, from_style, base, direct, effective) in cases {
        let mut document = doc(&[initial]);
        Arc::make_mut(&mut document.styles).default_para.shading = base;
        shade_style(&mut document, "Incoming", crate::StyleKind::Paragraph, SOURCE);
        if align {
            document.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.align = Some(Align::Center);
        }
        let blocks = ["first", "second"]
            .into_iter()
            .take(count)
            .map(|label| {
                let mut paragraph = content(label);
                if from_style {
                    paragraph.props.style = Some("Incoming".into());
                } else {
                    paragraph.props.shading = Some(SOURCE);
                }
                Block::Text(paragraph)
            })
            .collect();
        document.insert_fragment(&Pos::body(0, initial.len()), &Fragment { blocks, ..Default::default() }).unwrap();
        let first = document.para_at(&Pos::body(0, 0)).unwrap();
        assert_eq!(first.props.shading, direct);
        assert_eq!(document.styles.resolve_para(&first.props).shading, effective);
        if initial.is_empty() && count == 2 && !align {
            for index in [0, 1] {
                let item = document.para_at(&Pos::body(index, 0)).unwrap();
                assert_eq!(item.props.style.as_deref(), Some("Incoming"));
                assert_eq!(item.props.shading, None);
                assert_eq!(document.styles.resolve_para(&item.props).shading, Some(SOURCE));
            }
        }
    }
}

#[test]
fn table_style_shading_stays_visible_after_single_and_multiple_paragraph_pastes() {
    let surrounding = Rgb(11, 22, 33);
    let incoming = Rgb(24, 48, 72);
    let mut document = doc(&["after grid"]);
    shade_style(&mut document, "Grid", crate::StyleKind::Table, surrounding);
    shade_style(&mut document, "Incoming", crate::StyleKind::Paragraph, incoming);
    let mut table = fixtures_grid(1, 2, ["", ""]);
    table.props.style = Some("Grid".into());
    document.insert_block(StoryRef::Body, &Path::top(0), Block::Grid(table)).unwrap();
    for column in [0, 1] {
        let mut source = content("entry");
        let mut remaining = Vec::new();
        if column == 0 {
            source.props.shading = Some(incoming);
        } else {
            source.props.style = Some("Incoming".into());
            remaining.push(Block::Text(content("next")));
        }
        remaining.insert(0, Block::Text(source));
        let pos = Pos::new(StoryRef::Body, Path(vec![0, 0, column, 0]), 0);
        document.insert_fragment(&pos, &Fragment { blocks: remaining, ..Default::default() }).unwrap();
        let inserted = document.para_at(&pos).unwrap();
        if column == 0 {
            assert_eq!(inserted.props.shading, None);
        }
        let table_style = document.styles.table_style("Grid").unwrap();
        assert_eq!(document.styles.resolve_para_in(&inserted.props, Some(&table_style.text.paragraph)).shading, Some(surrounding));
    }
}

fn first_leaf(doc: &Document) -> Path {
    let mut route = Vec::new();
    let mut remaining = &doc.body;
    while let Some((index, table)) = remaining.iter().enumerate().find_map(|(i, block)| block.as_table().map(|t| (i, t))) {
        route.extend([index as u32, 0, 0]);
        remaining = &table.rows[0].cells[0].blocks;
    }
    route.push(0);
    Path(route)
}

fn document_depth(document: &Document) -> usize {
    document.body.iter().filter_map(|b| b.as_table()).map(table_height).max().unwrap_or(0)
}

#[test]
fn insertion_and_self_paste_bound_table_depth() {
    let body = StoryRef::Body;
    let mut document = doc(&["x", ""]);
    for _ in 0..MAX_TABLE_DEPTH {
        let point = first_leaf(&document);
        document.insert_block(body, &point, Block::Grid(fixtures_grid(1, 1, [""]))).unwrap();
    }
    let deepest = first_leaf(&document);
    assert_eq!((document_depth(&document), deepest.depth()), (MAX_TABLE_DEPTH, MAX_TABLE_DEPTH));

    let before = document.clone();
    assert!(document.insert_block(body, &deepest, Block::Grid(fixtures_grid(1, 1, [""]))).is_err());
    assert_eq!(document, before);
    document.insert_block(body, &deepest, Block::Text(content("leaf"))).unwrap();
    let parent = Path(deepest.0[..deepest.0.len() - 3].into());
    let mut two = fixtures_grid(1, 1, [""]);
    two.rows[0].cells[0].blocks.push(Arc::new(Block::Grid(fixtures_grid(1, 1, [""]))));
    assert!(document.insert_block(body, &parent, Block::Grid(two)).is_err());
    document.insert_block(body, &parent, Block::Grid(fixtures_grid(1, 1, [""]))).unwrap();
    assert_eq!(document_depth(&document), MAX_TABLE_DEPTH);

    let mut document = doc(&["x", ""]);
    document.insert_block(body, &Path::top(1), Block::Grid(fixtures_grid(1, 1, ["a"]))).unwrap();
    for _ in 0..8 {
        let copied = document.copy_range(&document.start_of(body), &document.end_of(body));
        let path = first_leaf(&document);
        let offset = document.para(body, &path).unwrap().len();
        document.insert_fragment(&Pos::new(body, path, offset), &copied).unwrap();
    }
    assert_eq!(document_depth(&document), MAX_TABLE_DEPTH);
    let mut tally = [0, 0];
    for block in &document.body {
        each_para(block, 0, &mut |p| {
            tally[0] += p.text.matches('x').count();
            tally[1] += p.text.matches('a').count();
        });
    }
    assert_eq!(tally, [256, 256]);
}

fn text_box(doc: &mut Document, pos: &Pos, text: &str) -> u32 {
    let story = vec![para_block(content(text))];
    let new = doc.add_part(PartKind::TextBox, story);
    doc.insert_object(pos, box_shape(Some(new)), &CharProps::default()).expect("insert story anchor");
    new
}

fn box_shape(story: Option<u32>) -> InlineObject {
    let float = crate::para::Float::default();
    InlineObject::Shape {
        w: 160.,
        h: 42.,
        kind: crate::para::ShapeKind::TextBox,
        story,
        float,
        stroke_width: 1.,
        stroke: None,
        fill: None,
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
    }
}

fn boxes_in(document: &Document, address: &Path) -> Vec<Option<u32>> {
    document
        .para(StoryRef::Body, address)
        .unwrap()
        .objects
        .iter()
        .filter_map(|object| match object {
            InlineObject::Shape { kind: crate::para::ShapeKind::TextBox, story, .. } => Some(*story),
            _ => None,
        })
        .collect()
}

fn with_objects(objects: impl IntoIterator<Item = InlineObject>) -> Paragraph {
    let mut paragraph = content("");
    for object in objects {
        paragraph.insert_object(paragraph.len(), object, &CharProps::default()).unwrap();
    }
    paragraph
}

fn fixture_part(text: &str) -> Part {
    Part::new(PartKind::TextBox, vec![para_block(content(text))], Default::default())
}

#[test]
fn pasted_text_box_snapshots_are_editable_and_distinct() {
    let mut source = doc(&["home", "target"]);
    let original = text_box(&mut source, &Pos::body(0, 2), "caption");
    let copy = source.copy_range(&Pos::body(0, 0), &Pos::body(0, 7));
    assert_eq!(copy.parts.keys().copied().collect::<Vec<_>>(), [original]);
    let end = source.end_of(StoryRef::part(original));
    source.insert_text(&end, " revised", &CharProps::default()).unwrap();
    source.insert_fragment(&Pos::body(1, 6), &copy).unwrap();
    let first = boxes_in(&source, &Path::top(1));
    let [Some(pasted)] = first.as_slice() else { panic!("{first:?}") };
    assert_ne!(*pasted, original);
    assert_eq!(source.parts[pasted].kind, PartKind::TextBox);
    assert_eq!(source.plain_text(StoryRef::part(*pasted)), "caption");
    assert_eq!(source.plain_text(StoryRef::part(original)), "caption revised");
    let independent = source.start_of(StoryRef::part(*pasted));
    source.insert_text(&independent, "copy ", &CharProps::default()).unwrap();
    assert_eq!(source.plain_text(StoryRef::part(original)), "caption revised");

    source.insert_fragment(&Pos::body(1, 0), &copy).unwrap();
    let repeat = boxes_in(&source, &Path::top(1));
    assert_eq!(repeat.len(), 2);
    assert!(repeat.iter().all(|entry| entry.is_some_and(|id| id != original)));
    assert_ne!(repeat[0], repeat[1]);
    let cross_paragraph = source.copy_range(&Pos::body(0, 0), &Pos::body(1, 1));
    let initial = source.parts.len();
    source.insert_fragment(&Pos::body(1, 0), &cross_paragraph).unwrap();
    assert_eq!(source.parts.len(), initial + 1);
}

#[test]
fn pasted_text_boxes_use_copied_stories_across_documents_and_tables() {
    let mut source = doc(&["origin"]);
    let story_id = text_box(&mut source, &Pos::body(0, 6), "source text");
    let capsule = source.copy_range(&source.start_of(StoryRef::Body), &source.end_of(StoryRef::Body));
    for (fragment, conflict) in [(capsule, true), (source.body_fragment(), false)] {
        let mut target = doc(&["target"]);
        if conflict {
            let id = target.add_part(PartKind::Header, vec![para_block(content("header"))]);
            assert_eq!(id, story_id);
        }
        target.insert_fragment(&Pos::body(0, 6), &fragment).unwrap();
        let attached = boxes_in(&target, &Path::top(0));
        let [Some(id)] = attached.as_slice() else { panic!("{attached:?}") };
        assert_eq!(target.plain_text(StoryRef::part(*id)), "source text");
        if conflict {
            assert_ne!(*id, story_id);
            assert_eq!(target.plain_text(StoryRef::part(story_id)), "header");
        }
    }
    let mut table = doc(&["before", "after"]);
    put_table(&mut table, StoryRef::Body, &[1], 1, 1, &[""]);
    let first = Pos::new(StoryRef::Body, Path(vec![1, 0, 0, 0]), 0);
    let initial = text_box(&mut table, &first, "cell label");
    let chosen = table.copy_range(&table.start_of(StoryRef::Body), &table.end_of(StoryRef::Body));
    assert!(chosen.parts.contains_key(&initial));
    table.insert_fragment(&Pos::body(2, 5), &chosen).unwrap();
    let roots: Vec<_> = table.para_paths(StoryRef::Body).iter().flat_map(|path| boxes_in(&table, path)).flatten().collect();
    assert_eq!(roots.len(), 2);
    assert_ne!(roots[0], roots[1]);
    assert!(roots.iter().all(|&id| table.plain_text(StoryRef::part(id)) == "cell label"));
}

#[test]
fn local_fragment_fallback_accepts_only_existing_box_stories() {
    let mut target = doc(&["start"]);
    let header = target.add_part(PartKind::Header, Vec::new());
    let owned = target.add_part(PartKind::TextBox, vec![para_block(content("fallback"))]);
    let objects = [9001, owned, header].map(|id| box_shape(Some(id)));
    let fragment = Fragment { blocks: vec![Block::Text(with_objects(objects))], ..Default::default() };
    target.insert_fragment(&Pos::body(0, 5), &fragment).unwrap();
    let ids = boxes_in(&target, &Path::top(0));
    let [None, Some(copy), None] = ids.as_slice() else { panic!("{ids:?}") };
    assert_ne!(*copy, owned);
    assert_eq!(target.plain_text(StoryRef::part(*copy)), "fallback");
}

#[test]
fn copied_box_text_uses_anchor_order_and_cycles_get_one_fresh_story() {
    let fragment = Fragment {
        blocks: vec![Block::Text(with_objects([box_shape(Some(24)), box_shape(Some(8))]))],
        parts: [(8, fixture_part("second")), (24, fixture_part("first"))].into(),
        ..Default::default()
    };
    assert_eq!(fragment.plain_text(), "first\nsecond");
    assert_eq!(fragment.clipboard_text(), "first\nsecond");
    let mut document = doc(&["x"]);
    let id = text_box(&mut document, &Pos::body(0, 1), "cyclic");
    let root = document.start_of(StoryRef::part(id));
    document.insert_object(&root, box_shape(Some(id)), &CharProps::default()).unwrap();
    let fragment = document.body_fragment();
    let before = document.parts.len();
    document.insert_fragment(&Pos::body(0, 0), &fragment).unwrap();
    assert_eq!(document.parts.len(), before + 1);
    let new = boxes_in(&document, &Path::top(0))[0].unwrap();
    let inner = document.para_at(&document.start_of(StoryRef::part(new))).unwrap();
    assert!(matches!(inner.objects.as_slice(), [InlineObject::Shape { story: None, .. }]));
}

fn chain_pair(target_first: bool) -> (Document, u32, u32) {
    let mut document = doc(&["head", "tail", "last"]);
    let inlet = Pos::body(0, 4);
    let outlet = Pos::body(1, 4);
    let (a, b) = if target_first {
        let b = text_box(&mut document, &outlet, "");
        (text_box(&mut document, &inlet, "Overflow"), b)
    } else {
        let a = text_box(&mut document, &inlet, "Overflow");
        (a, text_box(&mut document, &outlet, ""))
    };
    document.parts.get_mut(&a).unwrap().body.next = Some(b);
    assert_eq!(document.text_box_chains(), vec![vec![a, b]]);
    (document, a, b)
}

#[test]
fn direct_story_lookup_agrees_with_ordered_routes_under_collisions_and_cycles() {
    let (mut document, a, b) = chain_pair(false);
    let c = text_box(&mut document, &Pos::body(2, 4), "third");
    let route = |doc: &Document, id| doc.text_box_chains().into_iter().find(|chain| chain.contains(&id));
    for (source, target) in [(c, b), (b, a), (c, c), (b, c), (a, c)] {
        document.parts.get_mut(&source).unwrap().body.next = Some(target);
        for id in [a, b, c, u32::MAX] {
            assert_eq!(document.text_box_chain(id), route(&document, id));
        }
    }
}

#[test]
fn looking_up_a_box_beyond_the_chain_limit_returns_no_partial_story() {
    let mut document = Document::new();
    let ids = (0..=crate::parts::MAX_LINKED_BOXES).map(|_| document.add_part(crate::parts::PartKind::TextBox, vec![])).collect::<Vec<_>>();
    for pair in ids.windows(2) {
        document.parts.get_mut(&pair[0]).unwrap().body.next = Some(pair[1]);
    }
    let (&outside, visible) = ids.split_last().unwrap();
    assert!(document.text_box_chain(outside).is_none());
    assert_eq!(document.text_box_chain(*visible.last().unwrap()).unwrap(), visible);
}

fn copy_head(document: &Document) -> Fragment {
    document.copy_range(&Pos::body(0, 0), &Pos::body(1, 0))
}

fn cut_head(document: &mut Document, prune: bool) {
    document.delete_range(&Pos::body(0, 0), &Pos::body(1, 0)).unwrap();
    if prune {
        document.prune_text_boxes();
    }
}

fn expect_flow(document: &Document, sink: u32) -> u32 {
    let chains = document.text_box_chains();
    let [chain] = chains.as_slice() else { panic!("{chains:?}") };
    assert_eq!(chain.len(), 2);
    assert_eq!(chain[1], sink);
    assert_eq!(document.plain_text(StoryRef::part(chain[0])), "Overflow");
    chain[0]
}

fn fixture_picture(media: &str) -> InlineObject {
    InlineObject::Image {
        media: media.into(),
        ole: None,
        w: 24.,
        h: 18.,
        alt: String::new(),
        float: Default::default(),
        crop: [0.; 4],
        fx: Default::default(),
    }
}

#[test]
fn paste_links_depend_on_provenance_and_remaining_anchors() {
    let (original, origin, sink) = chain_pair(false);
    let clipboard = copy_head(&original);
    assert_eq!(clipboard.source, None);
    for (prune, linked, keep_story, expected) in
        [(false, true, true, true), (false, false, true, true), (false, true, false, true), (true, true, true, true), (true, false, true, false)]
    {
        let mut document = original.clone();
        cut_head(&mut document, prune);
        let bare = Fragment::new(clipboard.blocks.clone(), BTreeMap::new(), BTreeMap::new());
        let input = if keep_story { &clipboard } else { &bare };
        if linked {
            document.insert_fragment_linked(&Pos::body(1, 4), input).unwrap();
        } else {
            document.insert_fragment(&Pos::body(1, 4), input).unwrap();
        }
        document.prune_text_boxes();
        if expected {
            let replacement = expect_flow(&document, sink);
            document.insert_fragment_linked(&Pos::body(0, 0), &clipboard).unwrap();
            assert_eq!(document.text_box_chains(), vec![vec![replacement, sink]]);
            assert_eq!(document.parts.values().filter(|p| p.body.next == Some(sink)).count(), 1);
        } else {
            assert!(document.text_box_chains().is_empty());
        }
    }
    for caller_identifies_copy in [false, true] {
        let mut document = original.clone();
        if caller_identifies_copy {
            document.insert_fragment_linked(&Pos::body(2, 4), &clipboard).unwrap();
        } else {
            document.insert_fragment(&Pos::body(2, 4), &clipboard).unwrap();
        }
        document.prune_text_boxes();
        assert_eq!(document.text_box_chains(), vec![vec![origin, sink]]);
        assert_eq!(document.parts.values().filter(|p| p.body.next == Some(sink)).count(), 1);
    }
    let (foreign, foreign_origin, foreign_sink) = chain_pair(false);
    assert_eq!((foreign_origin, foreign_sink), (origin, sink));
    let mut destination = original;
    cut_head(&mut destination, false);
    destination.insert_fragment(&Pos::body(0, 0), &copy_head(&foreign)).unwrap();
    destination.prune_text_boxes();
    assert!(destination.text_box_chains().is_empty());
}

#[test]
fn a_moved_box_cannot_hide_text_images_breaks_or_its_own_anchor() {
    let (mut document, _, sink) = chain_pair(false);
    let clipboard = copy_head(&document);
    cut_head(&mut document, true);
    let mut untouched = document.clone();
    untouched.insert_fragment_linked(&Pos::body(1, 4), &clipboard).unwrap();
    expect_flow(&untouched, sink);

    let contents =
        ["new text".to_string(), crate::para::LINE_BREAK.to_string(), crate::para::PAGE_BREAK.to_string(), crate::para::COLUMN_BREAK.to_string()];
    for value in contents {
        let mut target = document.clone();
        let start = target.start_of(StoryRef::part(sink));
        target.insert_text(&start, &value, &CharProps::default()).unwrap();
        target.insert_fragment_linked(&Pos::body(1, 4), &clipboard).unwrap();
        assert!(target.text_box_chains().is_empty());
        assert_eq!(target.plain_text(start.story), value);
    }
    let mut image = document.clone();
    let target = image.start_of(StoryRef::part(sink));
    image.insert_object(&target, fixture_picture("saved.png"), &CharProps::default()).unwrap();
    image.insert_fragment_linked(&Pos::body(1, 4), &clipboard).unwrap();
    assert!(image.text_box_chains().is_empty());
    assert!(matches!(image.para_at(&target).unwrap().objects.as_slice(), [InlineObject::Image { .. }]));

    document.insert_fragment_linked(&target, &clipboard).unwrap();
    assert!(document.text_box_chains().is_empty());
}

#[test]
fn text_box_link_checks_distinguish_reused_part_ids() {
    let (mut document, inlet, sink) = chain_pair(true);
    let clipboard = copy_head(&document);
    cut_head(&mut document, true);
    let available = document.clone();

    let mut replace_sink = available.clone();
    cut_head(&mut replace_sink, true);
    let stranger = text_box(&mut replace_sink, &Pos::body(0, 4), "");
    assert_eq!(stranger, sink);
    replace_sink.insert_fragment_linked(&Pos::body(0, 0), &clipboard).unwrap();
    assert!(replace_sink.text_box_chains().is_empty());

    let neighbour = text_box(&mut document, &Pos::body(0, 4), "Different anchor");
    assert_eq!(neighbour, inlet);
    document.insert_fragment_linked(&Pos::body(1, 4), &clipboard).unwrap();
    assert_ne!(expect_flow(&document, sink), neighbour);
    let other = copy_head(&document);
    document.insert_fragment_linked(&Pos::body(1, 4), &other).unwrap();
    assert_eq!(document.parts.values().filter(|part| part.body.next.is_some()).count(), 1);

    let mut restored = available;
    restored.insert_fragment_linked(&Pos::body(0, 0), &clipboard).unwrap();
    expect_flow(&restored, sink);
}

#[test]
fn cutting_linked_boxes_preserves_internal_and_external_edges() {
    let (source, head, tail) = chain_pair(false);
    let first = Pos::body(0, 0);
    let middle = Pos::body(1, 0);
    let last = Pos::body(2, 0);
    let pair = source.copy_range(&first, &last);
    for prune in [false, true] {
        let mut document = source.clone();
        document.delete_range(&first, &last).unwrap();
        if prune {
            document.prune_text_boxes();
        }
        document.insert_fragment_linked(&Pos::body(0, 4), &pair).unwrap();
        document.prune_text_boxes();
        let chains = document.text_box_chains();
        let [chain] = chains.as_slice() else { panic!("{chains:?}") };
        assert_eq!(chain.len(), 2);
        assert_eq!(document.plain_text(StoryRef::part(chain[0])), "Overflow");
    }
    let mut duplicate = source.clone();
    duplicate.insert_fragment_linked(&Pos::body(2, 4), &pair).unwrap();
    assert_eq!(duplicate.parts.len(), source.parts.len() + 2);
    assert_eq!(duplicate.text_box_chains(), vec![vec![head, tail]]);

    let sink_only = source.copy_range(&middle, &last);
    for prune in [false, true] {
        for linked in [false, true] {
            let mut document = source.clone();
            document.delete_range(&middle, &last).unwrap();
            if prune {
                document.prune_text_boxes();
            }
            if !linked && prune {
                assert!(document.parts.contains_key(&tail));
                assert_eq!(document.parts[&head].body.next, Some(tail));
            }
            if linked {
                document.insert_fragment_linked(&first, &sink_only).unwrap();
            } else {
                document.insert_fragment(&first, &sink_only).unwrap();
            }
            document.prune_text_boxes();
            let chains = document.text_box_chains();
            let [chain] = chains.as_slice() else { panic!("{chains:?}") };
            assert_eq!((chain[0], chain.len()), (head, 2));
            let edges = document.parts.values().filter(|part| part.body.next.is_some()).count();
            document.insert_fragment_linked(&first, &sink_only).unwrap();
            assert_eq!(document.parts.values().filter(|part| part.body.next.is_some()).count(), edges);
        }
    }
    let mut modified = source;
    modified.delete_range(&middle, &last).unwrap();
    modified.prune_text_boxes();
    let from = modified.start_of(StoryRef::part(head));
    modified.insert_text(&from, "Revised ", &CharProps::default()).unwrap();
    modified.insert_fragment_linked(&first, &sink_only).unwrap();
    assert_eq!(modified.text_box_chains(), vec![vec![head, tail]]);
    assert!(!modified.shown_text_boxes().contains(&tail));
}

fn fan_out(story: Blocks, copies: usize) -> Fragment {
    const PART_ID: u32 = 7;
    Fragment {
        blocks: vec![Block::Text(with_objects((0..copies).map(|_| box_shape(Some(PART_ID)))))],
        parts: [(PART_ID, Part { blocks: story, ..fixture_part("") })].into(),
        ..Default::default()
    }
}

fn box_has_story(blocks: &[Block]) -> Vec<bool> {
    fn text_box_anchor_status(item: &InlineObject) -> Option<bool> {
        let InlineObject::Shape { kind: crate::para::ShapeKind::TextBox, story, .. } = item else { return None };
        Some(story.is_some())
    }
    let mut allocated = Vec::new();
    let mut inspect = |p: &Paragraph| allocated.extend(p.objects.iter().filter_map(text_box_anchor_status));
    for block in blocks {
        each_para(block, 0, &mut inspect);
    }
    allocated
}

fn with_boxed_note(note_shape_count: usize, body_shape_count: usize) -> Document {
    let mut source = doc(&["main"]);
    let reference = source.add_part(PartKind::TextBox, fixture_part("caption").blocks);
    let mut note = with_objects((0..note_shape_count).map(|_| box_shape(Some(reference))));
    note.insert_text(0, "note", &CharProps::default()).unwrap();
    let note = source.add_part(PartKind::Footnote, vec![para_block(note)]);
    let point = source.end_of(StoryRef::Body);
    let cursor = source
        .insert_object(
            &point,
            InlineObject::NoteRef { kind: crate::para::NoteKind::Footnote, id: note, custom: String::new() },
            &CharProps::default(),
        )
        .unwrap();
    let p = source.para_mut(cursor.story, &cursor.path).unwrap();
    for _ in 0..body_shape_count {
        p.insert_object(p.len(), box_shape(Some(reference)), &CharProps::default()).unwrap();
    }
    source
}

fn expect_report(log: &[String], omitted: usize, reason: &str) {
    let [entry] = log else { panic!("{log:?}") };
    let noun = if omitted == 1 { "text box is" } else { "text boxes are" };
    assert!(entry.starts_with(&format!("adopt_text_box: {omitted} {noun} left empty")), "{log:?}");
    assert!(entry.contains(reason), "{log:?}");
}

#[test]
fn pasted_box_counts_charge_handles_for_shared_content_and_byte_size_for_copies() {
    for (count, payload) in [(3, 100_000), (64, 1 << 20)] {
        let shared = para_block(content(&"r".repeat(payload)));
        let fragment = fan_out(vec![Arc::clone(&shared)], count);
        let mut destination = doc(&["x"]);
        let (_, log) = crate::test_log::warnings(|| destination.insert_fragment(&Pos::body(0, 1), &fragment).unwrap());
        assert!(!log.iter().any(|event| event.contains("left empty")));
        let ids: BTreeSet<_> = boxes_in(&destination, &Path::top(0)).into_iter().flatten().collect();
        assert_eq!(ids.len(), count);
        for id in ids {
            let blocks = &destination.parts[&id].blocks;
            assert_eq!(blocks.len(), 1);
            assert!(Arc::ptr_eq(&blocks[0], &shared));
        }
    }

    for payload in ["text", "formatting", "preserved object"] {
        let mut paragraph = match payload {
            "text" => content(&"r".repeat(1 << 20)),
            "formatting" => Paragraph::with_text("small", CharProps { font: Some("f".repeat(1 << 20)), ..Default::default() }),
            _ => with_objects([InlineObject::Opaque { format: "docx".into(), xml: "v".repeat(1 << 20), text: String::new() }]),
        };
        paragraph.insert_object(0, box_shape(Some(999)), &CharProps::default()).unwrap();
        let fragment = fan_out(vec![para_block(paragraph)], 64);
        let mut document = doc(&[""]);
        let (_, log) = crate::test_log::warnings(|| document.insert_fragment(&Pos::body(0, 0), &fragment).unwrap());
        let kept = document.parts.len();
        assert!((1..64).contains(&kept), "{payload}");
        let expected = format!("paste: {} text boxes are left empty", 64 - kept);
        assert_eq!(log.iter().filter(|event| event.starts_with(&expected)).count(), 1, "{payload}");
        assert_eq!(boxes_in(&document, &Path::top(0)).into_iter().flatten().count(), kept);
        let copied: usize = document
            .parts
            .values()
            .flat_map(|piece| &piece.blocks)
            .filter_map(|block| block.as_para())
            .map(|p| match payload {
                "text" => p.text.len(),
                "formatting" => p.runs.iter().filter_map(|run| run.props.font.as_ref()).map(String::len).sum(),
                _ => p.objects.iter().map(|object| if let InlineObject::Opaque { xml, .. } = object { xml.len() } else { 0 }).sum(),
            })
            .sum();
        assert!(copied <= MAX_PASTED_BOX_BYTES);
    }

    let group = |object| InlineObject::Group {
        w: 2.,
        h: 3.,
        ch_w: 2.,
        ch_h: 3.,
        canvas: None,
        float: Default::default(),
        children: vec![crate::para::GroupChild {
            x: 0.,
            y: 0.,
            obj: object,
            #[cfg(feature = "reader-schema")]
            link: None,
        }],
    };
    let opaque = InlineObject::Opaque { format: "docx".into(), xml: "z".repeat(5000), text: String::new() };
    assert!(object_cost(&group(group(opaque))) >= 5000);
    let tree = crate::math::Math { nodes: crate::math::parse_linear(&"α".repeat(5000)), ..Default::default() };
    assert!(object_cost(&InlineObject::Equation { math: tree, linear: String::new(), display: false }) >= 5000);
}

#[test]
fn a_large_anchor_does_not_spend_budget_needed_by_a_later_small_one() {
    let mut large = content(&"r".repeat(100_000));
    large.insert_object(0, box_shape(Some(999)), &CharProps::default()).unwrap();
    let available = [(1, Part { blocks: vec![para_block(large)], ..fixture_part("") }), (2, fixture_part("small anchor"))].into();
    let mut targets = [Block::Text(with_objects([1, 2, 1, 2].map(|id| box_shape(Some(id)))))];
    let mut recorder = BoxBudget { bytes: 50_000, ..BoxBudget::new() };
    let mut destination = Document::new();
    destination.adopt_text_boxes_with(&mut targets, &available, 0, &mut recorder, &mut |doc, blocks| doc.try_add_part(PartKind::TextBox, blocks));
    assert_eq!(box_has_story(&targets), [false, true, false, true]);
    assert_eq!(destination.parts.len(), 2);
    assert_eq!(recorder.skipped, 2);
    assert_eq!(recorder.costs.len(), 2);
}

#[test]
fn box_allocation_failures_report_once_on_all_adoption_paths() {
    let mut fragment = fan_out(fixture_part("small").blocks, 3);
    let mut destination = doc(&["x"]);
    let mut budget = BoxBudget::new();
    let mut calls = 0;
    let (_, quiet) = crate::test_log::warnings(|| {
        destination.adopt_text_boxes_with(&mut fragment.blocks, &fragment.parts, 0, &mut budget, &mut |doc, blocks| {
            calls += 1;
            if calls == 1 { new_text_box(doc, blocks) } else { Err(DocError::Invalid("no free part id".into())) }
        });
    });
    assert!(quiet.is_empty());
    assert_eq!(box_has_story(&fragment.blocks), [true, false, false]);
    assert_eq!(budget.alloc.0.as_ref().map(|(count, _)| *count), Some(2));
    let (_, summary) = crate::test_log::warnings(|| budget.alloc.warn());
    expect_report(&summary, 2, "no free part id");

    fn reject(_: &mut Document, _: Blocks) -> Result<u32> {
        Err(DocError::Invalid("out of space".into()))
    }
    for entry in ["adopt blocks", "paste", "adopt fragment"] {
        let mut dest = doc(&["target"]);
        let source = with_boxed_note(1, 2);
        let (_, summary) = if entry == "adopt blocks" {
            crate::test_log::warnings(|| drop(dest.adopt_blocks_with(source, false, &mut 1, &mut reject)))
        } else {
            let (excerpt, quiet) = crate::test_log::warnings(|| dest.adopt_with_allocator(source, false, &mut reject));
            assert!(quiet.is_empty());
            crate::test_log::warnings(|| {
                if entry == "paste" {
                    dest.insert_fragment_inner(&Pos::body(0, 6), &excerpt, false, &mut reject).unwrap();
                } else {
                    dest.adopt_fragment_with(&excerpt, &mut reject);
                }
            })
        };
        expect_report(&summary, 3, "out of space");
        let (_, quiet) = crate::test_log::warnings(|| dest.adopt_fragment(&Fragment::from_text("independent")));
        assert!(quiet.is_empty());
    }
}

#[test]
fn each_note_and_body_batch_has_its_own_copy_budget() {
    let first = with_boxed_note(MAX_PASTED_BOXES, 1);
    let mut direct = doc(&[""]);
    let result = direct.adopt_blocks(first.clone(), false, &mut 1);
    let mut copy = doc(&[""]);
    let fragment = copy.adopt_with(first, false);
    assert_eq!(box_has_story(&result), [true]);
    assert_eq!(box_has_story(&copy.adopt_fragment(&fragment)), [true]);
}

#[test]
fn deferred_box_reports_belong_to_the_adoption_and_survive_clones() {
    let mut destination = doc(&["destination"]);
    let ((first, second), logged) = crate::test_log::warnings(|| {
        let first = destination.adopt_with_allocator(with_boxed_note(1, 1), false, &mut |_, _| Err(DocError::Invalid("first note".into())));
        let second = destination.adopt_with_allocator(with_boxed_note(2, 1), false, &mut |_, _| Err(DocError::Invalid("second note".into())));
        (first, second)
    });
    assert!(logged.is_empty());
    let (_, summary) = crate::test_log::warnings(|| {
        destination.insert_fragment_inner(&Pos::body(0, 0), &first, false, &mut |_, _| Err(DocError::Invalid("body".into()))).unwrap()
    });
    expect_report(&summary, 2, "first note");
    let (_, summary) =
        crate::test_log::warnings(|| destination.adopt_fragment_with(&second.clone(), &mut |_, _| Err(DocError::Invalid("body".into()))));
    expect_report(&summary, 3, "second note");
    let (_, discarded) = crate::test_log::warnings(|| drop((first, second)));
    assert!(discarded.is_empty());

    let (failed, summary) = crate::test_log::warnings(|| {
        let unstable = destination.adopt_with_allocator(with_boxed_note(1, 0), false, &mut |_, _| Err(DocError::Invalid("abandoned note".into())));
        destination.insert_fragment(&Pos::body(10, 0), &unstable)
    });
    assert!(matches!(failed, Err(DocError::BadPath(_))));
    expect_report(&summary, 1, "abandoned note");
    let (_, quiet) = crate::test_log::warnings(|| destination.insert_fragment(&Pos::body(0, 0), &Fragment::from_text("unrelated ")).unwrap());
    assert!(quiet.is_empty());
    assert!(destination.plain_text(StoryRef::Body).starts_with("unrelated "));
}

#[test]
fn cursor_walk_and_range_delete_cross_table_cells() {
    let (mut document, story) = story_doc(None, &["upper", "lower"]);
    put_table(&mut document, story, &[1], 2, 2, &["", "", "", ""]);
    let paths = document.para_paths(story);
    assert_eq!(paths.len(), 6);
    assert_eq!(paths[1], at(story, &[1, 0, 0, 0], 0).path);

    let upper_right = at(story, &[1, 0, 1, 0], 0);
    assert_eq!(document.insert_text(&upper_right, "!", &CharProps::default()).unwrap().off, 1);
    assert_eq!(document.next_para(story, &upper_right.path), Some(at(story, &[1, 1, 0, 0], 0).paragraph.path));
    assert_eq!(upper_right.path.cell(), Some((Path::top(1), 0, 1)));
    assert!(document.plain_text(story).contains("\t!"));

    document.delete_range(&Pos::body(0, 2), &upper_right).unwrap();
    assert_eq!(leaf(&document, &Pos::body(0, 0)), "up");
    assert!(document.container(story, &paths[1]).is_some());
}

#[test]
fn spike_adds_a_single_ending_break_to_each_piece() {
    for first_piece in ["north", "north\n"] {
        let mut spike = Fragment::default();
        spike.append_piece(Fragment::from_text(first_piece));
        assert_eq!(spike.plain_text(), "north\n");
        spike.append_piece(Fragment::from_text("west\nsouth"));
        assert_eq!(spike.plain_text(), "north\nwest\nsouth\n");
    }
}

#[test]
fn spike_reassigns_duplicate_story_ids_without_copying_plain_text() {
    let mut source = doc(&[""]);
    let key = text_box(&mut source, &Pos::body(0, 0), "unchanged");
    let clip = source.copy_range(&Pos::body(0, 0), &Pos::body(0, OBJ.len_utf8()));
    let body = Arc::clone(&clip.parts[&key].blocks[0]);
    let mut combined = Fragment::default();
    for _ in 0..3 {
        combined.append_piece(clip.clone());
    }
    assert_eq!(combined.parts.len(), 3);
    assert!(combined.parts.values().all(|story| Arc::ptr_eq(&body, &story.blocks[0])));
}

#[test]
fn spike_scopes_box_stories_to_their_source_piece() {
    let mut spike = Fragment::default();
    let mut source_ids = Vec::new();
    for text in ["east", "south"] {
        let mut source = doc(&["*"]);
        source_ids.push(text_box(&mut source, &Pos::body(0, 1), text));
        spike.append_piece(source.copy_range(&Pos::body(0, 0), &Pos::body(0, 1 + OBJ.len_utf8())));
    }
    assert_eq!(source_ids[0], source_ids[1]);

    let mut destination = doc(&[""]);
    destination.insert_fragment(&Pos::body(0, 0), &spike).unwrap();
    let stories: Vec<_> = (0..2).map(|index| boxes_in(&destination, &Path::top(index))[0].unwrap()).collect();
    assert_ne!(stories[0], stories[1]);
    for (id, label) in stories.into_iter().zip(["east", "south"]) {
        assert_eq!(destination.plain_text(StoryRef::part(id)), label);
    }
}

#[test]
fn spike_preserves_distinct_images_with_the_same_source_key() {
    let mut spike = Fragment::default();
    for byte in [17, 23] {
        spike.append_piece(image_piece("asset.png", byte));
    }

    let mut destination = doc(&[""]);
    destination.insert_fragment(&Pos::body(0, 0), &spike).unwrap();
    assert_eq!(destination.media.len(), 2);
    for index in 0..2 {
        let paragraph = destination.para(StoryRef::Body, &Path::top(index)).unwrap();
        let key = image_key(&paragraph.objects[0]);
        assert_eq!(destination.media[key].as_slice(), &[if index == 0 { 17 } else { 23 }]);
    }
}

#[test]
fn invalid_positions_fail_and_clamp_returns_a_valid_end_offset() {
    let mut document = doc(&["λ"]);
    for invalid in [Pos::body(0, 1), Pos::body(3, 0)] {
        assert!(document.insert_text(&invalid, "/", &CharProps::default()).is_err());
    }
    let oversized = Pos::body(0, 42);
    assert!(document.split_paragraph(&oversized).is_err());
    assert_eq!(document.clamp(&Pos::body(4, oversized.off)), Pos::body(0, "λ".len()));

    let external = at(StoryRef::part(7), &[0], 0);
    assert!(document.delete_range(&external, &Pos::body(0, 0)).is_err());
}

fn story_doc(kind: Option<PartKind>, lines: &[&str]) -> (Document, StoryRef) {
    if let Some(kind) = kind {
        let mut document = doc(&["body"]);
        let blocks = lines.iter().map(|text| para_block(content(text))).collect();
        let id = document.add_part(kind, blocks);
        (document, StoryRef::part(id))
    } else {
        (doc(lines), StoryRef::Body)
    }
}

fn editable_stories() -> impl Iterator<Item = Option<PartKind>> {
    // Exercise both the body path and every kind of independently stored
    // story. Each uses its own block and object offsets.

    std::iter::once(None)
        .chain([PartKind::Header, PartKind::Footer, PartKind::Footnote, PartKind::Endnote, PartKind::Comment, PartKind::TextBox].map(Some))
}

fn at(story: StoryRef, path: &[u32], off: usize) -> Pos {
    Pos::new(story, Path(path.into()), off)
}

fn put_table(document: &mut Document, story: StoryRef, address: &[u32], rows: usize, columns: usize, labels: &[&str]) {
    let table = fixtures_grid(rows, columns, labels.iter().copied());
    document.insert_block(story, &Path(address.into()), Block::Grid(table)).unwrap();
}

fn shape(document: &Document, story: StoryRef) -> Vec<&str> {
    let blocks = document.story(story).expect("fixture story");
    let mut outline = Vec::with_capacity(blocks.len());
    for block in blocks {
        outline.push(match block.as_ref() {
            Block::Text(text) => text.text.as_str(),
            Block::Grid(_) => "[table]",
        });
    }
    outline
}

fn leaf<'a>(document: &'a Document, point: &Pos) -> &'a str {
    &document.para_at(point).expect("table fixture paragraph").text
}

#[test]
fn inclusive_paragraph_search_stops_inside_the_selected_nested_table_cells() {
    let (mut doc, story) = story_doc(None, &["opening", "after"]);
    put_table(&mut doc, story, &[1], 2, 3, &["a", "b", "c", "d", "e", "f"]);
    let start = at(story, &[1, 0, 2, 0], 0);
    let end = at(story, &[1, 1, 1, 0], 1);
    let mut visited = Vec::new();
    let first = doc.find_paragraph_between(&end, &start, |path, paragraph| {
        visited.push(path.to_vec());
        (paragraph.text == "d").then_some(paragraph.text.as_str())
    });
    assert_eq!(first, Some("d"));
    assert_eq!(visited, [vec![1, 0, 2, 0], vec![1, 1, 0, 0]]);
    assert_eq!(doc.paths_between(&start, &end), [start.path.clone(), Path(vec![1, 1, 0, 0]), end.path.clone()]);
}

#[test]
fn deletion_respects_complete_table_boundaries_across_stories() {
    for kind in editable_stories() {
        for (row, col) in [(0, 1), (1, 0)] {
            let (mut document, story) = story_doc(kind, &["front", "back"]);
            put_table(&mut document, story, &[1], 2, 2, &["a", "b", "c", "d"]);
            document.delete_range(&at(story, &[0], 0), &at(story, &[1, row, col, 0], 1)).unwrap();
            assert_eq!(shape(&document, story), ["", "[table]", "back"]);
            assert_eq!(leaf(&document, &at(story, &[1, 1, 1, 0], 0)), "d");
        }

        let (mut document, story) = story_doc(kind, &["one", "between", "three"]);
        put_table(&mut document, story, &[2], 2, 2, &["e", "f", "g", "h"]);
        put_table(&mut document, story, &[1], 2, 2, &["a", "b", "c", "d"]);
        let point = document.delete_range(&at(story, &[1, 0, 0, 0], 0), &at(story, &[3, 0, 1, 0], 1)).unwrap();
        assert_eq!(shape(&document, story), ["one", "", "[table]", "three"]);
        for (row, col, wanted) in [(0, 0, ""), (0, 1, ""), (1, 0, "g")] {
            assert_eq!(leaf(&document, &at(story, &[2, row, col, 0], 0)), wanted);
        }
        assert!(document.para_at(&point).is_some());

        let (mut document, story) = story_doc(kind, &["front", "back"]);
        put_table(&mut document, story, &[1], 1, 1, &["p"]);
        put_table(&mut document, story, &[1, 0, 0, 1], 1, 1, &["n"]);
        document.insert_block(story, &Path(vec![1, 0, 0, 2]), Block::Text(content("q"))).unwrap();
        let caret = at(story, &[1, 0, 0, 0], 1);
        assert_eq!(document.delete_range(&caret, &at(story, &[1, 0, 0, 1, 0, 0, 0], 1)).unwrap(), caret);
        assert_eq!(shape(&document, story), ["front", "[table]", "back"]);
        assert_eq!(document.container(story, &caret.path).unwrap().len(), 1);
        assert_eq!(leaf(&document, &caret), "pq");

        for keep_terminal in [true, false] {
            let (mut document, story) = story_doc(kind, &[""]);
            put_table(&mut document, story, &[0], 1, 2, &["a", "b"]);
            put_table(&mut document, story, &[1], 2, 1, &["c", "d"]);
            if !keep_terminal {
                document.story_mut(story).unwrap().pop();
            }
            let pos = document.delete_range(&at(story, &[0, 0, 0, 0], 0), &at(story, &[1, 1, 0, 0], 1)).unwrap();
            assert_eq!(shape(&document, story), [""]);
            assert_eq!(pos, at(story, &[0], 0));
        }
    }
}

#[test]
fn partial_nested_table_survives_an_outer_cell_boundary() {
    let (mut document, story) = story_doc(Some(PartKind::Header), &["outside"]);
    put_table(&mut document, story, &[0], 1, 1, &["inside"]);
    put_table(&mut document, story, &[0, 0, 0, 1], 1, 2, &["left", "right"]);
    let start = at(story, &[0, 0, 0, 0], 6);
    let end = at(story, &[0, 0, 0, 1, 0, 0, 0], 4);
    assert_eq!(document.delete_range(&end, &start).unwrap(), start);
    assert_eq!(shape(&document, story), ["[table]", "outside"]);
    assert_eq!(leaf(&document, &end), "");
    assert_eq!(leaf(&document, &at(story, &[0, 0, 0, 1, 0, 1, 0], 0)), "right");
}

#[test]
fn deepest_control_lookup_uses_ancestor_and_current_cell_boundaries() {
    let (mut doc, story) = story_doc(Some(crate::PartKind::TextBox), &["before", "after"]);
    put_table(&mut doc, story, &[1], 1, 2, &["left", "right"]);
    put_table(&mut doc, story, &[1, 0, 0, 1], 1, 1, &["nested"]);
    let root = &[0][..];
    let sibling = &[2][..];
    let left = &[1, 0, 0, 0][..];
    let right = &[1, 0, 1, 0][..];
    let nested = &[1, 0, 0, 1, 0, 0, 0][..];
    for (start, end, name) in [(root, sibling, "outer"), (left, left, "cell"), (nested, nested, "nested")] {
        let end = at(story, end, 2);
        doc.insert_object(&end, InlineObject::ControlEnd, &CharProps::default()).unwrap();
        let control = Box::new(crate::ContentControl { title: name.into(), ..Default::default() });
        doc.insert_object(&at(story, start, 0), InlineObject::ControlStart { control }, &CharProps::default()).unwrap();
    }
    let marker = OBJ.len_utf8();
    for (path, offset, expected) in [
        (root, 0, None),
        (root, marker, Some("outer")),
        (left, 0, Some("outer")),
        (left, marker + 2, Some("cell")),
        (left, marker + 3, Some("outer")),
        (right, 0, Some("outer")),
        (nested, marker + 1, Some("nested")),
        (sibling, 2, Some("outer")),
        (sibling, 3, None),
    ] {
        let point = at(story, path, offset);
        let control = doc.control_at(&point);
        assert_eq!(control.as_ref().map(|range| range.control.title.as_str()), expected);
        let full = doc.control_ranges(story).into_iter().filter(|range| range.contains(&point)).max_by_key(|range| range.start.clone());
        assert_eq!(control, full);
    }
    assert_eq!(doc.fillable_controls(), 3);
}

#[test]
fn deleting_whole_tables_keeps_control_markers_of_partial_neighbours() {
    for kind in editable_stories() {
        let (mut document, story) = story_doc(kind, &["before", "after"]);
        put_table(&mut document, story, &[1], 1, 1, &["i"]);
        for (path, from, to) in [(&[0][..], 1, 4), (&[1, 0, 0, 0][..], 0, 1)] {
            document.insert_object(&at(story, path, to), InlineObject::ControlEnd, &CharProps::default()).unwrap();
            document.insert_object(&at(story, path, from), InlineObject::ControlStart { control: Box::default() }, &CharProps::default()).unwrap();
        }
        assert_eq!(document.control_ranges(story).len(), 2);
        let cell = at(story, &[1, 0, 0, 0], 0);
        let cell_end = Pos { off: leaf(&document, &cell).len(), ..cell };
        document.delete_range(&at(story, &[0], 1 + OBJ.len_utf8() + 1), &cell_end).unwrap();
        assert_eq!(shape(&document, story), [format!("b{OBJ}e{OBJ}after")]);
        let result = document.control_ranges(story);
        assert_eq!(result.len(), 1);
        assert_eq!((result[0].start.path.clone(), result[0].end.path.clone()), (Path::top(0), Path::top(0)));
        assert_eq!(document.para_at(&at(story, &[0], 0)).unwrap().objects.len(), 2);
    }
}

#[test]
fn truncated_paragraph_walk_does_not_qualify_a_large_table_for_removal() {
    const { assert!(MAX_TABLE_DEPTH > crate::PARA_WALK_DEPTH) };
    let mut table = fixtures_grid(1, 1, ["hidden deep text"]);
    for _ in 1..MAX_TABLE_DEPTH {
        let mut outside = fixtures_grid(1, 1, ["shown at this level"]);
        outside.rows[0].cells[0].blocks.insert(0, Arc::new(Block::Grid(table)));
        table = outside;
    }
    let mut document = doc(&["front", "tail"]);
    document.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();
    let reachable = document.para_paths(StoryRef::Body).into_iter().find(|path| path.0.first() == Some(&1)).unwrap();
    document.delete_range(&Pos::new(StoryRef::Body, reachable, 0), &Pos::body(2, 0)).unwrap();
    assert!(document.body.get(1).is_some_and(|b| b.as_table().is_some()));
}

#[test]
fn pasting_at_an_invalid_utf8_boundary_does_not_adopt_assets() {
    let mut doc = doc(&["é"]);
    let before = doc.clone();
    let mut fragment = Fragment::from_text("x");
    fragment.media.insert("pasted.png".into(), Arc::new(vec![1, 2, 3]));
    assert!(matches!(doc.insert_fragment(&Pos::body(0, 1), &fragment), Err(DocError::BadOffset(1))));
    assert_eq!(doc.body, before.body);
    assert_eq!(doc.media, before.media);
    assert_eq!(doc.parts, before.parts);
}

#[test]
fn adopting_numbering_uses_free_ids_after_maximum_ids() {
    let mut source = doc(&["item"]);
    let list = Arc::make_mut(&mut source.numbering).add_list(crate::numbering::ListKind::Bullet);
    source.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.numbering = Some(crate::props::NumRef::new(list, 0));
    let mut destination = doc(&["existing"]);
    let numbering = Arc::make_mut(&mut destination.numbering);
    numbering.abstracts.push(crate::numbering::AbstractNum { id: u32::MAX, ..Default::default() });
    numbering.nums.push(crate::numbering::Num { id: u32::MAX, abstract_id: u32::MAX, ..Default::default() });
    let adopted = destination.adopt(source);
    let list = adopted.blocks[0].as_para().unwrap().props.numbering.unwrap().num();
    assert_ne!(list, u32::MAX);
    assert!(destination.numbering.shows_label(list, 0));
    assert_eq!(destination.numbering.nums.iter().filter(|num| num.id == u32::MAX).count(), 1);
}

fn adopted_para(fragment: &Fragment) -> &Paragraph {
    fragment.blocks[0].as_para().expect("imported source paragraph")
}

fn add_story(document: &mut Document, kind: PartKind, text: &str) -> u32 {
    document.add_part(kind, vec![para_block(content(text))])
}

fn add_list(document: &mut Document, kind: crate::numbering::ListKind) -> crate::props::NumRef {
    crate::props::NumRef::new(Arc::make_mut(&mut document.numbering).add_list(kind), 0)
}

fn revision(kind: crate::RevisionKind, author: &str) -> crate::Revision {
    crate::Revision { kind, author: author.into(), ..Default::default() }
}

fn note_ref(id: u32) -> InlineObject {
    InlineObject::NoteRef { kind: NoteKind::Footnote, id, custom: String::new() }
}

#[test]
fn document_adoption_keeps_attachments_and_revisions_in_their_own_namespaces() {
    use crate::numbering::ListKind;
    use crate::{Comment, RevisionKind};
    let mut destination = doc(&["previous"]);
    let existing_note = add_story(&mut destination, PartKind::Footnote, "previous note");
    destination.comments.insert(0, Comment { part: existing_note, ..Default::default() });
    destination.revisions.push(revision(RevisionKind::Insert, "editor"));
    let existing_list = add_list(&mut destination, ListKind::Bullet);

    let mut source = doc(&["import"]);
    let source_note = add_story(&mut source, PartKind::Footnote, "source note");
    let source_comment = add_story(&mut source, PartKind::Comment, "source comment");
    source.comments.insert(0, Comment { part: source_comment, author: "reviewer".into(), durable_id: Some("DEADBEEF".into()), ..Default::default() });
    let source_list = add_list(&mut source, ListKind::Bullet);
    assert_eq!(existing_list, source_list);
    Arc::make_mut(&mut source.styles).upsert(crate::styles::Style {
        id: "Checklist".into(),
        para: crate::props::ParaProps { numbering: Some(source_list), ..Default::default() },
        ..Default::default()
    });
    source.revisions.push(revision(RevisionKind::Delete, "reviewer"));

    let properties = CharProps { del: Some(0), ins: Some(7), ..Default::default() };
    for object in [InlineObject::CommentStart { id: 0 }, note_ref(source_note)] {
        source.insert_object(&Pos::body(0, 0), object, &properties).unwrap();
    }
    let origin = source.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    origin.props.numbering = Some(source_list);
    for run in &mut origin.runs {
        run.props = properties.clone();
    }

    let fragment = destination.adopt(source);
    let paragraph = adopted_para(&fragment);
    let list = paragraph.props.numbering.unwrap();
    assert_ne!(list, existing_list);
    assert!(destination.numbering.num(list.num()).is_some());
    assert_eq!(destination.styles.get("Checklist").unwrap().para.numbering, Some(list));
    assert!(paragraph.runs.iter().all(|run| run.props.ins.is_none()));
    let deletion = paragraph.runs.iter().find_map(|run| run.props.del).unwrap();
    assert_eq!(destination.revisions[deletion as usize].kind, RevisionKind::Delete);

    let [InlineObject::NoteRef { id: note, .. }, InlineObject::CommentStart { id: comment }] = paragraph.objects.as_slice() else {
        panic!("adopted objects out of order")
    };
    assert_ne!(*note, existing_note);
    assert_ne!(*comment, 0);
    let comment = &destination.comments[comment];
    assert_eq!(comment.author, "reviewer");
    assert_eq!(comment.durable_id, None);
    for (id, text) in [(existing_note, "previous note"), (*note, "source note"), (comment.part, "source comment")] {
        assert_eq!(destination.plain_text(StoryRef::part(id)), text);
    }
}

#[test]
fn sparse_character_styles_keep_the_paragraphs_effective_size() {
    use crate::styles::{Style, StyleKind, StyleSheet};
    let mut source = doc(&["import"]);
    let mut stylesheet = StyleSheet::empty();
    stylesheet.default_chr.size = Some(8.0);
    stylesheet.upsert(Style { id: "Lede".into(), chr: CharProps { size: Some(21.0), ..Default::default() }, ..Default::default() });
    stylesheet.upsert(Style { id: "Token".into(), kind: StyleKind::Character, ..Default::default() });
    source.styles = Arc::new(stylesheet);
    let paragraph = source.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    paragraph.props.style = Some("Lede".into());
    paragraph.runs[0].props.style = Some("Token".into());

    let mut destination = doc(&["prior"]);
    let adopted = destination.adopt_with(source, true);
    let paragraph = adopted_para(&adopted);
    assert_eq!(destination.styles.resolve_char(paragraph.props.style.as_deref(), &paragraph.runs[0].props).size, 21.0);
}

#[test]
fn numbering_levels_and_overrides_point_to_the_same_imported_heading() {
    let mut source = doc(&["heading"]);
    let mut destination = doc(&["previous"]);
    for document in [&mut source, &mut destination] {
        Arc::make_mut(&mut document.styles).upsert(Style { id: "Heading1".into(), name: "Heading".into(), ..Default::default() });
    }
    let list = add_list(&mut source, crate::numbering::ListKind::Numbered);
    let catalog = Arc::make_mut(&mut source.numbering);
    let index = catalog.nums.iter().position(|number| number.id == list.num()).unwrap();
    let definition = catalog.abstracts.iter_mut().find(|definition| definition.id == catalog.nums[index].abstract_id).unwrap();
    definition.levels[0].style = Some("Heading1".into());
    catalog.nums[index].level_overrides.push((1, definition.levels[0].clone()));
    source.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.numbering = Some(list);

    let adopted = destination.adopt_with(source, true);
    let number = destination.numbering.num(adopted_para(&adopted).props.numbering.unwrap().num()).unwrap();
    let definition = destination.numbering.abstracts.iter().find(|item| item.id == number.abstract_id).unwrap();
    let heading = definition.levels[0].style.as_deref().unwrap();
    assert_ne!(heading, "Heading1");
    assert!(destination.styles.get(heading).is_some());
    assert_eq!(number.level_overrides[0].1.style.as_deref(), Some(heading));
}

#[test]
fn section_paragraph_and_run_rejections_keep_their_remapped_revision_and_formats() {
    use crate::numbering::ListKind;
    use crate::props::{ParaProps, PropChange};
    use crate::{RevisionKind, SectionProps};
    for keep in [false, true] {
        let mut source = doc(&["quote"]);
        let mut destination = doc(&["prior"]);
        destination.revisions.push(revision(RevisionKind::Insert, "origin"));
        source.revisions.push(revision(RevisionKind::Format, "reviewer"));
        let existing = add_list(&mut destination, ListKind::Bullet);
        let list = add_list(&mut source, ListKind::Bullet);
        assert_eq!(list, existing);

        let paragraph = source.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        let paragraph_baseline = ParaProps { numbering: Some(list), style: Some("Quote".into()), ..Default::default() };
        let run_baseline = CharProps { style: Some("Strong".into()), ..Default::default() };
        paragraph.props = paragraph_baseline.clone();
        paragraph.props.fmt_change = PropChange::boxed(0, paragraph_baseline);
        paragraph.runs[0].props = run_baseline.clone();
        paragraph.runs[0].props.fmt_change = PropChange::boxed(0, run_baseline);
        paragraph.section = Some(Box::new(SectionProps { fmt_change: PropChange::boxed(0, SectionProps::default()), ..Default::default() }));

        let adopted = destination.adopt_with(source, keep);
        let paragraph = adopted_para(&adopted);
        let paragraph_change = paragraph.props.fmt_change.as_ref().unwrap();
        let run = &paragraph.runs[0].props;
        let run_change = run.fmt_change.as_ref().unwrap();
        let section_change = paragraph.section.as_ref().unwrap().fmt_change.as_ref().unwrap();
        assert_eq!(paragraph_change.edit.previous.style, paragraph.props.style);
        assert_eq!(paragraph_change.edit.previous.numbering, paragraph.props.numbering);
        assert_ne!(paragraph.props.numbering, Some(existing));
        assert_eq!(run_change.edit.previous.style, run.style);
        for rev in [paragraph_change.edit.revision, run_change.edit.revision, section_change.edit.revision] {
            assert_eq!(rev, 1);
            assert_eq!(destination.revisions[rev as usize].kind, RevisionKind::Format);
        }
    }
}

#[test]
fn import_does_not_promote_named_styles_to_destination_defaults() {
    for keep in [true, false] {
        let mut source = doc(&["quoted"]);
        let mut destination = doc(&["local"]);
        for id in ["ImportedDefault", "Strong"] {
            Arc::make_mut(&mut source.styles).upsert(Style { id: id.into(), default: true, kind: StyleKind::Character, ..Default::default() });
        }
        destination.adopt_with(source, keep);
        assert!(destination.styles.styles.iter().all(|style| !style.default));
    }
}

#[test]
fn permission_ranges_remap_open_starts_and_preserve_closed_pairs() {
    fn permission_start(id: u32) -> InlineObject {
        InlineObject::PermStart { id, editor: "owner".into(), group: String::new() }
    }

    let mut destination = doc(&[""]);
    let mut source = doc(&[""]);
    for (document, ranges) in [
        (&mut source, vec![permission_start(1), InlineObject::PermEnd { id: 0 }, permission_start(0)]),
        (&mut destination, vec![InlineObject::PermEnd { id: 0 }, permission_start(0)]),
    ] {
        for object in ranges {
            document.insert_object(&Pos::body(0, 0), object, &CharProps::default()).unwrap();
        }
    }
    let adopted = destination.adopt(source);
    let [InlineObject::PermStart { id: start, .. }, InlineObject::PermEnd { id: end }, InlineObject::PermStart { id: open, .. }] =
        adopted_para(&adopted).objects.as_slice()
    else {
        panic!("permission controls out of order")
    };
    assert_eq!(start, end);
    assert_ne!(start, open);
    assert!(![start, open].contains(&&0));
}

#[test]
fn importing_a_note_copies_its_text_box_instead_of_reusing_a_local_id() {
    let mut source = doc(&["import"]);
    let mut destination = doc(&["local"]);
    add_story(&mut destination, PartKind::Footnote, "local note");
    let local_box = text_box(&mut destination, &Pos::body(0, 0), "local box");
    let source_note = add_story(&mut source, PartKind::Footnote, "source note");
    let source_box = text_box(&mut source, &at(StoryRef::part(source_note), &[0], 0), "imported box");
    assert_eq!(local_box, source_box);
    source.insert_object(&Pos::body(0, 0), note_ref(source_note), &CharProps::default()).unwrap();

    let adopted = destination.adopt(source);
    let InlineObject::NoteRef { id, .. } = adopted_para(&adopted).objects[0] else { panic!("missing imported note") };
    let imported_note = destination.para(StoryRef::part(id), &Path::top(0)).unwrap();
    let imported_box = imported_note.objects[0].text_box().unwrap();
    assert_ne!(imported_box, local_box);
    assert_eq!(destination.parts[&imported_box].kind, PartKind::TextBox);
    assert_eq!(destination.plain_text(StoryRef::part(imported_box)), "imported box");
}

#[test]
fn a_styles_format_change_uses_the_imported_author_and_rejects_unknown_revisions() {
    use crate::RevisionKind;
    use crate::props::{ParaProps, PropChange};
    const STYLE: &str = "DraftCallout";

    for (keep, valid) in [(true, true), (false, true), (false, false)] {
        let mut source = doc(&["callout"]);
        let mut destination = doc(&["local"]);
        destination.revisions.push(revision(RevisionKind::Format, "Don"));
        if valid {
            source.revisions.push(revision(RevisionKind::Format, "Sam"));
        }
        let mut style = Style { id: STYLE.into(), ..Default::default() };
        style.chr.fmt_change = PropChange::boxed(0, CharProps { bold: Some(true), ..Default::default() });
        style.para.fmt_change = PropChange::boxed(if valid { 0 } else { 41 }, ParaProps { space_after: Some(13.0), ..Default::default() });
        Arc::make_mut(&mut source.styles).upsert(style);

        destination.adopt_with(source, keep);
        let style = destination.styles.get(STYLE).unwrap();
        let character_revision = style.chr.fmt_change.as_ref().map(|change| change.edit.revision);
        let paragraph_revision = style.para.fmt_change.as_ref().map(|change| change.edit.revision);
        let expected = valid.then_some(1);
        assert_eq!([character_revision, paragraph_revision], [expected; 2]);
        if valid {
            assert_eq!(destination.revisions[expected.unwrap() as usize].author, "Sam");
        }
    }
}

#[test]
fn an_imported_styles_rejection_properties_include_its_document_defaults() {
    use crate::RevisionKind;
    use crate::props::{ParaProps, PropChange, Underline};

    let mut destination = doc(&["local"]);
    destination.revisions.push(revision(RevisionKind::Format, "Don"));
    let mut source = doc(&["caption"]);
    source.revisions.push(revision(RevisionKind::Format, "Sam"));
    let stylesheet = Arc::make_mut(&mut source.styles);
    stylesheet.default_chr.font = Some("Caption Serif".into());
    stylesheet.default_chr.size = Some(16.0);
    stylesheet.default_para.space_after = Some(9.0);
    let mut style = Style { id: "ImportedCaption".into(), ..Default::default() };
    style.chr.bold = Some(true);
    style.para.align = Some(Align::Right);
    style.chr.fmt_change = PropChange::boxed(0, CharProps { italic: Some(true), ..Default::default() });
    style.para.fmt_change = PropChange::boxed(0, ParaProps { align: Some(Align::Left), ..Default::default() });
    style.chr_change = PropChange::boxed(0, CharProps { underline: Some(Underline::Single), ..Default::default() });
    style.para_change = PropChange::boxed(0, ParaProps { align: Some(Align::Center), ..Default::default() });
    stylesheet.upsert(style);

    destination.adopt_with(source, true);
    let added = destination.styles.get("ImportedCaption").unwrap();
    let old_character = &added.chr.fmt_change.as_ref().unwrap().edit.previous;
    let previous_character = &added.chr_change.as_ref().unwrap().edit.previous;
    for baseline in [old_character, previous_character] {
        assert_eq!(baseline.font.as_deref(), Some("Caption Serif"));
        assert_eq!(baseline.size, Some(16.0));
    }
    assert_eq!(old_character.italic, Some(true));
    assert_eq!(previous_character.underline, Some(Underline::Single));

    for (baseline, alignment) in
        [(&added.para.fmt_change.as_ref().unwrap().edit.previous, Align::Left), (&added.para_change.as_ref().unwrap().edit.previous, Align::Center)]
    {
        assert_eq!(baseline.space_after, Some(9.0));
        assert_eq!(baseline.align, Some(alignment));
    }
}

fn image_block(key: &str) -> Block {
    Block::Text(with_objects([fixture_picture(key)]))
}

fn image_piece(key: &str, byte: u8) -> Fragment {
    Fragment::new(vec![image_block(key)], BTreeMap::new(), BTreeMap::from([(key.into(), Arc::new(vec![byte]))]))
}

fn image_key(object: &InlineObject) -> &str {
    let InlineObject::Image { media, .. } = object else { panic!("expected picture") };
    media
}

#[test]
fn media_discovery_reaches_inside_graphics_and_groups() {
    use crate::graphic::{Graphic, GraphicItem, GraphicKind};
    let drawing = Graphic {
        kind: GraphicKind::Diagram,
        items: vec![GraphicItem::Image { rect: [1., 1., 20., 30.], media: "diagram.svg".into() }],
        ..Default::default()
    };
    let group = InlineObject::Group {
        children: vec![crate::para::GroupChild {
            x: 0.,
            y: 0.,
            obj: fixture_picture("group.jpeg"),
            #[cfg(feature = "reader-schema")]
            link: None,
        }],
        w: 30.,
        h: 30.,
        float: Default::default(),
        ch_w: 30.,
        ch_h: 30.,
        canvas: None,
    };
    let drawing = InlineObject::Graphic { w: 50., h: 30., float: Default::default(), alt: String::new(), graphic: Arc::new(drawing) };
    let paragraph = Block::Text(with_objects([group, drawing]));
    let mut document = doc(&["local"]);
    for (key, bytes) in [("diagram.svg", [11]), ("group.jpeg", [8]), ("unused.png", [3])] {
        document.media.insert(key.into(), Arc::new(bytes.to_vec()));
    }
    let selected = document.media_of_blocks(&[paragraph]);
    assert_eq!(selected.keys().map(String::as_str).collect::<Vec<_>>(), ["diagram.svg", "group.jpeg"]);
    assert!(Arc::ptr_eq(&selected["diagram.svg"], &document.media["diagram.svg"]));
}

#[test]
fn pasting_an_image_with_a_colliding_key_preserves_both_images() {
    let mut document = doc(&["local"]);
    document.media.insert("photo.png".into(), Arc::new(vec![4]));
    document.insert_fragment(&Pos::body(0, 0), &image_piece("photo.png", 9)).unwrap();

    let paragraph = document.body[0].as_para().unwrap();
    let key = image_key(&paragraph.objects[0]);
    assert_ne!(key, "photo.png");
    assert_eq!(document.media.len(), 2);
    assert_eq!(document.media["photo.png"].as_slice(), &[4]);
    assert_eq!(document.media[key].as_slice(), &[9]);
}

#[test]
fn importing_an_image_in_a_text_box_remaps_only_the_colliding_key() {
    let mut destination = doc(&["local"]);
    destination.media.insert("photo.png".into(), Arc::new(vec![2]));
    let mut fragment = image_piece("admitted.png", 57);
    let box_id = 13;
    fragment.parts.insert(box_id, Part::new(PartKind::TextBox, vec![Arc::new(image_block("photo.png"))], Default::default()));
    let Block::Text(paragraph) = &mut fragment.blocks[0] else { panic!("expected image paragraph") };
    paragraph.insert_object(paragraph.len(), box_shape(Some(box_id)), &CharProps::default()).unwrap();
    fragment.media.insert("photo.png".into(), Arc::new(vec![35]));

    let imported = destination.adopt_fragment(&fragment);
    let objects = &imported[0].as_para().unwrap().objects;
    assert_eq!(image_key(&objects[0]), "admitted.png");
    let box_story = objects[1].text_box().unwrap();
    let image = &destination.parts[&box_story].blocks[0].as_para().unwrap().objects[0];
    let new_key = image_key(image);
    assert_ne!(new_key, "photo.png");
    assert_ne!(new_key, "admitted.png");
    assert_eq!(destination.media.len(), 3);
    for (key, byte) in [("admitted.png", 57), ("photo.png", 2), (new_key, 35)] {
        assert_eq!(destination.media[key].as_slice(), &[byte]);
    }
}

#[test]
fn split_carries_drop_cap_properties_through_only_a_leading_boundary() {
    for offset in [0, 4, "One more.".len()] {
        let mut document = doc(&["One more."]);
        let caps = ParaProps {
            drop_cap: Some(2),
            drop_cap_margin: Some(true),
            drop_cap_distance: Some(3.5),
            drop_cap_font: Some("Bookface".into()),
            ..Default::default()
        };
        document.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props = caps;
        document.split_paragraph(&Pos::body(0, offset)).unwrap();

        for (index, expect_cap) in [true, offset == 0].into_iter().enumerate() {
            let actual = &document.body[index].as_para().unwrap().props;
            assert_eq!(actual.drop_cap, expect_cap.then_some(2));
            assert_eq!(actual.drop_cap_margin, expect_cap.then_some(true));
            assert_eq!(actual.drop_cap_distance, expect_cap.then_some(3.5));
            assert_eq!(actual.drop_cap_font.as_deref(), expect_cap.then_some("Bookface"));
        }
    }
}

fn numbered_block(number: u32) -> Arc<Block> {
    let mut paragraph = content("entry");
    paragraph.props.numbering = Some(crate::props::NumRef::new(number, 0));
    para_block(paragraph)
}

fn list_id(block: &Block) -> u32 {
    block.as_para().unwrap().props.numbering.unwrap().num()
}

#[test]
fn list_import_resolves_equivalent_new_and_unknown_references_including_cells() {
    use crate::numbering::{ListKind, Numbering};
    let mut destination = doc(&["local"]);
    let equivalent = add_list(&mut destination, ListKind::Numbered).num();
    let mut catalog = Numbering::default();
    let bullet = catalog.add_list(ListKind::Bullet);
    let number = catalog.add_list(ListKind::Numbered);
    assert_ne!(equivalent, number);

    let mut table = Table::new(1, 1, 60.);
    table.rows[0].cells[0].blocks = vec![numbered_block(number)];
    let mut blocks = vec![numbered_block(number), numbered_block(bullet), numbered_block(57), Arc::new(Block::Grid(table))];
    destination.adopt_lists(&catalog, &mut blocks);

    let new_bullet = list_id(&blocks[1]);
    assert_ne!(new_bullet, equivalent);
    assert_ne!(new_bullet, 0);
    assert_eq!(destination.numbering.level(new_bullet, 0).unwrap().text, catalog.level(bullet, 0).unwrap().text);
    assert_eq!(list_id(&blocks[0]), equivalent);
    assert_eq!(list_id(&blocks[2]), 0);
    assert_eq!(list_id(&blocks[3].as_table().unwrap().rows[0].cells[0].blocks[0]), equivalent);
}

#[test]
fn importing_equal_lists_keeps_instances_distinct_and_prefers_matching_ids() {
    use crate::numbering::{ListKind, Numbering};
    let mut destination = doc(&["local"]);
    let local = add_list(&mut destination, ListKind::Numbered).num();
    let mut catalog = Numbering::default();
    let a = catalog.add_list(ListKind::Numbered);
    let b = catalog.add_list(ListKind::Numbered);
    let mut blocks = [numbered_block(a), numbered_block(b)];

    destination.adopt_lists(&catalog, &mut blocks);
    let [first, second] = blocks.each_ref().map(|block| list_id(block));
    assert_eq!(first, local);
    assert!(![0, first].contains(&second));
    assert_eq!(destination.numbering.level(first, 0).unwrap().text, destination.numbering.level(second, 0).unwrap().text);
}

#[test]
fn importing_lists_handles_a_full_high_water_mark_and_ignores_undefined_abstracts() {
    use crate::numbering::{ListKind, Num, Numbering};
    let mut destination = doc(&["local"]);
    let bullet = add_list(&mut destination, ListKind::Bullet).num();
    let local_abstract = destination.numbering.num(bullet).unwrap().abstract_id;
    Arc::make_mut(&mut destination.numbering).nums.push(Num { id: u32::MAX, abstract_id: local_abstract, ..Default::default() });

    let mut catalog = Numbering::default();
    let number = catalog.add_list(ListKind::Numbered);
    let mut block = [numbered_block(number)];
    destination.adopt_lists(&catalog, &mut block);
    let added = list_id(&block[0]);
    assert!(![0, bullet, u32::MAX].contains(&added));
    assert_eq!(destination.numbering.nums.iter().filter(|entry| entry.id == added).count(), 1);
    assert_eq!(destination.numbering.level(added, 0).unwrap().text, catalog.level(number, 0).unwrap().text);

    let incomplete = Numbering { nums: vec![Num { id: 17, abstract_id: local_abstract, ..Default::default() }], ..Default::default() };
    let mut block = [numbered_block(17)];
    destination.adopt_lists(&incomplete, &mut block);
    assert_eq!(list_id(&block[0]), 0);
}

// Exercise both the grid-preserving path and rectangular or ragged cell selections that become text.
#[test]
fn copy_preserves_whole_tables_and_flattens_partial_ones() {
    let body = StoryRef::Body;
    for index in [0, 1] {
        let mut document = if index == 1 { doc(&["enter", "leave"]) } else { doc(&["leave"]) };
        put_table(&mut document, body, &[index as u32], 2, 2, &["A1", "B1", "A2", "B2"]);
        let copy = document.copy_range(&document.start_of(body), &document.end_of(body));
        assert_eq!(copy.blocks.len(), index + 2);
        let table = copy.blocks[index].as_table().unwrap();
        assert_eq!((table.rows.len(), table.cols()), (2, 2));
        assert_eq!(table.rows[0].cells[0].blocks[0].as_para().unwrap().text, "A1");
        if index == 1 {
            assert_eq!(copy.blocks[0].as_para().unwrap().text, "enter");
        }
        assert_eq!(copy.blocks.last().unwrap().as_para().unwrap().text, "leave");
    }
    let labels = "abc".chars().flat_map(|ch| (0..3).map(move |i| format!("{ch}{i}z")));
    let mut document = doc(&["enter", "leaving"]);
    document.insert_block(body, &Path::top(1), Block::Grid(fixtures_grid(3, 3, labels))).unwrap();
    for (start, end, expected) in [
        (at(body, &[1, 0, 1, 0], 1), at(body, &[1, 1, 1, 0], 2), vec!["1z", "a2z", "b0z", "b1"]),
        (Pos::body(0, 2), at(body, &[1, 1, 1, 0], 2), vec!["ter", "a0z", "a1z", "a2z", "b0z", "b1"]),
        (at(body, &[1, 1, 1, 0], 1), Pos::body(2, 4), vec!["1z", "b2z", "c0z", "c1z", "c2z", "leav"]),
    ] {
        let copy = document.copy_range(&start, &end);
        let paragraphs: Vec<_> = copy.blocks.iter().map(|b| b.as_para().unwrap().text.as_str()).collect();
        assert_eq!(paragraphs, expected);
    }
    // Preserve the original short, ragged-end case separately.
    let mut short = doc(&["trailing"]);
    put_table(&mut short, body, &[0], 2, 2, &["hello", "world", "foo", "bar"]);
    let cut = short.copy_range(&at(body, &[0, 0, 1, 0], 1), &Pos::body(1, 5));
    assert_eq!(cut.plain_text(), "orld\nfoo\nbar\ntrail");
}
