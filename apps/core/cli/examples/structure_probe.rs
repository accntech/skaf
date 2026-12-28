use lopdf::{Document, Object, Stream, dictionary};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut document = Document::load_mem(&fixture()?)?;
    let pages = document.get_pages();
    let first_page = pages[&1];
    let second_page = pages[&2];
    document
        .get_object_mut(second_page)?
        .as_dict_mut()?
        .set("Rotate", 90);

    let mut edited_bytes = Vec::new();
    document.save_to(&mut edited_bytes)?;
    let reopened = Document::load_mem(&edited_bytes)?;
    assert_eq!(reopened.get_pages(), pages, "page order changed");
    assert_eq!(
        reopened
            .get_object(second_page)?
            .as_dict()?
            .get(b"Rotate")?
            .as_i64()?,
        90,
        "the page rotation was not saved"
    );

    let catalog = reopened.catalog()?;
    let form = catalog.get(b"AcroForm")?.as_dict()?;
    let field_id = form.get(b"Fields")?.as_array()?[0].as_reference()?;
    let field = reopened.get_object(field_id)?.as_dict()?;
    assert_eq!(field.get(b"T")?.as_str()?, b"Destination");
    assert_eq!(field.get(b"V")?.as_str()?, b"Alpine");
    assert_eq!(field.get(b"P")?.as_reference()?, first_page);
    assert_eq!(
        reopened
            .get_object(first_page)?
            .as_dict()?
            .get(b"Annots")?
            .as_array()?[0]
            .as_reference()?,
        field_id,
        "page lost its form widget"
    );

    let outlines = reopened
        .get_object(catalog.get(b"Outlines")?.as_reference()?)?
        .as_dict()?;
    let bookmark = reopened
        .get_object(outlines.get(b"First")?.as_reference()?)?
        .as_dict()?;
    assert_eq!(bookmark.get(b"Title")?.as_str()?, b"Second page");
    assert_eq!(
        bookmark.get(b"Dest")?.as_array()?[0].as_reference()?,
        second_page,
        "bookmark no longer targets the rotated page"
    );
    println!("Page rotation survived reopening with page order, form value, and bookmark intact.");
    Ok(())
}

fn fixture() -> lopdf::Result<Vec<u8>> {
    let mut document = Document::with_version("1.7");
    let pages = document.new_object_id();
    let first = document.new_object_id();
    let second = document.new_object_id();
    let outlines = document.new_object_id();
    let font = document.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let blank = document.add_object(Stream::new(dictionary! {}, Vec::new()));
    let widget = document.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
        "T" => Object::string_literal("Destination"),
        "V" => Object::string_literal("Alpine"),
        "Rect" => vec![20.into(), 30.into(), 140.into(), 50.into()],
        "P" => first,
    });
    let bookmark = document.add_object(dictionary! {
        "Title" => Object::string_literal("Second page"),
        "Parent" => outlines,
        "Dest" => vec![second.into(), "Fit".into()],
    });
    document.set_object(
        outlines,
        dictionary! {
            "Type" => "Outlines", "First" => bookmark, "Last" => bookmark, "Count" => 1,
        },
    );
    document.set_object(
        first,
        dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => blank,
            "Annots" => vec![Object::Reference(widget)],
        },
    );
    document.set_object(
        second,
        dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => blank,
        },
    );
    document.set_object(
        pages,
        dictionary! {
            "Type" => "Pages", "Kids" => vec![first.into(), second.into()], "Count" => 2,
            "MediaBox" => vec![0.into(), 0.into(), 360.into(), 480.into()],
            "Resources" => dictionary! {},
        },
    );
    let catalog = document.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => pages, "Outlines" => outlines,
        "AcroForm" => dictionary! {
            "Fields" => vec![Object::Reference(widget)],
            "DA" => Object::string_literal("/F1 10 Tf 0 g"),
            "DR" => dictionary! { "Font" => dictionary! { "F1" => font } },
        },
    });
    document.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes)?;
    Ok(bytes)
}
