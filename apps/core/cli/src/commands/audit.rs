use serde_json::json;

use crate::pdf::audit::findings;
use crate::{Error, pdf, print_line};

pub(super) fn run(args: &[String]) -> Result<(), Error> {
    let mut input = None;
    let mut arguments = args.iter();
    while let Some(arg) = arguments.next() {
        match arg.as_str() {
            "--password" => {
                arguments
                    .next()
                    .ok_or_else(|| "audit: --password requires a value".to_owned())?;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("audit: unknown option {flag:?}").into());
            }
            path if input.is_none() => input = Some(path),
            path => return Err(format!("audit: unexpected argument {path:?}").into()),
        }
    }
    let input = input.ok_or("audit: missing input PDF".to_owned())?;
    let (_, document) = pdf::read_document(input)?;
    let findings = findings(&document)?;
    let count = findings.len();
    print_line(format_args!(
        "{}",
        json!({"file": input, "count": count, "findings": findings})
    ))?;
    if count == 0 {
        Ok(())
    } else {
        Err(format!("audit: {count} faux redaction(s) found").into())
    }
}
