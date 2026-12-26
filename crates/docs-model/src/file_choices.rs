//! One declaration for a saved choice and the corresponding Office file tokens.

/// Define a fieldless enum and a lexical codec for one external vocabulary.
/// JSON keeps the original model spelling unless a variant overrides it.
/// The lexical reader can recognize aliases without broadening the JSON schema.
macro_rules! file_choices {
    (
        $(#[$type_attr:meta])*
        $name:ident, $encode:ident, $parse:ident {
            $($(#[$variant_attr:meta])* $variant:ident => $token:literal $(| $alias:literal)*,)+
        }
    ) => {
        $(#[$type_attr])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name {
            $($(#[$variant_attr])* $variant,)+
        }

        impl $name {
            pub const fn $encode(self) -> &'static str {
                match self { $(Self::$variant => $token,)+ }
            }

            fn $parse(text: &str) -> Option<Self> {
                match text {
                    $($token $(| $alias)* => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

pub(crate) use file_choices;

// A closed set of ordinal slots keeps the representation one byte and lets
// consumers match every valid choice exhaustively. The domain-specific
// wrapper prevents exchanging two equally sized vocabularies by accident.
macro_rules! slots {
    ($($kind:ident: $($slot:ident),+;)+) => {
        $(
            #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
            #[repr(u8)]
            pub(crate) enum $kind { $($slot),+ }
        )+
    };
}

slots! {
    Slots3: N0, N1, N2;
    Slots4: N0, N1, N2, N3;
    Slots5: N0, N1, N2, N3, N4;
    Slots6: N0, N1, N2, N3, N4, N5;
    Slots7: N0, N1, N2, N3, N4, N5, N6;
    Slots8: N0, N1, N2, N3, N4, N5, N6, N7;
    Slots12: N0, N1, N2, N3, N4, N5, N6, N7, N8, N9, N10, N11;
}

use serde::de::{self, DeserializeSeed, EnumAccess, VariantAccess, Visitor};
use std::fmt;

struct Vocabulary(&'static [&'static str]);

impl<'de> DeserializeSeed<'de> for Vocabulary {
    type Value = usize;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<usize, D::Error> {
        d.deserialize_identifier(self)
    }
}

impl<'de> Visitor<'de> for Vocabulary {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a document choice name or valid numeric index")
    }
    fn visit_str<E: de::Error>(self, text: &str) -> Result<usize, E> {
        self.0.iter().position(|&s| s == text).ok_or_else(|| E::unknown_variant(text, self.0))
    }
    fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<usize, E> {
        let s = std::str::from_utf8(bytes).map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))?;
        self.visit_str(s)
    }
    fn visit_u64<E: de::Error>(self, n: u64) -> Result<usize, E> {
        if n < self.0.len() as u64 { Ok(n as usize) } else { Err(E::invalid_value(de::Unexpected::Unsigned(n), &self)) }
    }
    fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<usize, A::Error> {
        let (id, body) = data.variant_seed(self)?;
        body.unit_variant()?;
        Ok(id)
    }
}

pub(crate) fn read_choice<'de, D: de::Deserializer<'de>>(input: D, domain: &'static str, names: &'static [&'static str]) -> Result<usize, D::Error> {
    input.deserialize_enum(domain, names, Vocabulary(names))
}

macro_rules! native_choices {
    (
        $(#[$attr:meta])*
        $name:ident $(default $fallback:ident)? using $code:ident {
            $($(#[$doc:meta])* $symbol:ident = $slot:ident : $wire:literal,)+
        }
    ) => {
        $(#[$attr])*
        #[repr(transparent)]
        #[derive(Clone,Copy,PartialEq,Eq)]
        pub struct $name($crate::file_choices::$code);

        #[allow(non_upper_case_globals)]
        impl $name {
            $($(#[$doc])* pub const $symbol: Self = Self($crate::file_choices::$code::$slot);)+
            const NAMES: &'static [&'static str] = &[$($wire),+];
            const ORDINALS: &'static [Self] = &[$(Self::$symbol),+];

            pub const fn ordinal(self) -> usize { self.0 as usize }
            pub const fn native_name(self) -> &'static str { Self::NAMES[self.ordinal()] }
            pub fn from_native_name(text: &str) -> Option<Self> {
                match text { $($wire => Some(Self::$symbol),)+ _ => None }
            }
        }
        impl std::fmt::Debug for $name {
            fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
                f.write_str([$(stringify!($symbol)),+][self.ordinal()])
            }
        }
        impl serde::Serialize for $name {
            fn serialize<S:serde::Serializer>(&self, out:S)->Result<S::Ok,S::Error>{
                out.serialize_unit_variant(stringify!($name),self.ordinal() as u32,self.native_name())
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D:serde::Deserializer<'de>>(input:D)->Result<Self,D::Error>{
                let id=$crate::file_choices::read_choice(input,stringify!($name),Self::NAMES)?;
                Ok(Self::ORDINALS[id])
            }
        }
        $(impl Default for $name {
            fn default()->Self { Self::$fallback }
        })?
        const _: () = {
            let mut position=0;
            while position < $name::ORDINALS.len() {
                assert!($name::ORDINALS[position].ordinal()==position);
                position+=1;
            }
        };
    };
}

pub(crate) use native_choices;

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::value::{Error, U64Deserializer};

    #[test]
    fn out_of_range_document_ordinals_are_rejected() {
        let slots = || Vocabulary(&["start", "end"]);
        assert_eq!(slots().deserialize(U64Deserializer::<Error>::new(1)).ok(), Some(1));
        for invalid in [2, u32::MAX as u64, u64::MAX] {
            assert!(slots().deserialize(U64Deserializer::<Error>::new(invalid)).is_err());
        }
    }

    #[test]
    fn compact_choices_preserve_saved_names_and_order() -> serde_json::Result<()> {
        use crate::{para::*, props::*, section::*};
        macro_rules! verify {
            ($ty:ty, $names:literal) => {{
                assert_eq!(std::mem::size_of::<$ty>(), 1);
                for (index, name) in $names.split_ascii_whitespace().enumerate() {
                    let token = serde_json::Value::from(name);
                    let chosen = serde_json::from_value::<$ty>(token.clone())?;
                    assert_eq!(chosen.ordinal(), index);
                    assert_eq!(Some(chosen), <$ty>::from_native_name(name));
                    assert_eq!(serde_json::to_value(chosen)?, token);
                }
                assert!(serde_json::from_str::<$ty>(r#""invalid""#).is_err());
            }};
        }
        verify!(crate::chart::LegendPos, "right left top bottom");
        verify!(crate::MissingPictureReason, "MissingPart ExternalTarget LinkOnly Undecodable UnsupportedFormat");
        verify!(Wrap, "inline square tight through topAndBottom behindText inFrontOfText");
        verify!(WrapText, "bothSides left right largest");
        verify!(Anchor, "column margin page paragraph leftMargin rightMargin topMargin bottomMargin insideMargin outsideMargin character line");
        verify!(FloatAlign, "start center end inside outside");
        verify!(SizeFrom, "margin page leftMargin rightMargin topMargin bottomMargin insideMargin outsideMargin");
        verify!(crate::PartKind, "header footer footnote endnote comment textBox");
        verify!(VertAlign, "baseline superscript subscript");
        verify!(Align, "left center right justify distribute");
        verify!(TabLeader, "none dot hyphen underscore middleDot");
        verify!(VAlign, "top center bottom");
        verify!(HeightRule, "auto atLeast exact");
        verify!(VMerge, "none restart continue");
        verify!(PictureRepeat, "none tile stretch");
        verify!(SectionStart, "nextPage continuous evenPage oddPage nextColumn");
        verify!(LineNumberRestart, "page section continuous");
        verify!(crate::smart_art::SmartArtColors, "accent1 accent2 accent3 accent4 accent5 accent6 colorful");
        verify!(crate::styles::StyleKind, "paragraph character table numbering");
        Ok(())
    }

    #[test]
    fn saved_story_and_list_distinctions_survive_json() -> serde_json::Result<()> {
        use crate::{StoryRef, numbering::ListKind, props::LineSpacing};
        use serde_json::{from_value, json, to_value};
        for (value, saved) in
            [(StoryRef::Body, json!("body")), (StoryRef::part(0), json!({"part":0})), (StoryRef::part(u32::MAX), json!({"part":u32::MAX}))]
        {
            assert_eq!(to_value(value)?, saved);
            assert_eq!(from_value::<StoryRef>(saved)?, value);
        }
        for (value, saved) in [
            (ListKind::Bullet, json!("bullet")),
            (ListKind::marker('◆'), json!({"bulletChar":"◆"})),
            (ListKind::Outline, json!("outline")),
            (ListKind::Legal, json!("legal")),
        ] {
            assert_eq!(to_value(value)?, saved);
            assert_eq!(from_value::<ListKind>(saved)?, value);
        }
        for (spacing, rule) in [(LineSpacing::fixed(6.), "exactly"), (LineSpacing::minimum(6.), "atLeast"), (LineSpacing::Multiple(6.), "multiple")] {
            let saved = json!({"rule":rule,"value":6.});
            assert_eq!(to_value(spacing)?, saved);
            assert_eq!(from_value::<LineSpacing>(saved)?, spacing);
        }
        Ok(())
    }
}
