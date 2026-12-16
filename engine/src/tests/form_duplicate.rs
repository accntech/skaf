use super::{Edit, FieldValue, Session, session_with};
use crate::NewField;

#[test]
fn copied_fields_round_trip_as_independent_or_linked() {
    for independent in [true, false] {
        let (mut session, id) = session_with(2);
        session
            .apply(
                id,
                Edit::AddField { page: 0, rect: [20., 20., 100., 38.], kind: NewField::Text { multiline: false }, name: Some("visitor.name".into()) },
            )
            .unwrap();
        let before = Edit::SetFieldValue { name: "visitor.name".into(), value: FieldValue::Text("Before copying".into()) };
        session.apply(id, before).unwrap();
        let pages = vec![0];
        let at = Some(1);
        let duplicate = if independent { Edit::DuplicatePagesIndependent { pages, at } } else { Edit::DuplicatePages { pages, at } };
        session.apply(id, duplicate).unwrap();
        assert_eq!(session.get(id).unwrap().info.pages.len(), 3);

        let field = |session: &Session, id, page| {
            let doc = session.get(id).unwrap();
            doc.form
                .iter()
                .find(|field| field.widgets.iter().any(|widget| widget.page == Some(page)))
                .map(|field| (field.name.clone(), field.value.clone()))
                .unwrap_or_else(|| panic!("missing widget on page {page}"))
        };
        let original = field(&session, id, 0).0;
        let (copy, initial_copy) = field(&session, id, 1);
        assert_eq!(original != copy, independent);
        assert_eq!(initial_copy, ["Before copying"]);

        let write = |session: &mut Session, name: &str, value: &str| {
            session.apply(id, Edit::SetFieldValue { name: name.into(), value: FieldValue::Text(value.into()) }).unwrap();
        };
        write(&mut session, &original, "First page");
        assert_eq!(field(&session, id, 1).1, [if independent { "Before copying" } else { "First page" }]);
        write(&mut session, &copy, "Second page");
        let mut reopened = Session::new();
        let bytes = session.save_bytes(id).unwrap();
        let id = reopened.open("copy.pdf", None, bytes, None).unwrap();
        assert_eq!(field(&reopened, id, 0).1, [if independent { "First page" } else { "Second page" }]);
        assert_eq!(field(&reopened, id, 1).1, ["Second page"]);
    }
}
