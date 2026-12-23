//! A tool's result, as a command prints it.

use crate::failure::Failed;
use crate::wire::{Block, CallResult};

/// The structured JSON just as the service wrote it, or the text when there is none.
pub fn print(result: CallResult) -> Result<String, Failed> {
    match result.result_type.as_deref() {
        None | Some("complete") => {}
        Some("input_required") => {
            let asked = result.input_requests;
            return Err(Failed::Asked(
                asked.map_or_else(String::new, |asked| asked.get().to_owned()),
            ));
        }
        Some(other) => return Err(Failed::UnknownResult(other.to_owned())),
    }
    let blocks = result.content.unwrap_or_default();
    let shown: String = blocks.iter().map(block).collect();
    let structured = result
        .structured_content
        .map(|data| format!("{}\n", data.get()));
    if result.is_error == Some(true) {
        let said = if shown.is_empty() {
            structured.filter(|data| data != "null\n")
        } else {
            Some(shown)
        };
        return Err(Failed::Tool(
            said.map(|said| said.trim_end().to_owned())
                .unwrap_or_else(|| "the tool failed and didn't say why".to_owned()),
        ));
    }
    Ok(structured.unwrap_or(shown))
}

fn block(block: &Block) -> String {
    let resource = block.resource.as_ref();
    let text = match block.kind.as_str() {
        "text" => block.text.as_deref(),
        "resource" => resource.and_then(|own| own.text.as_deref()),
        _ => None,
    };
    if let Some(text) = text {
        return format!("{}\n", text.trim_end_matches('\n'));
    }
    let name = block.name.as_deref();
    let uri = block.uri.as_deref();
    let uri = uri.or_else(|| resource?.uri.as_deref());
    let mime = block.mime_type.as_deref();
    let mime = mime.or_else(|| resource?.mime_type.as_deref());
    let about: Vec<&str> = [name, uri, mime].into_iter().flatten().collect();
    if block.kind == "resource_link" {
        format!("{}\n", about.join(" "))
    } else {
        format!("not shown: {} {}\n", block.kind, about.join(" "))
    }
}
