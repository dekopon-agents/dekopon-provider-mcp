use crate::args::Mistake;
use crate::mirror::HeaderFault;
use crate::schema::did_you_mean;
use crate::wire::Fault;
use dekopon_provider_sdk::provider::{Code, Failure};
use std::fmt;
use std::io;

/// Everything that ends a command early. Each message says what to do next.
#[derive(Debug)]
pub enum McpError {
    /// Refused here, before any tool was called.
    Refused(Refusal),
    /// The service gave no tool list.
    NoList {
        service: String,
        fault: Fault,
    },
    /// The tool was called, and this is how it went wrong.
    Call {
        service: String,
        tool: String,
        failed: Failed,
    },
    Stdout(io::Error),
}

#[derive(Debug)]
pub enum Refusal {
    NoService {
        wanted: String,
        near: Option<String>,
    },
    NoServiceFlag {
        service: String,
        flag: String,
    },
    EmptySearch {
        service: String,
    },
    NoTool {
        service: String,
        wanted: String,
        near: Option<String>,
    },
    LeftOut {
        tool: String,
        fault: HeaderFault,
    },
    Words {
        service: String,
        tool: String,
        mistakes: Vec<Mistake>,
    },
}

#[derive(Debug)]
pub enum Failed {
    /// The tool's own words.
    Tool(String),
    /// The questions the service asked instead of answering.
    Asked(String),
    UnknownResult(String),
    Fault(Fault),
}

impl fmt::Display for McpError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => refusal.fmt(out),
            Self::NoList { service, fault } => write!(out, "{service} {fault}"),
            Self::Call {
                service,
                tool,
                failed,
            } => match failed {
                Failed::Tool(said) => out.write_str(said),
                Failed::Fault(Fault::Rpc { error, .. }) => error.fmt(out),
                Failed::Asked(questions) => write!(
                    out,
                    "{tool} asked a question back, which this command can't answer: {questions}\n\
                     If one of its arguments can say it, give that: `mcp {service} {tool} --help`"
                ),
                Failed::UnknownResult(kind) => write!(
                    out,
                    "{service} answered {tool} with {kind:?}, a kind of result this command \
                     doesn't know. The call was sent once and may have taken effect"
                ),
                Failed::Fault(fault) => {
                    write!(out, "{service} {fault}")?;
                    if fault.may_have_run() {
                        write!(
                            out,
                            "\nThe call was sent once and may have taken effect. Check before \
                             sending it again"
                        )?;
                    }
                    Ok(())
                }
            },
            Self::Stdout(cause) => write!(out, "the result couldn't be written: {cause}"),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoService { wanted, near } => write!(
                out,
                "there is no service {wanted}{} `mcp` lists the services",
                did_you_mean("", near)
            ),
            Self::NoServiceFlag { service, flag } => write!(
                out,
                "`mcp {service}` has no {flag}. It takes a tool's name or --search WORDS; a \
                 tool's own flags follow its name"
            ),
            Self::EmptySearch { service } => write!(
                out,
                "--search wants words, as in `mcp {service} --search create issue`"
            ),
            Self::NoTool {
                service,
                wanted,
                near,
            } => write!(
                out,
                "{service} has no tool {wanted}{} `mcp {service}` lists its tools, \
                 `mcp {service} --search WORDS` finds one",
                did_you_mean("", near)
            ),
            Self::LeftOut { tool, fault } => write!(
                out,
                "{tool} can't be called: its definition breaks MCP's rules, and only the service \
                 can fix that: {fault}"
            ),
            Self::Words {
                service,
                tool,
                mistakes,
            } => {
                for mistake in mistakes {
                    writeln!(out, "{tool}: {mistake}")?;
                }
                write!(
                    out,
                    "Nothing was called. `mcp {service} {tool} --help` shows its arguments"
                )
            }
        }
    }
}

impl Failure for McpError {
    fn code(&self) -> Code {
        const SERVICE_FAILED: Code = Code::new("service-failed");
        const TOOL_FAILED: Code = Code::new("tool-failed");
        const OUTPUT_CLOSED: Code = Code::new("output-closed");
        match self {
            Self::Refused(_) => Code::USAGE,
            Self::NoList { .. } => SERVICE_FAILED,
            Self::Call { .. } => TOOL_FAILED,
            Self::Stdout(_) => OUTPUT_CLOSED,
        }
    }
}
