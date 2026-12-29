use std::collections::{BTreeSet, HashMap};
use std::io::{self, Write};
use std::path::Path;

use lopdf::Document;
use tempfile::NamedTempFile;

use crate::automation::protection::ReaderOperation;
use crate::pdf::assembly::{Assembly, page_numbers, positive_number, subset};
use crate::{Error, pdf, print_line};

const MAX_COMBINE_INPUT: usize = 512 * 1024 * 1024;

pub(super) fn combine(args: &[String]) -> Result<(), Error> {
    let options = Arguments::parse(args, &["--out"])?;
    if options.inputs.len() < 2 {
        return Err("combine needs at least two input PDFs".to_owned().into());
    }
    let output = Path::new(options.required("--out")?);
    let mut result = Assembly::new();
    let mut total_bytes = 0usize;
    for input in options.inputs {
        let (bytes, document) = pdf::read_document(input)?;
        total_bytes = total_bytes
            .checked_add(bytes.len())
            .filter(|size| *size <= MAX_COMBINE_INPUT)
            .ok_or("combined input exceeds 512 MiB".to_owned())?;
        drop(bytes);
        let pages: Vec<_> = document.get_pages().keys().copied().collect();
        let first = result.add_pages(&document, &pages)?;
        if let Some(page) = first {
            result.add_bookmark(stem(Path::new(input)).to_owned(), page);
        }
    }
    result.finish().and_then(|doc| write_pdf(doc, output))?;
    Ok(())
}

pub(super) fn extract(args: &[String]) -> Result<(), Error> {
    let options = Arguments::parse(args, &["--pages", "--out", "--password"])?;
    let input = options.single_input()?;
    let output = Path::new(options.required("--out")?);
    if pdf::same_output(Path::new(input), output)? {
        return Err("extract: output would replace the input PDF"
            .to_owned()
            .into());
    }
    let pdf = pdf::open_pdf(input, options.get("--password"))?;
    pdf.require(ReaderOperation::ExtractPages)?;
    let document = pdf.document;
    let count = document.get_pages().len() as u32;
    let pages = page_numbers(options.required("--pages")?, Some(count))?;
    write_pdf(subset(&document, &pages)?, output)?;
    Ok(())
}

pub(super) fn split(args: &[String]) -> Result<(), Error> {
    let options = Arguments::parse(args, &["--every", "--before", "--out-dir", "--password"])?;
    let (repeating, boundaries) = match (options.get("--every"), options.get("--before")) {
        (Some(value), None) => (Some(positive_number(value)?), Vec::new()),
        (None, Some(value)) => (None, page_numbers(value, None)?),
        _ => {
            return Err("split requires either --every or --before"
                .to_owned()
                .into());
        }
    };
    let input = options.single_input()?;
    let pdf = pdf::open_pdf(input, options.get("--password"))?;
    pdf.require(ReaderOperation::ExtractPages)?;
    let document = pdf.document;
    let count = document.get_pages().len() as u32;
    if count == 0 {
        return Err("the input PDF has no pages".to_owned().into());
    }
    let mut start_pages = BTreeSet::from([1, count + 1]);
    if let Some(every) = repeating {
        start_pages.extend((1..=count).step_by(every as usize));
    } else {
        start_pages.extend(boundaries.into_iter().filter(|page| *page <= count));
    }
    let starts: Vec<_> = start_pages.into_iter().collect();
    let directory = Path::new(options.get("--out-dir").unwrap_or("."));
    std::fs::create_dir_all(directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    let source_name = stem(Path::new(input));
    let mut staged = Vec::new();
    for range in starts.windows(2) {
        let first = range[0];
        let last = range[1] - 1;
        let suffix = if first == last {
            first.to_string()
        } else {
            format!("{first}-{last}")
        };
        let output = directory.join(format!("{source_name}-p{suffix}.pdf"));
        let pages: Vec<_> = (first..=last).collect();
        staged.push((
            stage_pdf(subset(&document, &pages)?, &output)?.into_temp_path(),
            output,
        ));
    }
    for (_, output) in &staged {
        match output.metadata() {
            Ok(metadata) if !metadata.is_file() => {
                return Err(format!("{} is not a regular file", output.display()).into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", output.display()).into()),
        }
    }
    // Do not report a successful split until all parts have been committed.
    let mut names = Vec::with_capacity(staged.len());
    for (temporary, output) in staged {
        temporary
            .persist(&output)
            .map_err(|error| format!("{}: {error}", output.display()))?;
        names.push(output);
    }
    for output in names {
        print_line(format_args!("{}", output.display()))?;
    }
    Ok(())
}

fn stem(path: &Path) -> &str {
    path.file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("document")
}

fn stage_pdf(mut pdf: Document, output: &Path) -> Result<NamedTempFile, String> {
    let directory = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = NamedTempFile::new_in(directory)
        .map_err(|error| format!("{}: {error}", output.display()))?;
    pdf.save_to(temporary.as_file_mut())
        .and_then(|()| temporary.as_file_mut().flush())
        .map_err(|error| format!("{}: {error}", output.display()))?;
    Ok(temporary)
}

fn write_pdf(pdf: Document, output: &Path) -> Result<(), String> {
    stage_pdf(pdf, output)?
        .persist(output)
        .map(|_| ())
        .map_err(|error| format!("{}: {error}", output.display()))
}

struct Arguments<'a> {
    inputs: Vec<&'a str>,
    options: HashMap<&'a str, &'a str>,
}

impl<'a> Arguments<'a> {
    fn parse(raw: &'a [String], known: &[&str]) -> Result<Self, String> {
        let mut inputs = Vec::new();
        let mut options = HashMap::new();
        let mut items = raw.iter().map(String::as_str);
        while let Some(item) = items.next() {
            if item.starts_with('-') {
                if !known.contains(&item) {
                    return Err(format!("unknown option {item:?}"));
                }
                let value = items
                    .next()
                    .filter(|value| !known.contains(value))
                    .ok_or_else(|| format!("{item} requires a value"))?;
                options.entry(item).or_insert(value);
            } else {
                inputs.push(item);
            }
        }
        Ok(Self { inputs, options })
    }

    fn get(&self, flag: &str) -> Option<&'a str> {
        self.options.get(flag).copied()
    }

    fn required(&self, flag: &str) -> Result<&'a str, String> {
        self.get(flag).ok_or_else(|| format!("{flag} is required"))
    }

    fn single_input(&self) -> Result<&'a str, String> {
        match self.inputs.as_slice() {
            [input] => Ok(input),
            _ => Err("expected one input PDF".to_owned()),
        }
    }
}
