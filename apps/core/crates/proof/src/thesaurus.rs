//! The local English synonym groups shared across editors.

/// Look up a lowercase word in the local English thesaurus.
///
/// A word can appear in more than one sense. Each group supports lookup in
/// either direction, and duplicate results are returned once.
pub fn synonyms(word: &str) -> Vec<&'static str> {
    const GROUPS: &[&[&str]] = &[
        &["change", "revise", "amend", "adjust", "alter", "modify", "edit"],
        &["change", "shift", "transition", "switch"],
        &["think", "consider", "reflect", "ponder", "reason"],
        &["think", "believe", "suppose", "reckon", "assume"],
        &["idea", "thought", "concept", "notion", "proposal", "plan"],
        &["say", "state", "express", "remark", "mention", "tell"],
        &["show", "demonstrate", "illustrate", "explain", "reveal"],
        &["show", "present", "display", "exhibit"],
        &["important", "essential", "critical", "vital", "key", "significant", "major"],
        &["very", "highly", "exceptionally", "especially", "extremely", "really", "truly"],
        &["new", "recent", "modern", "current", "latest"],
        &["new", "novel", "original", "fresh"],
        &["old", "ancient", "aged", "vintage", "historic"],
        &["old", "previous", "earlier", "former"],
        &["good", "excellent", "great", "fine", "superb", "terrific"],
        &["good", "solid", "sound", "decent", "worthy"],
        &["bad", "poor", "substandard", "inferior", "faulty", "unpleasant"],
        &["beautiful", "striking", "lovely", "stunning", "attractive", "gorgeous"],
        &["happy", "pleased", "delighted", "glad", "content", "cheerful", "joyful"],
        &["sad", "downcast", "unhappy", "gloomy", "sorrowful", "upset"],
        &["hard", "challenging", "difficult", "demanding", "tough"],
        &["hard", "firm", "rigid", "solid"],
        &["easy", "straightforward", "simple", "effortless", "undemanding"],
        &["big", "great", "large", "considerable", "substantial", "major", "sizable"],
        &["big", "vast", "enormous", "huge"],
        &["small", "compact", "little", "tiny", "modest", "minor"],
        &["fast", "rapid", "quick", "speedy", "swift", "brisk"],
        &["slow", "gradual", "unhurried", "sluggish", "leisurely"],
        &["help", "support", "assist", "serve", "aid"],
        &["community", "collective", "group", "network", "circle", "society"],
        &["shared", "joint", "mutual", "common", "collective", "communal"],
        &["use", "apply", "employ", "operate", "utilize"],
        &["make", "produce", "create", "construct", "build", "form", "craft"],
        &["work", "function", "operate", "run"],
        &["work", "job", "task", "assignment", "effort", "labor"],
        &["start", "begin", "initiate", "launch", "open", "commence"],
        &["end", "conclude", "finish", "complete", "stop", "close"],
        &["document", "record", "file", "report"],
        &["draft", "outline", "sketch", "plan"],
        &["summarize", "condense", "shorten", "abridge"],
        &["review", "check", "inspect", "examine", "assess"],
    ];
    let mut result = Vec::new();
    for group in GROUPS.iter().filter(|group| group.contains(&word)) {
        for &term in *group {
            if term != word && !result.contains(&term) {
                result.push(term);
            }
        }
    }
    result
}
