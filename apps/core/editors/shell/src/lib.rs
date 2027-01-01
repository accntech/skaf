//! Desktop window services shared by the PDF and Docs editors.
#![forbid(unsafe_code)]

pub mod file_picker;
pub mod print;
pub mod recovery;

pub mod documents;
pub mod home;
pub mod motion;
pub mod sidebar;
pub mod thumbnail;
pub mod titlebar;
pub mod workspace;

pub mod combine;
pub mod paper;
pub mod reading;
pub mod saving;
pub mod startup;

pub mod actions;
pub mod alignment;
pub mod autocorrect;
pub mod comment_card;
pub mod controls;
pub mod cursor;
pub mod handles;
pub mod underline;
