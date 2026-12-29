use anyhow::{Context, Result, ensure};
use std::io::{self, Read};

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    // The standalone CLI adapter uses exactly the same registry, folder
    // capabilities and dispatch path as an initialized local MCP connection.
    if args.next_if(|arg| arg == "--list").is_some() {
        let tools = skaf_mcp::folders(args)?;
        serde_json::to_writer(io::stdout().lock(), &tools.list())?;
        return Ok(());
    }
    if args.next_if(|arg| arg == "--call").is_some() {
        let name = args
            .next()
            .and_then(|v| v.into_string().ok())
            .context("Supply a command name.")?;
        let tools = skaf_mcp::folders(args)?;
        let mut input = Vec::new();
        io::stdin()
            .lock()
            .take(skaf_mcp::MAX_REQUEST + 1)
            .read_to_end(&mut input)?;
        ensure!(
            input.len() as u64 <= skaf_mcp::MAX_REQUEST,
            "Request exceeds 128 KiB."
        );
        let result = tools.call(&name, &serde_json::from_slice(&input)?)?;
        serde_json::to_writer(io::stdout().lock(), &result)?;
        return Ok(());
    }
    skaf_mcp::serve(skaf_mcp::folders(args)?, None)
}
