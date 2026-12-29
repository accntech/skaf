use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::io::{BufRead, Read as _, Write};

use crate::tools::Tools;

pub const MAX_REQUEST: u64 = 128 << 10;
const SUPPORTED: &[&str] = &["2025-11-25", "2025-06-18"];

#[derive(PartialEq, Eq, Default)]
enum State {
    #[default]
    New,
    Starting,
    Ready,
}

pub fn serve(mut input: impl BufRead, mut output: impl Write, tools: &Tools) -> Result<()> {
    let mut state = State::New;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut input)
            .take(MAX_REQUEST + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        ensure!(read as u64 <= MAX_REQUEST, "MCP request exceeds 128 KiB.");
        let response = match serde_json::from_slice::<Value>(&line) {
            Ok(request) => dispatch(&mut state, &request, tools),
            Err(_) => Some(error(&Value::Null, -32700, "Invalid JSON.")),
        };
        if let Some(response) = response {
            serde_json::to_writer(&mut output, &response)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
    Ok(())
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn dispatch(state: &mut State, request: &Value, tools: &Tools) -> Option<Value> {
    let no_id = Value::Null;
    let id = request.get("id");
    let Some(method) = request["method"]
        .as_str()
        .filter(|_| request["jsonrpc"] == "2.0")
    else {
        return Some(error(&no_id, -32600, "Invalid JSON-RPC request."));
    };
    let Some(id) = id else {
        if method == "notifications/initialized" && *state == State::Starting {
            *state = State::Ready;
        }
        return None;
    };
    if !id.is_string() && id.as_i64().is_none() && id.as_u64().is_none() {
        return Some(error(
            &no_id,
            -32600,
            "A request ID must be a string or integer.",
        ));
    }
    let params = &request["params"];
    let result = match method {
        "ping" => json!({}),
        "initialize" if *state == State::New => {
            let Some(requested) = params["protocolVersion"].as_str() else {
                return Some(error(id, -32602, "Expected a protocol version."));
            };
            let version = if SUPPORTED.contains(&requested) {
                requested
            } else {
                SUPPORTED[0]
            };
            *state = State::Starting;
            json!({
                "protocolVersion":version,
                "capabilities":{"tools":{}},
                "serverInfo":{"name":"skaf-mcp","version":env!("CARGO_PKG_VERSION")}
            })
        }
        "initialize" => return Some(error(id, -32600, "The session has already initialized.")),
        _ if *state != State::Ready => {
            return Some(error(id, -32002, "Initialize the session first."));
        }
        "tools/list" => json!({"tools":tools.list()}),
        "tools/call" => {
            let Some(name) = params["name"].as_str() else {
                return Some(error(id, -32602, "Expected a tool name."));
            };
            match tools.call(name, &params["arguments"]) {
                Ok(result) => {
                    json!({"content":[{"type":"text","text":result.to_string()}],"structuredContent":result})
                }
                Err(error) => {
                    json!({"content":[{"type":"text","text":error.to_string()}],"isError":true})
                }
            }
        }
        _ => return Some(error(id, -32601, "Unknown method.")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Folder;

    #[test]
    fn creates_and_inspects_a_pdf_over_stdio() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let tools = Tools {
            desktop: None,
            read: Folder::open(folder.path())?,
            write: Some(Folder::open(folder.path())?),
        };
        let input = b"{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"tools/list\"}\n\
{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-25\"}}\n\
{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\
{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"pdf_create\",\"arguments\":{\"path\":\"sample.pdf\"}}}\n\
{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"pdf_info\",\"arguments\":{\"path\":\"sample.pdf\"}}}\n";
        let mut output = Vec::new();
        serve(input.as_slice(), &mut output, &tools)?;
        let responses = String::from_utf8(output)?
            .lines()
            .map(serde_json::from_str::<Value>)
            .collect::<serde_json::Result<Vec<_>>>()?;
        assert_eq!(responses.len(), 4);
        assert_eq!(responses[0]["error"]["code"], -32002);
        assert_eq!(responses[1]["result"]["protocolVersion"], SUPPORTED[0]);
        assert_eq!(
            responses[2]["result"]["structuredContent"]["path"],
            "sample.pdf"
        );
        assert_eq!(responses[3]["result"]["structuredContent"]["pages"], 1);
        Ok(())
    }
}
