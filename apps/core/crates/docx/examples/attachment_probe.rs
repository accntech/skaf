fn main() {
    for path in std::env::args_os().skip(1) {
        let bytes = std::fs::read(path).unwrap();
        match docx::read(&bytes) {
            Ok(document) => {
                let tables = document.body.iter().filter(|block| block.as_table().is_some()).count();
                println!("Opened {} body blocks, {tables} tables, {} story parts", document.body.len(), document.parts.len());
                match docx::write(&document) {
                    Ok(output) => match docx::read(&output) {
                        Ok(reopened) => println!("Saved and reopened {} body blocks; same body = {}", reopened.body.len(), reopened.body == document.body),
                        Err(error) => println!("Reopen failed: {error}"),
                    },
                    Err(error) => println!("Save failed: {error}"),
                }
            }
            Err(error) => println!(
                "{error}; read-only preview: {}",
                docx::read_copy_preview(&bytes, &docx::ReadOptions::default()).is_some(),
            ),
        }
    }
}
