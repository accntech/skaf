//! Mapping from persistent field names to typed document records.
//!
//! The declaration order is part of the format. A field is written directly
//! from its owner. A skipped field contributes neither a name nor a value.

macro_rules! native_record {
    (
        $(#[$record_attr:meta])*
        $name:ident $(<$type:ident>)? {
            $($(($cfg:meta))? $(#[$attr:meta])* $wire:literal => $field:ident: $value:ty $(=> $omit:path)?,)+
        }
    ) => {
        #[derive(serde::Deserialize)]
        $(#[$record_attr])*
        pub struct $name $(<$type>)? {
            $(
                $(#[$cfg])?
                $(#[$attr])*
                #[serde(rename = $wire)]
                pub $field: $value,
            )+
        }

        impl $(<$type: serde::Serialize>)? serde::Serialize for $name $(<$type>)? {
            fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
            where
                S: serde::Serializer,
            {
                // Bind the omission decisions to the fields they describe.
                // Readers using a different schema never count disabled fields.
                let mut count = 0;
                $(
                    $(#[$cfg])?
                    let $field = {
                        let include = $crate::native_record::native_record!(@include self.$field $(, $omit)?);
                        count += usize::from(include);
                        include
                    };
                )+
                let mut fields = serde::Serializer::serialize_struct(serializer, stringify!($name), count)?;
                $(
                    $(#[$cfg])?
                    if $field {
                        serde::ser::SerializeStruct::serialize_field(&mut fields, $wire, &self.$field)?;
                    } else {
                        serde::ser::SerializeStruct::skip_field(&mut fields, $wire)?;
                    }
                )+
                serde::ser::SerializeStruct::end(fields)
            }
        }
    };

    (@include $field:expr) => { true };
    (@include $field:expr, $omit:path) => { !$omit(&$field) };
}

pub(crate) use native_record;

/// Declare payload alternatives with explicit wire names. Use the same names
/// for native serialization and for callers inspecting a record's shape
/// before encoding the body.
macro_rules! native_union {
    (
        $(#[$enum_attr:meta])*
        $name:ident {
            $(
                $(#[$variant_attr:meta])*
                $variant:ident $(($payload:ty))?
                $({ $($(#[$property:meta])* $([$field_wire:literal])? $key:ident: $value:ty),+ $(,)? })?
                = $wire:literal,
            )+
        }
    ) => {
        #[derive(serde::Deserialize, serde::Serialize)]
        $(#[$enum_attr])*
        pub enum $name {
            $(
                $(#[$variant_attr])*
                #[serde(rename = $wire)]
                $variant $(($payload))? $({ $($(#[$property])* $(#[serde(rename = $field_wire)])? $key: $value),+ })?,
            )+
        }

        impl $name {
            /// Discriminant name used in saved document records.
            pub const fn native_name(&self) -> &'static str {
                match self {
                    $(
                        $crate::native_record::native_union!(@variant $variant $(($payload))? $({ $($key),+ })?)
                            => $wire,
                    )+
                }
            }
        }
    };
    (@variant $variant:ident) => { Self::$variant };
    (@variant $variant:ident ($payload:ty)) => { Self::$variant(..) };
    (@variant $variant:ident { $($key:ident),+ }) => { Self::$variant { .. } };
}

pub(crate) use native_union;

#[cfg(test)]
mod tests {
    use crate::{
        Block, Paragraph, StoryRef,
        props::{Border, Borders, LineSpacing},
        wordart::TextWarp,
    };

    #[test]
    fn persistent_names_order_and_defaults_are_canonical() {
        let empty: TextWarp = serde_json::from_str(r#"{"preset":"arch"}"#).unwrap();
        assert_eq!(serde_json::to_string(&empty).unwrap(), r#"{"preset":"arch"}"#);
        let filled = TextWarp { guides: vec![("adj1".into(), 500)].into(), ..empty };
        assert_eq!(serde_json::to_string(&filled).unwrap(), r#"{"preset":"arch","adj":[["adj1",500]]}"#);

        let edge: Border = serde_json::from_str(r#"{"style":"single","width":1.25}"#).unwrap();
        let bounds = Borders { outer: [Some(edge), None, None, None], ..Default::default() };
        let bytes = serde_json::to_string(&bounds).unwrap();
        assert!(bytes.starts_with(r#"{"top":{"style":"single","width":1.25,"color":null,"space":0.0},"left":null"#));
        assert_eq!(serde_json::from_str::<Borders>(&bytes).unwrap(), bounds);
    }

    #[test]
    fn packed_list_address_keeps_the_full_definition_and_depth() {
        use crate::props::NumRef;

        let saved = r#"{"num":4294967295,"level":255}"#;
        let mut key: NumRef = serde_json::from_str(saved).unwrap();
        assert_eq!(key, NumRef::new(u32::MAX, u8::MAX));
        assert_eq!(serde_json::to_string(&key).unwrap(), saved);

        key.set_definition(0);
        assert_eq!((key.num(), key.level()), (0, u8::MAX));
        key.set_level(2);
        assert_eq!(key, NumRef::new(0, 2));
    }

    #[test]
    fn optional_table_boundaries_keep_the_legacy_controls_field() {
        use crate::Table;

        let minimal = r#"{"grid":[15],"rows":[{"cells":[{"blocks":[]}]}]}"#;
        let mut table: Table = serde_json::from_str(minimal).unwrap();
        assert!(table.boundary.markers().is_empty());
        let empty = serde_json::to_value(&table).unwrap();
        assert!(empty.get("controls").is_none());
        assert!(empty["rows"][0].get("controls").is_none());

        table.rows[0].cells[0].boundary.edit().end_markers.set(2);
        let saved = serde_json::to_value(&table).unwrap();
        assert_eq!(saved["rows"][0]["cells"][0]["controls"]["close"], 2);
        assert_eq!(serde_json::from_value::<Table>(saved).unwrap(), table);
    }

    #[test]
    fn native_payload_tags_match_structured_and_external_records() {
        let line = LineSpacing::minimum(12.0);
        assert_eq!(line.native_name(), "atLeast");
        assert_eq!(serde_json::to_string(&line).unwrap(), r#"{"rule":"atLeast","value":12.0}"#);
        let story = StoryRef::part(10);
        assert_eq!(story.native_name(), "part");
        assert_eq!(serde_json::to_string(&story).unwrap(), r#"{"part":10}"#);
        let block = Block::Text(Paragraph::default());
        let serialized = serde_json::to_value(&block).unwrap();
        assert_eq!(serialized["kind"], block.native_name());
        assert_eq!(serde_json::from_value::<Block>(serialized).unwrap(), block);
    }
}

/// Convert owned native fields on input and project borrowed native fields
/// on output. The wire name and order are independent of in-memory storage.
macro_rules! native_adapter {
    (
        $name:ident, $draft:ident, $wire:literal,
        wire {
            $($(#[$attr:meta])* $key:literal => $field:ident: $ty:ty),+ $(,)?
        },
        from $saved:ident => $create:expr,
        project $value:ident {
            $($label:literal => $data:expr $(; $include:expr)?),+ $(,)?
        }
    ) => {
        #[derive(serde::Deserialize)]
        #[serde(rename = $wire)]
        struct $draft {
            $($(#[$attr])* #[serde(rename = $key)] $field: $ty),+
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
                let $saved = $draft::deserialize(reader)?;
                Ok($create)
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, writer: S) -> Result<S::Ok, S::Error> {
                use serde::ser::SerializeStruct;
                let $value = self;
                let count = 0 $(+ usize::from($crate::native_record::native_adapter!(@include $data $(; $include)?)))+;
                let mut fields = writer.serialize_struct(stringify!($name), count)?;
                $(
                    if $crate::native_record::native_adapter!(@include $data $(; $include)?) {
                        fields.serialize_field($label, &$data)?;
                    } else {
                        fields.skip_field($label)?;
                    }
                )+
                fields.end()
            }
        }

    };
    (@include $bound:expr) => { true };
    (@include $bound:expr; $condition:expr) => { $condition };
}
pub(crate) use native_adapter;

#[cfg(test)]
mod adapter_tests {
    use crate::{
        Part, Pos, Run,
        connector::ConnEnd,
        control::{ControlWrap, ListItem, RadioState},
        effects::Glow,
        graphic::{Embedded, EmbeddedTarget},
        para::RelSize,
    };

    fn round_trip<T: serde::de::DeserializeOwned + serde::Serialize>(wire: &str) -> T {
        let value: T = serde_json::from_str(wire).unwrap();
        assert_eq!(serde_json::to_string(&value).unwrap(), wire);
        value
    }

    #[test]
    fn addresses_and_measures_keep_persisted_names() {
        let caret = round_trip::<Pos>(r#"{"story":{"part":3},"path":[1,0,0,2],"off":5}"#);
        let end = round_trip::<ConnEnd>(r#"{"id":7,"site":64}"#);
        let fit = round_trip::<RelSize>(r#"{"from":"page","pct":50000}"#);
        let empty = round_trip::<RelSize>(r#"{"from":"margin","pct":0}"#);
        let run = round_trip::<Run>(r#"{"len":5}"#);
        let story = round_trip::<Part>(r#"{"kind":"header","blocks":[]}"#);
        assert_eq!((caret.paragraph.path.0, caret.off), (vec![1, 0, 0, 2], 5));
        assert_eq!((end.shape_id, end.site()), (7, 64));
        assert_eq!((fit.of(200.0), empty.of(200.0)), (Some(100.0), None));
        assert_eq!(run.containing_end(12), 17);
        assert!(story.blocks.is_empty());
    }

    #[test]
    fn independent_records_keep_boundaries_and_defaults() {
        let choice = round_trip::<ListItem>(r#"{"display":"Alternate","value":""}"#);
        let radio = round_trip::<RadioState>(r#"{"form":3,"group":"status","defaultSelected":true}"#);
        let mut wrap = round_trip::<ControlWrap>(r#"{"open":[],"close":4294967295}"#);
        let source = round_trip::<Embedded>(r#"{"xml":"<a/>","refs":[{"id":"r1","kind":"x","target":"example.xml","external":false}]}"#);
        let glow: Glow = serde_json::from_str(r#"{"size":2000.0}"#).unwrap();
        assert_eq!(choice.value(), "Alternate");
        assert!(radio.initially_selected);
        assert_eq!(radio.group.form_id, 3);
        assert!(wrap.end_markers.checked_add().is_none());
        assert_eq!(wrap.end_markers.visible(64), 64);
        assert!(wrap.end_markers.remove());
        assert_eq!(wrap.end_markers.raw(), u32::MAX - 1);
        assert_eq!(source.xml(), "<a/>");
        assert_eq!(source.refs[0].destination, EmbeddedTarget::Part("example.xml".into()));
        assert_eq!(glow.color, Glow::default().color);
        assert_eq!(glow.sanitized().falloff.radius, crate::effects::MAX_GLOW);
    }

    #[cfg(not(feature = "reader-schema"))]
    #[test]
    fn equation_routes_keep_saved_scalar_offsets() {
        let caret = round_trip::<crate::math_edit::MathPos>(r#"{"path":[[2,1],[1,0]],"off":3}"#);
        assert_eq!((caret.argument.path, caret.off), (vec![(2, 1), (1, 0)], 3));
    }
}
