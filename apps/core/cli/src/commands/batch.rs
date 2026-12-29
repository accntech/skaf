use crate::{Error, pdf::batch::report, print_line};

pub(super) fn run(args: &[String]) -> Result<(), Error> {
    let report = report(args, None)?;
    print_line(format_args!("{report:#}"))?;
    if report["failed"].as_u64().is_some_and(|failed| failed > 0) {
        return Err("batch: check the JSON report for failed files"
            .to_owned()
            .into());
    }
    Ok(())
}
