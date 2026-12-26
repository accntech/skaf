//! This test binary exercises the application database before any test fixture loads.
use skaf_docs_fonts::{FontDb, system_font_dirs};
use std::collections::HashSet;

#[test]
fn installed_family_is_resolved_on_the_first_request() {
    let defaults: HashSet<_> = FontDb::with_font_dirs(Vec::new()).families().into_iter().collect();
    let inventory = FontDb::with_font_dirs(system_font_dirs());
    inventory.load_system_fonts();
    let candidates = inventory.families().into_iter().filter(|name| !defaults.contains(name));
    let available = candidates.filter(|name| inventory.face(name, "Regular").family == *name).take(3);
    let app = FontDb::global();
    for name in available {
        assert!(app.has_family(&name), "missed installed family {name}");
        assert_eq!(app.face(&name, "Regular").family, name);
        assert!(app.families().iter().any(|item| item == &name));
    }
}

#[cfg(feature = "test-support")]
#[test]
fn fixture_cannot_reinitialize_a_live_session() {
    let existing = FontDb::global();
    let revision = FontDb::global_generation();
    for _ in 0..2 {
        assert!(!FontDb::init_test_fonts());
        assert!(std::ptr::eq(FontDb::global(), existing));
    }
    assert_eq!(FontDb::global_generation(), revision);
}
