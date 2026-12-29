use serde_json::json;

use crate::automation::protection::ReaderOperation;
use crate::pdf::audit::findings;
use crate::{Error, pdf, print_line};

pub(super) fn run(args: &[String]) -> Result<(), Error> {
    let mut input = None;
    let mut password = None;
    let mut arguments = args.iter().map(String::as_str);
    while let Some(arg) = arguments.next() {
        match arg {
            "--password" => {
                password.get_or_insert(
                    arguments
                        .next()
                        .filter(|value| !value.starts_with("--"))
                        .ok_or_else(|| "audit: --password requires a value".to_owned())?,
                );
            }
            flag if flag.starts_with('-') => {
                return Err(format!("audit: unknown option {flag:?}").into());
            }
            path if input.is_none() => input = Some(path),
            path => return Err(format!("audit: unexpected argument {path:?}").into()),
        }
    }
    let input = input.ok_or("audit: missing input PDF".to_owned())?;
    let pdf = pdf::open_pdf(input, password)?;
    pdf.require(ReaderOperation::Owner)?;
    let findings = findings(&pdf.document)?;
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
