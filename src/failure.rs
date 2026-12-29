use crate::args::Mistake;
use crate::mirror::HeaderFault;
use crate::schema::did_you_mean;
use crate::wire::Fault;
use dekopon_provider_sdk::provider::{Code, Failure, HttpErrorCode};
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
        tool_requested: bool,
        fault: Fault,
    },
    /// The tool was called, and this is how it went wrong.
    Call {
        service: String,
        command: String,
        tool: Box<str>,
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
        command: String,
        flag: String,
    },
    EmptySearch {
        command: String,
    },
    NoTool {
        service: String,
        command: String,
        wanted: String,
        near: Option<String>,
    },
    LeftOut {
        tool: String,
        fault: HeaderFault,
    },
    Words {
        command: String,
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

impl Failed {
    fn may_have_run(&self) -> bool {
        match self {
            Self::UnknownResult(_) => true,
            Self::Fault(fault) => fault.may_have_run(),
            Self::Asked(_) | Self::Tool(_) => false,
        }
    }
}

impl fmt::Display for McpError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => refusal.fmt(out),
            Self::NoList {
                service,
                tool_requested,
                fault,
            } => {
                fault.describe(out, service)?;
                if *tool_requested {
                    write!(out, "\nNothing was called.")?;
                }
                Ok(())
            }
            Self::Call {
                service,
                command,
                tool,
                failed,
            } => {
                match failed {
                    Failed::Tool(said) => out.write_str(said),
                    Failed::Asked(questions) => write!(
                        out,
                        "{tool} asked a question back, which this command can't answer: {questions}\n\
                         If one of its arguments can say it, give that: `{command} {tool} --help`"
                    ),
                    Failed::UnknownResult(kind) => write!(
                        out,
                        "{service} answered {tool} with {kind:?}, a kind of result this command \
                         doesn't know."
                    ),
                    Failed::Fault(Fault::Rpc {
                        status: 200..=299,
                        error,
                        ..
                    }) => error.fmt(out),
                    Failed::Fault(fault) => fault.describe(out, service),
                }?;
                if failed.may_have_run() {
                    write!(
                        out,
                        "\nThe call was sent once and may have taken effect. Check before \
                         sending it again"
                    )?;
                }
                Ok(())
            }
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
            Self::NoServiceFlag { command, flag } => write!(
                out,
                "`{command}` has no {flag}. It takes a tool's name or --search WORDS; a \
                 tool's own flags follow its name"
            ),
            Self::EmptySearch { command } => write!(
                out,
                "--search wants words, as in `{command} --search create issue`"
            ),
            Self::NoTool {
                service,
                command,
                wanted,
                near,
            } => write!(
                out,
                "{service} has no tool {wanted}{} `{command}` lists its tools, \
                 `{command} --search WORDS` finds one",
                did_you_mean("", near)
            ),
            Self::LeftOut { tool, fault } => write!(
                out,
                "{tool} can't be called: its definition breaks MCP's rules, and only the service \
                 can fix that: {fault}"
            ),
            Self::Words {
                command,
                tool,
                mistakes,
            } => {
                for mistake in mistakes {
                    writeln!(out, "{tool}: {mistake}")?;
                }
                write!(
                    out,
                    "Nothing was called. `{command} {tool} --help` shows its arguments"
                )
            }
        }
    }
}

fn fault_code(fault: &Fault, code: Code) -> Code {
    match fault {
        Fault::Neither { legacy, .. } => fault_code(legacy, code),
        Fault::Status { status: 429, .. } | Fault::Rpc { status: 429, .. } => code.exiting(75),
        Fault::Http(cause) if cause.code == HttpErrorCode::Timeout => code.exiting(124),
        _ => code,
    }
}

impl Failure for McpError {
    fn code(&self) -> Code {
        const SERVICE_FAILED: Code = Code::new("service-failed");
        const TOOL_FAILED: Code = Code::new("tool-failed");
        const OUTPUT_CLOSED: Code = Code::new("output-closed");
        match self {
            Self::Refused(_) => Code::USAGE,
            Self::NoList { fault, .. } => fault_code(fault, SERVICE_FAILED),
            Self::Call { failed, .. } if failed.may_have_run() => TOOL_FAILED.exiting(5),
            Self::Call {
                failed: Failed::Fault(fault),
                ..
            } => fault_code(fault, TOOL_FAILED),
            Self::Call { .. } => TOOL_FAILED,
            Self::Stdout(_) => OUTPUT_CLOSED,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dekopon_provider_sdk::provider::HttpError;

    #[test]
    fn a_timeout_depends_on_whether_the_tool_was_sent() {
        let timeout = || {
            Fault::Http(HttpError {
                code: HttpErrorCode::Timeout,
                message: "deadline passed".into(),
            })
        };
        let list = McpError::NoList {
            service: "tracker".into(),
            tool_requested: false,
            fault: timeout(),
        };
        assert_eq!(list.code().status().get(), 124);
        assert_eq!(
            list.to_string(),
            "tracker gave no answer: timeout: deadline passed"
        );
        let call = McpError::Call {
            service: "tracker".into(),
            command: "mcp tracker".into(),
            tool: "read_page".into(),
            failed: Failed::Fault(timeout()),
        };
        assert_eq!(call.code().status().get(), 5);
        assert_eq!(
            call.to_string(),
            format!(
                "{list}\nThe call was sent once and may have taken effect. Check before sending it again"
            )
        );
    }
}
