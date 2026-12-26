//! Synthetic Hunspell inputs shared between the Czech Review and dictionary-folder tests.

pub const AFF: &str = concat!(
    "SET UTF-8\n",
    "FLAG UTF-8\n",
    "FORBIDDENWORD !\n",
    "TRY aeiouěščřžýáíéůúntklmp\n",
    "KEY xn|qř\n",
    "MAP 5\n",
    "MAP eěé\n",
    "MAP cč\n",
    "MAP rř\n",
    "MAP uůú\n",
    "MAP ií\n",
    "REP 1\n",
    "REP mňe mě\n",
    // Cross a negative prefix with either noun ending.
    "PFX R Y 1\n",
    "PFX R 0 ne .\n",
    "SFX N Y 2\n",
    "SFX N o a o\n",
    "SFX N o ě o\n",
    // Continuation flags exercise two independent suffix chains.
    "SFX Q N 1\n",
    "SFX Q 0 e/J .\n",
    "SFX J N 1\n",
    "SFX J e ejší e\n",
    "SFX V N 1\n",
    "SFX V 0 itel/W .\n",
    "SFX W N 1\n",
    "SFX W 0 é .\n",
    "SFX T Y 1\n",
    "SFX T ha ze ha\n",
);

pub const DIC: &str = concat!(
    "20\n",
    "město/NR\n",
    "počítač\n",
    "škola\n",
    "rychl/Q\n",
    "uč/V\n",
    "Praha/T\n",
    "příliš\n",
    "žluťoučký\n",
    "kůň\n",
    "úpěl\n",
    "ďábelské\n",
    "ódy\n",
    "zpráva\n",
    "zprava\n",
    "děkujeme\n",
    "mě\n",
    "nůž\n",
    "si\n",
    "to\n",
    "zqzakázané/!\n",
);

pub fn install() -> std::sync::MutexGuard<'static, ()> {
    let lease = super::dictionaries_turn();
    match skaf_docs_proof::cs::install_dictionary(AFF, DIC) {
        Ok(_) => lease,
        Err(error) => panic!("Cannot install synthetic Czech dictionary: {error}"),
    }
}
