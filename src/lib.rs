mod args;
mod failure;
mod help;
mod mirror;
mod output;
mod schema;
mod settings;
mod wire;

use args::{Mistake, Parsed};
use dekopon_provider_sdk::provider::{
    Capability, Http, Proposal, Provider, Settings, Stdout, Usage, stdin,
};
use dekopon_provider_sdk::{EffectKind, RiskLevel, SecretDrn, SecretUseProposal};
use failure::{Failed, McpError, Refusal};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use settings::McpSettings;
use std::io::{Read, Write};
use wire::Connection;

pub struct McpProvider;

pub struct Call;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CallInput {
    /// A service the operator set up; left out, the call lists them
    pub server: Option<String>,
    /// The words after it: one of its tools and that tool's flags, or `--search` and words
    #[serde(default)]
    pub words: Vec<String>,
}

const NEXT: &str = "\
Start with `mcp`: it lists the services an operator set up, which this page can't.
  mcp                              the services, one line each
  mcp SERVER                       its tools, one line each: read, write, or ? when it doesn't say
  mcp SERVER --search WORDS        the tools that match, best first
  mcp SERVER TOOL --help           one tool's arguments, choices and defaults
  mcp SERVER TOOL [flags]          calls it and prints its JSON, or its text when it has none

A tool's flags carry the service's own names:
  --state open                     text, numbers, true/false; a true/false flag alone means true
  --labels bug,docs                a list, or the flag again for each
  --filters column=status,op=eq    an object, or a list of them with the flag again for each
  --args '{\"state\":\"open\"}'        everything at once as JSON, sent unchecked; --args - reads stdin
  --title=--draft                  = for a value that looks like a flag; --help alone is always help
A tool with one required argument also takes it as a bare word.
A service that needs a login shows it in `mcp`, as `mcp --secret DRN SERVER`. The flag goes first.

Cost: every use of a service reads its tool list again, so 1 or 2 requests, or 4 or 5 to an older
service. Read one tool's help rather than the whole list, and cut a big result with jq:
  mcp SERVER TOOL | jq '.items[:5]'
Exit 2: the words are wrong and nothing was called. Exit 1: the tool or the service failed.
Exit 75: busy or rate limited; stderr gives the wait when the service named one.
Exit 5: it may have taken effect. Check before sending it again.
Exit 124: time ran out and nothing was called.
A failed call is never sent again by itself.";

#[derive(clap::Parser)]
#[command(
    name = "mcp",
    version,
    about = "Use any MCP service an operator set up, as a command",
    after_help = NEXT
)]
pub struct Args {
    /// The name of a login for the broker to add; it comes before the service
    #[arg(long, value_name = "DRN")]
    secret: Option<SecretDrn>,
    /// A service; left out, `mcp` lists them
    server: Option<String>,
    /// One of its tools and that tool's flags, or --search WORDS
    #[arg(
        value_name = "TOOL [FLAGS]",
        trailing_var_arg = true,
        allow_hyphen_values = true
    )]
    words: Vec<String>,
}

impl Provider for McpProvider {
    const ID: &'static str = "mcp";
    const COMMAND_WORDS: &'static [&'static str] = &["mcp"];
    const DESCRIPTION: &'static str = "Turns any MCP service into a command, with its tools, help and checked arguments read from the service itself";
    type Args = Args;
    type Capabilities = (Call,);

    fn propose(
        Args {
            secret,
            server,
            words,
        }: Self::Args,
        _stdin_piped: bool,
    ) -> Result<Proposal<Self>, Usage> {
        let proposal = Proposal::to::<Call>(CallInput { server, words });
        Ok(match secret {
            Some(secret) => proposal.with_secret_use(SecretUseProposal::HttpBearer { secret }),
            None => proposal,
        })
    }
}

impl Capability for Call {
    type Provider = McpProvider;
    const NAME: &'static str = "call";
    const DESCRIPTION: &'static str =
        "Lists MCP services and their tools, and calls a tool, which may write";
    const EFFECT: EffectKind = EffectKind::ExternalWrite;
    const RISK: RiskLevel = RiskLevel::High;
    type Input = CallInput;
    type Needs = (Http, Settings<McpSettings>);
    type Error = McpError;

    fn run(
        input: Self::Input,
        (http, settings): Self::Needs,
        out: &mut Stdout,
    ) -> Result<(), Self::Error> {
        let page = answer(&http, &settings.into_inner(), &input)?;
        out.write_all(page.as_bytes()).map_err(McpError::Stdout)
    }
}

