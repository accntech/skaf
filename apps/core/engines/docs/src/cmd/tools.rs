//! Public entry points for writing aids, review and editor utilities.
//! Keep command dependencies inside the modules that use them.
mod actions;
mod autocorrect;
mod compare;
mod inspect;
mod specs;
mod typing;

pub(crate) use self::typing::{is_turkic, lower_char, upper_char};
pub use self::{
    autocorrect::{AUTOCORRECT, AutoCap, AutoCorrectPrefs, lenient_autocorrect},
    specs::specs,
    typing::{INITIAL_CAPS_EXCEPTIONS, autocorrect, autocorrect_word, emphasis_autoformat, has_emphasis, plain_autocorrect},
};

#[cfg(test)]
mod tests;
