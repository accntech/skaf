//! Built-in templates are assembled in memory and use only styles in the
//! default document. No starter files or user fonts need to be installed.
use skaf_docs_model::{
    APPLICATION_NAME, Block, Cell, CharProps, Document, InlineObject, ListKind, Paragraph, PartKind, Table, para_block,
    props::{Align, Border, BorderStyle, Borders, NumRef, Rgb, TabAlign, TabLeader, TabStop, TextColor},
};
use std::sync::Arc;

const MEASURE: f32 = 468.;

fn line(style: &str, text: &str) -> Paragraph {
    let mut paragraph = Paragraph::with_text(text, CharProps::default());
    if !style.is_empty() {
        paragraph = paragraph.styled(style);
    }
    paragraph
}

fn template(entries: &[(&str, &str)]) -> Document {
    let mut document = Document::new();
    document.body = entries.iter().map(|&(role, text)| para_block(line(role, text))).collect();
    document
}

pub fn report() -> Document {
    template(&[
        ("Title", "Project report"),
        ("Subtitle", "Project team and review date"),
        ("Heading1", "Summary"),
        ("", "What changed, and who will see the effect?"),
        ("Heading1", "Purpose"),
        ("", "Describe the decision this report will help the team make."),
        ("Heading1", "Results"),
        ("Heading2", "Key observation"),
        ("", "Give a specific example and cite its source."),
        ("Heading1", "Next steps"),
        ("", "Name the person responsible for each action and include a due date."),
    ])
}

pub fn letter() -> Document {
    let today = crate::cmd::insert::format_date("MMMM d, yyyy");
    template(&[
        ("Title", "Your name"),
        ("", "Street and city · name@example.com"),
        ("", ""),
        ("", &today),
        ("", ""),
        ("", "Contact name"),
        ("", "Organization"),
        ("", "Mailing address"),
        ("", ""),
        ("", "Dear colleague,"),
        ("", "Explain what prompted your letter and what you would like the reader to do."),
        ("", "Please let me know if you have any questions."),
        ("", "With best wishes,"),
        ("", ""),
        ("", "Your name"),
    ])
}

pub fn resume() -> Document {
    let mut document = template(&[("Title", "Morgan Lee"), ("", "Cartographer · morgan@example.com")]);
    for (label, date) in [
        ("Experience", None),
        ("Atlas editor, Valley Press", Some("2022 – present")),
        ("Map designer, North Trails", Some("2018 – 2022")),
        ("Education", None),
        ("BSc Geography, Lake College", Some("2018")),
        ("Skills", None),
        ("Field surveys, geographic information systems, print production", Some("")),
    ] {
        let mut p = line(if date.is_some() { "" } else { "Heading1" }, label);
        if let Some(years) = date {
            p.props.tabs = Some(vec![TabStop::new(MEASURE, TabAlign::Right, TabLeader::None)]);
            if !years.is_empty() {
                let slanted = CharProps { italic: Some(true), ..Default::default() };
                p.push_text("\t", &slanted);
                p.push_text(years, &slanted);
            }
        }
        document.body.push(para_block(p));
    }
    document
}

fn rota() -> Table {
    let entries = [
        ["Day", "Area", "Contact", "Task"],
        ["Monday", "Orchard", "Ira", "Check ties"],
        ["Wednesday", "Nursery", "Lin", "Water trays"],
        ["Friday", "Tool shed", "Raj", "Check tools"],
        ["Saturday", "Market stall", "Bea", "Pack herbs"],
    ];
    let mut table = Table::new(entries.len(), entries[0].len(), MEASURE);
    table.props.style = Some("GridTable4AccentBlue".to_owned());
    for (row, labels) in table.rows.iter_mut().zip(entries) {
        for (cell, label) in row.cells.iter_mut().zip(labels) {
            *cell = Cell::with_text(label);
        }
    }
    table.rows[0].props.header = true;
    table
}

fn add_list(document: &mut Document, kind: ListKind, items: &[(&str, &str)]) {
    let num = Arc::make_mut(&mut document.numbering).add_list(kind);
    let emphasis = CharProps { bold: Some(true), ..Default::default() };
    for &(lead, rest) in items {
        let mut item = Paragraph::new().styled("ListParagraph");
        item.props.numbering = Some(NumRef::new(num, 0));
        if !lead.is_empty() {
            item.push_text(lead, &emphasis);
        }
        item.push_text(rest, &CharProps::default());
        document.body.push(para_block(item));
    }
}

