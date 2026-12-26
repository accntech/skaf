//! The fixed catalog must remain isolated even when several editors start together.
#![cfg(feature = "test-support")]
use skaf_docs_fonts::FontDb;
use std::{sync::Barrier, thread};

#[test]
fn concurrent_sessions_share_one_hermetic_catalog() {
    const CLIENTS: usize = 8;
    let ready = Barrier::new(CLIENTS);
    thread::scope(|scope| {
        for _ in 0..CLIENTS {
            scope.spawn(|| {
                ready.wait();
                assert!(FontDb::init_test_fonts());
                assert_eq!(FontDb::global().families().len(), 8);
            });
        }
    });
    let catalog = FontDb::global();
    let expected = "Inter|Inter Medium|Inter SemiBold|JetBrains Mono|Source Sans 3|Source Sans 3 Semibold|Source Serif 4|Source Serif 4 Semibold";
    assert_eq!(catalog.families().join("|"), expected);
    assert_eq!(catalog.load_system_fonts(), 0);
    for unavailable in ["Noto Sans Arabic", "BIZ UDPGothic", "Carlito", "Calibri", "Arial"] {
        assert!(!catalog.has_family(unavailable), "{unavailable}");
    }
    assert!(catalog.fallback_for('你', 0).is_none());
    assert!(FontDb::init_test_fonts());
    assert_eq!(catalog.loaded_font_bytes(), 0);
    assert_eq!(catalog.families().join("|"), expected);
}
