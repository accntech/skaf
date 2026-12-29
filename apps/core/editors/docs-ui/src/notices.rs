//! Translate Docs command failures before the window adds recovery guidance.
pub(super) fn word_error_message(error: skaf_docs::CmdError) -> String {
    match error {
        skaf_docs::CmdError::Failed(message) | skaf_docs::CmdError::Params(message) => message,
        skaf_docs::CmdError::ClipboardEmpty => "The clipboard is empty.".into(),
        skaf_docs::CmdError::Disabled(message) => strip_command_prefix(message),
        skaf_docs::CmdError::Unknown(id) => format!("Unknown action `{id}`."),
    }
}

fn strip_command_prefix(message: String) -> String {
    if let Some((prefix, rest)) = message.split_once(": ")
        && prefix.contains('.')
        && prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return rest.to_owned();
    }
    message
}

#[cfg(test)]
mod tests {
    use super::word_error_message;
    #[test]
    fn word_error_messages_omit_internal_prefixes() {
        assert_eq!(
            word_error_message(skaf_docs::CmdError::Params(
                "This page number is part of a complex header or footer.".into()
            )),
            "This page number is part of a complex header or footer."
        );
        assert_eq!(
            word_error_message(skaf_docs::CmdError::Disabled(
                "edit.spike: nothing is selected".into()
            )),
            "nothing is selected"
        );
        assert_eq!(
            word_error_message(skaf_docs::CmdError::ClipboardEmpty),
            "The clipboard is empty."
        );
    }
}
