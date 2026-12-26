use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

use super::{output, write};

mod cjk;
mod hindi;
mod math;
mod symbols;

#[derive(clap::Subcommand)]
pub(super) enum Model {
    /// Generate CJK numbering tables from the W3C CSS Counter Styles specification.
    CjkSymbols { specification: PathBuf },
    /// Generate Hindi number names from the CLDR 48 Hindi RBNF XML.
    HindiNumbers { cldr_xml: PathBuf },
    /// Generate math keyword and function tables from Unicode Technical Note 28.
    MathKeywords { unicode_math_pdf: PathBuf },
    /// Generate symbol-font mappings from Adobe Symbol and Unicode N4384.
    SymbolFonts {
        adobe_symbol_txt: PathBuf,
        unicode_dingbats_pdf: PathBuf,
    },
}

impl Model {
    pub(super) fn run(self, root: &Path, check: bool) -> Result<()> {
        let source = root.join("crates/docs-model/src");
        match self {
            Self::CjkSymbols { specification } => {
                let document = fs::read_to_string(&specification)
                    .with_context(|| format!("Read {}", specification.display()))?;
                let data = cjk::generate(&document)?;
                write(&source.join("cjk_symbol_data.rs"), data.as_bytes(), check)?;
            }
            Self::HindiNumbers { cldr_xml } => {
                let data = checked_source(&cldr_xml, hindi::DIGEST, hindi::SOURCE)?;
                let data = hindi::generate(std::str::from_utf8(&data)?)?;
                write(&source.join("number_hindi_data.rs"), data.as_bytes(), check)?;
            }
            Self::MathKeywords { unicode_math_pdf } => {
                let layout = pdf_layout(&unicode_math_pdf, math::DIGEST, math::SOURCE)?;
                let policy_path = root.join("crates/docs-model/tools/math-keywords.txt");
                let policy = fs::read_to_string(&policy_path)
                    .with_context(|| format!("Read {}", policy_path.display()))?;
                let (keywords, functions) = math::generate(&layout, &policy)?;
                write(
                    &source.join("math_keyword_data.rs"),
                    keywords.as_bytes(),
                    check,
                )?;
                write(
                    &source.join("math_function_data.rs"),
                    functions.as_bytes(),
                    check,
                )?;
            }
            Self::SymbolFonts {
                adobe_symbol_txt,
                unicode_dingbats_pdf,
            } => {
                let adobe = checked_source(
                    &adobe_symbol_txt,
                    symbols::SYMBOL_DIGEST,
                    symbols::SOURCE_SYMBOL,
                )?;
                ensure!(adobe.is_ascii(), "Adobe Symbol mapping must be ASCII");
                let layout = pdf_layout(
                    &unicode_dingbats_pdf,
                    symbols::DINGS_DIGEST,
                    symbols::SOURCE_DINGS,
                )?;
                let data = symbols::generate(std::str::from_utf8(&adobe)?, &layout)?;
                write(&source.join("symbol_data.rs"), data.as_bytes(), check)?;
            }
        }
        Ok(())
    }
}

fn checked_source(path: &Path, digest: &str, url: &str) -> Result<Vec<u8>> {
    let data = fs::read(path).with_context(|| format!("Read {}", path.display()))?;
    ensure!(
        format!("{:x}", Sha256::digest(&data)) == digest,
        "{} does not match the published source at {url}",
        path.display()
    );
    Ok(data)
}

fn pdf_layout(path: &Path, digest: &str, url: &str) -> Result<String> {
    checked_source(path, digest, url)?;
    let path = path
        .canonicalize()
        .with_context(|| format!("Resolve {}", path.display()))?;
    output(Command::new("pdftotext").arg("-layout").arg(&path).arg("-")).with_context(|| {
        format!(
            "Extract text from {} with Poppler's pdftotext",
            path.display()
        )
    })
}

fn scalar(code: &str) -> Result<u32> {
    let value =
        u32::from_str_radix(code, 16).with_context(|| format!("Invalid code point U+{code}"))?;
    ensure!(char::from_u32(value).is_some(), "Invalid scalar U+{code}");
    Ok(value)
}

fn rows(output: &mut String, items: &[String], width: usize) {
    for row in items.chunks(width) {
        writeln!(output, "    {},", row.join(", ")).expect("writing to a string cannot fail");
    }
}
