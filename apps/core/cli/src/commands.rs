mod assembly;
mod audit;
mod batch;
mod check;
mod edit;
mod engine;
mod info;
mod render;

use crate::{Error, automation, print_line};

const HELP: &str = "Skaf standalone CLI

Usage:
  skaf-cli info <file.pdf> [--password PW]
  skaf-cli text <file.pdf> [--page N] [--password PW]
  skaf-cli render <file.pdf> --page N --out FILE [--dpi N] [--password PW]
  skaf-cli edit <file.pdf> --out FILE [--rotate PAGES:DEGREES] [--move FROM:TO]
      [--delete PAGES] [--insert-blank PAGE] [--title TITLE] [--author NAME] [--full] [--password PW]
  skaf-cli combine <files...> --out FILE
  skaf-cli extract <file.pdf> --pages PAGES --out FILE [--password PW]
  skaf-cli split <file.pdf> (--every N | --before PAGES) [--out-dir DIR] [--password PW]
  skaf-cli check <files or directories...> [--dpi DPI] [--timeout SECONDS] [--json FILE]
  skaf-cli audit <file.pdf> [--password PW]
  skaf-cli batch <files or directories...> --steps STEPS --out-dir DIR
      [--recursive] [--root DIR] [--dry-run] [--stop-on-error] [--log FILE]
      [--ppi N] [--quality N] [--dpi N] [--language NAME] [--ocr-all-pages]
  skaf-cli tools
  skaf-cli tools --engine --root DIR [--write-root DIR]
  skaf-cli run --engine TOOL --root DIR [--write-root DIR]  (JSON on stdin)
  skaf-cli run TOOL [key=value ...] [--root DIR] [--out FILE]
  skaf-cli run --script FILE [--root DIR] [--report]
  skaf-cli --help
  skaf-cli --version

Use --password to open protected PDFs with supported commands. PDF permissions
still apply. Batch supports PDF optimization and basic image conversion.
Use tools to list the available automation operations.";

pub(crate) fn dispatch(args: &[String]) -> Result<(), Error> {
    let (command, options) = match args.split_first() {
        Some((command, options)) => (command.as_str(), options),
        None => return print_line(format_args!("{HELP}")),
    };
    if matches!(command, "--help" | "-h" | "help")
        || matches!(options.first().map(String::as_str), Some("--help" | "-h"))
    {
        return print_line(format_args!("{HELP}"));
    }
    match command {
        "--version" => print_line(format_args!("skaf-cli {}", env!("CARGO_PKG_VERSION"))),
        "info" => info::run(options),
        "text" => render::text(options),
        "render" => render::render(options),
        "edit" => edit::run(options),
        "combine" => assembly::combine(options),
        "extract" => assembly::extract(options),
        "split" => assembly::split(options),
        "check" => check::run(options),
        "check-one" => check::one(options),
        "audit" => audit::run(options),
        "batch" => batch::run(options),
        "run" | "tools" if options.first().is_some_and(|flag| flag == "--engine") => {
            engine::execute(command, &options[1..])
        }
        "tools" => automation::tools(),
        "run" => automation::run(options),
        command => Err(format!("unknown command '{command}', see skaf-cli --help").into()),
    }
}
