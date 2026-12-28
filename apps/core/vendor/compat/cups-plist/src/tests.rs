use super::*;

#[test]
fn printer_collection_keeps_repeated_dimensions_in_order() -> Result<()> {
    let value = parse_xml(br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Tests</key><array><dict>
<key>Successful</key><true/>
<key>Dimensions</key><dict>
<key>x-dimension</key><integer>21000</integer>
<key>x-dimension</key><integer>-20</integer>
<key>stock</key><string>Coated &amp; textured</string>
</dict></dict></array></dict></plist>"#)?;
    let expected = Value::Dict(vec![
        ("x-dimension".into(), Value::Integer(21000)),
        ("x-dimension".into(), Value::Integer(-20)),
        ("stock".into(), Value::String("Coated & textured".into())),
    ]);
    let test = value
        .get("Tests")
        .and_then(Value::as_array)
        .and_then(|items| items.first());
    assert_eq!(
        test.and_then(|item| item.get("Successful")),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        test.and_then(|item| item.get("Dimensions")),
        Some(&expected)
    );
    assert_eq!(
        expected.get("x-dimension").and_then(Value::as_int),
        Some(21000)
    );
    Ok(())
}

#[test]
fn valid_values_and_text_segments() -> Result<()> {
    let xml = b"<array><?cups metadata?><string>A\r\nB<![CDATA[&\r]]><!-- note -->&#13;</string><array/><dict/><data> Z g == </data><data>Zg</data><real>-1.5</real><integer>0xFF</integer><date> today </date><false></false></array>";
    assert_eq!(
        parse_xml(xml)?,
        Value::Array(vec![
            Value::String("A\nB&\n\r".into()),
            Value::Array(vec![]),
            Value::Dict(vec![]),
            Value::Data(vec![102]),
            Value::Data(vec![102]),
            Value::Real(-1.5),
            Value::Integer(255),
            Value::Date(DateValue::Text("today".into())),
            Value::Bool(false),
        ]),
    );
    for big_endian in [false, true] {
        let mut encoded = if big_endian {
            vec![0xfe, 0xff]
        } else {
            vec![0xff, 0xfe]
        };
        for unit in "<string>仮の名前</string>".encode_utf16() {
            encoded.extend(if big_endian {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            });
        }
        assert_eq!(parse_xml(&encoded)?.as_str(), Some("仮の名前"));
        encoded.pop();
        assert!(parse_xml(&encoded).is_err());
    }
    Ok(())
}

#[test]
fn malformed_or_excessive_input_is_refused() {
    for xml in [
        "<dict><key>stock</key></dict>",
        "<string><array/></string>",
        "<false>yes</false>",
        "<array></dict>",
        "<plist><true/><false/></plist>",
        "<true/><false/>",
        "<integer>0x-2</integer>",
        "<integer>170141183460469231731687303715884105728</integer>",
        "<real>NaN</real>",
        "<data>_w=</data>",
        "<!DOCTYPE plist [<!ENTITY test 'value'>]><plist><string>&test;</string></plist>",
    ] {
        assert!(parse_xml(xml.as_bytes()).is_err(), "{xml}");
    }
    let nested = format!(
        "{}<true/>{}",
        "<array>".repeat(MAX_DEPTH + 1),
        "</array>".repeat(MAX_DEPTH + 1)
    );
    let wide = format!("<array>{}</array>", "<true/>".repeat(MAX_VALUES));
    let noisy = format!("<string>{}</string>", "<!---->".repeat(MAX_EVENTS));
    for xml in [nested, wide, noisy] {
        assert!(parse_xml(xml.as_bytes()).is_err());
    }
}