fn answer(http: &Http, settings: &McpSettings, input: &CallInput) -> Result<String, McpError> {
    let Some(wanted) = &input.server else {
        return Ok(help::services(&settings.servers));
    };
    let names: Vec<&str> = settings.servers.keys().map(String::as_str).collect();
    let found = schema::find(wanted, &names).and_then(|name| settings.servers.get_key_value(name));
    let Some((name, service)) = found else {
        return Err(McpError::Refused(Refusal::NoService {
            wanted: wanted.clone(),
            near: schema::nearest(wanted, &names),
        }));
    };
    let command = service.command(name);
    let ask = Ask::read(&command, &input.words).map_err(McpError::Refused)?;
    let (connection, list) = Connection::open(http, service).map_err(|fault| McpError::NoList {
        service: name.to_owned(),
        tool_requested: matches!(ask, Ask::Tool { .. }),
        fault,
    })?;
    match ask {
        Ask::List => Ok(help::tools(name, &command, &list)),
        Ask::Search(words) => Ok(help::search(name, &command, &list, &words)),
        Ask::Tool { tool, words } => use_tool(connection, list, name, command, tool, words),
    }
}

/// What the words after a service's name ask for.
enum Ask<'a> {
    List,
    Search(String),
    Tool { tool: &'a str, words: &'a [String] },
}

impl<'a> Ask<'a> {
    fn read(command: &str, words: &'a [String]) -> Result<Self, Refusal> {
        let Some((first, rest)) = words.split_first() else {
            return Ok(Self::List);
        };
        let inline = first.strip_prefix("--search=");
        match first.as_str() {
            _ if first == "--search" || inline.is_some() => {
                let words: Vec<&str> = inline
                    .into_iter()
                    .chain(rest.iter().map(String::as_str))
                    .collect();
                let words = words.join(" ");
                if words.trim().is_empty() {
                    return Err(Refusal::EmptySearch {
                        command: command.to_owned(),
                    });
                }
                Ok(Self::Search(words))
            }
            flag if flag.starts_with('-') => Err(Refusal::NoServiceFlag {
                command: command.to_owned(),
                flag: flag.to_owned(),
            }),
            tool => Ok(Self::Tool { tool, words: rest }),
        }
    }
}

fn use_tool(
    connection: Connection<'_>,
    mut listing: wire::Listing,
    name: &str,
    command: String,
    wanted: &str,
    words: &[String],
) -> Result<String, McpError> {
    if let Some(at) = listing
        .left_out
        .iter()
        .position(|(tool, _)| tool.name == wanted)
    {
        let (tool, fault) = listing.left_out.swap_remove(at);
        return Err(McpError::Refused(Refusal::LeftOut {
            tool: tool.name,
            fault,
        }));
    }
    let names: Vec<&str> = listing
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect();
    let found = schema::find(wanted, &names)
        .and_then(|found| listing.tools.iter().find(|tool| tool.name == found));
    let Some(tool) = found else {
        return Err(McpError::Refused(Refusal::NoTool {
            service: name.to_owned(),
            command,
            wanted: wanted.to_owned(),
            near: schema::nearest(wanted, &names),
        }));
    };
    let parsed = args::parse(&tool.input_schema, words, piped).map_err(|mistakes| {
        McpError::Refused(Refusal::Words {
            command: command.clone(),
            tool: tool.name.clone(),
            mistakes,
        })
    })?;
    let arguments = match parsed {
        Parsed::Help => return Ok(help::tool(&command, tool)),
        Parsed::Call(arguments) => arguments,
    };
    let result = connection.call(tool, arguments).map_err(Failed::Fault);
    result
        .and_then(output::print)
        .map_err(|failed| McpError::Call {
            service: name.to_owned(),
            command,
            tool: tool.name.as_str().into(),
            failed,
        })
}

fn piped() -> Result<String, Mistake> {
    let mut body = String::new();
    let mut input = stdin().ok_or(Mistake::NothingPiped)?;
    input.read_to_string(&mut body).map_err(Mistake::Stdin)?;
    Ok(body)
}

dekopon_provider_sdk::skills!("mcp/SKILL.md");

#[allow(unsafe_code)]
mod export {
    dekopon_provider_sdk::export!(super::McpProvider);
}

#[cfg(test)]
mod roundtrip;
