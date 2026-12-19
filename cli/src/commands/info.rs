use serde_json::json;

use crate::pdf::Summary;
use crate::{Error, pdf, print_line};

pub(super) fn run(args: &[String]) -> Result<(), Error> {
    let mut arguments = args.iter().map(String::as_str);
    let mut path = None;
    while let Some(argument) = arguments.next() {
        match argument {
            "--password" => {
                arguments
                    .next()
                    .filter(|value| !value.starts_with("--"))
                    .ok_or_else(|| "info: --password needs a value".to_owned())?;
            }
            option if option.starts_with("--") => {
                return Err(format!("info: unknown option {option}").into());
            }
            value => {
                path.get_or_insert(value);
            }
        }
    }
    let path = path.ok_or_else(|| "info: missing file".to_owned())?;
    let (bytes, mut document) = pdf::read_document(path)?;
    let laid_out_on_open = crate::automation::forms::layout_xdp(&mut document);
    let mut report = Summary::inspect(&document, path, bytes.len())?;
    if laid_out_on_open {
        report["acroform_fields"] = json!(0);
    }

    let output = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
    print_line(format_args!("{output}"))
}