fn page_furniture(document: &mut Document, title: &str) {
    let mut heading = line("Header", title);
    heading.push_text("\t\tVolunteer notes", &CharProps::default());
    let rule = Border { style: BorderStyle::Single, color: Some(Rgb(123, 151, 130)), metrics: From::from((0.5, 4.)) };
    heading.props.borders = Some(Borders { outer: [None, None, Some(rule), None], ..Default::default() });
    let mut page = Paragraph::new().styled("Footer");
    page.props.align = Some(Align::Center);
    let number =
        InlineObject::Field { instr: "PAGE".to_owned(), result: "1".to_owned(), dirty: false, locked: false, code: false, form: String::new() };
    page.push_object(number, &CharProps::default());
    document.last_section.footers.default = Some(document.add_part(PartKind::Footer, vec![para_block(page)]));
    document.last_section.headers.default = Some(document.add_part(PartKind::Header, vec![para_block(heading)]));
}

pub fn sample_document() -> Document {
    const TITLE: &str = "The station garden";
    let mut guide = template(&[("Title", TITLE), ("Subtitle", "A pocket guide for volunteers on the old railway platform")]);
    guide.core.creator = APPLICATION_NAME.to_owned();
    guide.core.title = TITLE.to_owned();
    let plain = CharProps::default();
    let mut opening = line(
        "",
        "The train last stopped here in May. By June the ticket office held a collection of seed trays and the luggage carts were full of soil. ",
    );
    opening.push_text("Our first crop", &CharProps { bold: Some(true), ..Default::default() });
    opening.push_text(" was a row of radishes in a wooden box marked ", &plain);
    opening.push_text("Lost property", &CharProps { italic: Some(true), ..Default::default() });
    opening.push_text(". Now the market on the square sells our tomatoes, and the bakery uses mint from the far end of the platform.", &plain);
    guide.body.push(para_block(opening));
    guide.body.extend([
        para_block(line("Heading1","Your first visit")),
        para_block(line("","Come through the blue gate beside the clock. A volunteer in a green apron will show you where to leave your bag. If you have ten minutes, pick a small job from the board. If you have an hour, join a team at one of the long beds. If you need a chair, look behind the counter. The low benches by the fence are also a good place to sit and sort seeds on a sunny morning.")),
    ]);
    let mut quote = line("Quote", "You can learn a lot about a place by watching where the rain collects.");
    quote.props.space_before = Some(12.);
    guide.body.push(para_block(quote));
    guide.body.push(para_block(line("Heading2", "Around the beds")));
    add_list(
        &mut guide,
        ListKind::Bullet,
        &[
            ("Stay on the paths. ", "The first shoots can be hard to see."),
            ("Read the labels. ", "Blue tags mark plants we are saving for seed."),
            ("Take a basket. ", "Place ripe fruit in a single layer."),
            ("Record your harvest. ", "Write the weight and variety in the ledger."),
        ],
    );
    guide.body.push(para_block(line("Heading2", "Weekly rota")));
    guide.body.push(para_block(line("", "Each team meets at the clock at nine. Ask the contact for that day if you would like to help.")));
    guide.body.push(Arc::new(Block::Grid(rota())));
    guide.body.push(para_block(line("Heading2", "Before you go")));
    add_list(
        &mut guide,
        ListKind::Numbered,
        &[
            ("", "Return your basket to the bench under the awning."),
            ("", "Brush the soil from the tools and hang them in the shed."),
            ("", "Put a tick beside the jobs you finished today."),
            ("", "Leave a note for the next team about anything still to do."),
        ],
    );
    guide.body.push(para_block(line("Heading1", "Membership and seeds")));
    let mut event = line("", "Bring spare seeds on the ");
    event.push_text(
        "first Saturday of each month",
        &CharProps { color: Some(TextColor::explicit(Rgb(28, 103, 74))), bold: Some(true), ..Default::default() },
    );
    event.push_text(
        ". Label each envelope with the variety and the year you collected it. We keep empty envelopes and pencils in the ticket drawer.",
        &plain,
    );
    guide.body.push(para_block(event));
    let mut last = line("", "For the calendar, visit the ");
    last.push_text(
        "garden noticeboard",
        &CharProps { link: Some("https://example.org/garden".into()), style: Some("Hyperlink".into()), ..Default::default() },
    );
    last.push_text(" or ask at the gate.", &plain);
    guide.body.push(para_block(last));
    page_furniture(&mut guide, TITLE);
    guide
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_layout::{LayoutCache, layout};

    #[test]
    fn templates_open_with_content_and_paginate() {
        let mut cache = LayoutCache::new();
        for doc in [report(), resume(), letter(), sample_document()] {
            assert!(doc.word_count() > 5);
            assert!(!layout(&doc, &mut cache, &Default::default()).pages.is_empty());
        }
    }

    #[test]
    fn guide_contains_examples_of_sections_lists_and_tables() {
        let doc = sample_document();
        assert_eq!(doc.word_count(), 361);
        assert!(doc.last_section.footers.default.is_some() && doc.last_section.headers.default.is_some());
        assert_eq!(doc.body.iter().filter_map(|b| b.as_para()).filter(|p| p.props.numbering.is_some()).count(), 8);
        assert!(doc.body.iter().filter_map(|b| b.as_table()).any(|t| t.rows.len() == 5 && t.rows[0].props.header));
    }
}
