use crate::broker::{Output, json, mcp, run};
use crate::server::{BIG, server};
use serde_json::json;

fn refused(output: &Output, said: &str) {
    assert_eq!(output.status, 2, "{output:?}");
    assert_eq!(output.stderr, format!("{said}\n"));
    assert_eq!(output.stdout, "");
}

fn failed(output: &Output, said: &str) {
    assert_eq!(output.status, 1, "{output:?}");
    assert_eq!(output.stderr, format!("{said}\n"));
    assert_eq!(output.stdout, "");
}

#[test]
fn mcp_alone_lists_the_services_and_its_help_says_how_to_start() {
    let list = mcp("");
    assert_eq!(list.status, 0, "{list:?}");
    assert!(
        list.stdout
            .starts_with("16 MCP services. `mcp broken` lists its tools")
    );
    assert!(
        list.stdout
            .contains("\ntracker        Issues, on MCP 2026-07-28\n")
    );
    for asked in ["--help", "-h", "tracker --help"] {
        let help = mcp(asked);
        assert_eq!(help.status, 0);
        assert!(
            help.stdout
                .contains("Start with `mcp`: it lists the services")
        );
    }
}

#[test]
fn a_service_lists_its_tools_one_line_each_with_what_it_says_they_do() {
    let list = mcp("tracker");
    assert_eq!(list.status, 0, "{list:?}");
    assert_eq!(
        list.stdout,
        "\
tracker has 5 tools. `mcp tracker TOOL --help` shows one, `mcp tracker --search WORDS` finds one. `?` means the service doesn't say whether a tool writes.

read  list_issues  List issues. The newest come first.
write create_issue  Create an issue.
?     close_issue
?     read_page  A page as text, with its picture.
?     guess_issue  Asks before it answers.
left out: mismarked, whose definition breaks MCP's rules: x-mcp-header N is not on text, an integer or true/false
"
    );
}

#[test]
fn search_puts_the_best_match_first() {
    let found = mcp("github --search create issue");
    assert_eq!(found.status, 0, "{found:?}");
    let first = found.stdout.lines().nth(2).expect("a match");
    assert!(
        first.starts_with("write create_issue  "),
        "{}",
        found.stdout
    );
    assert!(
        found
            .stdout
            .contains("of github's 158 tools match, best first; the first 15 are here")
    );
    assert_eq!(found.stdout.lines().count(), 17);
    assert_eq!(
        mcp("tracker --search=picture").stdout.lines().nth(2),
        Some("?     read_page  A page as text, with its picture.")
    );
    assert_eq!(
        mcp("tracker --search zebra").stdout,
        "None of tracker's 5 tools matches \"zebra\". `mcp tracker` lists them.\n"
    );
}

#[test]
fn a_tool_s_help_shows_arguments_choices_defaults_and_what_is_required() {
    let help = mcp("tracker list_issues --help");
    assert_eq!(help.status, 0, "{help:?}");
    assert_eq!(
        help.stdout,
        "\
List issues. The newest come first.

mcp tracker list_issues PROJECT [flags]

  --project TEXT (required)
      The project's key
  --limit INT (default 30)
      How many
  --state open|closed|all (default open)
      Which issues
  --labels TEXT,... (repeat for more)
  --tenant TEXT
      Whose tracker
  --filters column=TEXT,op=eq|gt,[value=JSON] (repeat for more)
      column: The field to compare
  -a, --args JSON|-
      all arguments at once as a JSON object, sent unchecked; - reads stdin
"
    );
}

#[test]
fn a_call_sends_checked_arguments_and_prints_the_structured_json_as_the_service_wrote_it() {
    let output = run(
        &[
            "tracker",
            "list-issues",
            "P1",
            "--limit",
            "5",
            "--labels",
            "bug,docs",
            "--tenant",
            "née",
            "--filters",
            "column=age,op=gt,value=3",
        ],
        None,
        None,
    );
    let sent = json!({
        "project": "P1",
        "limit": 5,
        "labels": ["bug", "docs"],
        "tenant": "née",
        "filters": [{ "column": "age", "op": "gt", "value": 3 }],
    });
    assert_eq!(json(&output)["sent"], sent);
    assert!(output.stdout.contains(BIG), "{}", output.stdout);
    assert_eq!(output.stdout.lines().count(), 1);
}

#[test]
fn whole_arguments_come_from_a_flag_or_from_stdin_and_go_as_written() {
    let body = r#"{"project":"P1","not in the schema":[null]}"#;
    let sent = json!({ "project": "P1", "not in the schema": [null] });
    let words = ["tracker", "list_issues", "--args"];
    let given = run(&[&words[..], &[body]].concat(), None, None);
    assert_eq!(json(&given)["sent"], sent);
    let piped = run(&[&words[..], &["-"]].concat(), Some(body), None);
    assert_eq!(json(&piped)["sent"], sent);
}

#[test]
fn a_text_result_is_printed_as_text_with_what_it_can_t_show_named() {
    let page = mcp("tracker read_page");
    assert_eq!(page.status, 0, "{page:?}");
    assert_eq!(
        page.stdout,
        "# A page\nnot shown: image image/png\nattached\nb.md file:///b.md\n"
    );
}

#[test]
fn a_tool_s_own_failure_is_its_own_words_on_stderr() {
    failed(
        &mcp("tracker close_issue 7"),
        "{\"error\": \"no issue 7\",\n \"hint\": \"list_issues shows them\"}",
    );
}

#[test]
fn a_question_back_is_refused_with_the_question_shown() {
    failed(
        &mcp("tracker guess_issue"),
        "guess_issue asked a question back, which this command can't answer: \
         {\"which\":{\"method\":\"elicitation/create\",\"params\":{\"message\":\"Which project?\"}}}\n\
         If one of its arguments can say it, give that: `mcp tracker guess_issue --help`",
    );
}

#[test]
fn wrong_words_are_refused_before_any_call_with_the_nearest_right_name() {
    refused(
        &mcp("trakcer"),
        "there is no service trakcer; did you mean tracker? `mcp` lists the services",
    );
    refused(
        &mcp("counted lst_issues"),
        "counted has no tool lst_issues; did you mean list_issues? `mcp counted` lists its tools, \
         `mcp counted --search WORDS` finds one",
    );
    refused(
        &mcp("counted list_issues --stat open --limit ten"),
        "list_issues: there is no --stat; did you mean --state? It takes --limit --state --labels \
         --tenant --filters --project\n\
         list_issues: --limit wants INT, got \"ten\"\n\
         list_issues: it needs --project TEXT\n\
         Nothing was called. `mcp counted list_issues --help` shows its arguments",
    );
    refused(
        &mcp("counted mismarked"),
        "mismarked can't be called: its definition breaks MCP's rules, and only the service can \
         fix that: x-mcp-header N is not on text, an integer or true/false",
    );
    refused(
        &mcp("counted --search"),
        "--search wants words, as in `mcp counted --search create issue`",
    );
    refused(
        &mcp("counted --limit 5"),
        "`mcp counted` has no --limit. It takes a tool's name or --search WORDS; a tool's own \
         flags follow its name",
    );
    assert_eq!(server().methods("counted"), ["tools/list"; 3]);
}

#[test]
fn a_renamed_tool_is_found_in_the_next_command_without_a_release() {
    assert_eq!(
        mcp("changing list_projects").stdout,
        "list_projects got {}\n"
    );
    // The list has changed since, and the old name leads to the new one.
    refused(
        &mcp("changing list_projects"),
        "changing has no tool list_projects; did you mean list_projects_v2? `mcp changing` lists \
         its tools, `mcp changing --search WORDS` finds one",
    );
    assert_eq!(
        mcp("changing list_projects_v2").stdout,
        "list_projects_v2 got {}\n"
    );
}

#[test]
fn an_older_service_gets_its_handshake_and_the_version_it_answered_with() {
    let output = mcp("older create_issue --project P1 --title Broken");
    assert_eq!(
        output.stdout, "create_issue got {\"project\":\"P1\",\"title\":\"Broken\"}\n",
        "{output:?}"
    );
    let methods = [
        "initialize",
        "notifications/initialized",
        "tools/list",
        "tools/call",
    ];
    assert_eq!(
        server().methods("older"),
        [&["tools/list"][..], &methods].concat()
    );
    let call = server().seen("older").pop().expect("the call");
    assert!(
        call.headers
            .keys()
            .all(|name| !name.starts_with("mcp-param") && name != "mcp-method")
    );
    assert!(call.body["params"].get("_meta").is_none());

    // The settings can say so, which saves the first request.
    let output = mcp("pinned read_page");
    assert_eq!(output.status, 0, "{output:?}");
    assert_eq!(server().methods("pinned"), methods);
}

#[test]
fn a_reply_sent_as_an_event_stream_is_read() {
    let output = mcp("strict list_issues P1");
    assert_eq!(json(&output)["sent"], json!({ "project": "P1" }));
}

#[test]
fn every_page_of_a_tool_list_is_read() {
    let list = mcp("paged");
    let names: Vec<&str> = list
        .stdout
        .lines()
        .skip(2)
        .filter_map(|line| line.split_whitespace().nth(1))
        .collect();
    assert_eq!(names, ["first", "second", "third"], "{list:?}");
    assert_eq!(mcp("paged third").stdout, "third got {}\n");
}

#[test]
fn a_list_that_never_ends_stops_at_the_grant() {
    let output = mcp("endless");
    assert_eq!(output.status, 126, "{output:?}");
    assert_eq!(server().seen("endless").len(), 8);
}

#[test]
fn a_failed_call_is_never_sent_again() {
    failed(
        &mcp("busy create_issue --project P1 --title A"),
        "busy answered 429, which means too many requests; wait before the next: Slow down",
    );
    assert_eq!(server().methods("busy"), ["tools/list", "tools/call"]);

    let output = mcp("broken create_issue --project P1 --title A");
    assert_eq!(output.status, 1, "{output:?}");
    assert!(
        output.stderr.starts_with("broken can't be reached: "),
        "{output:?}"
    );
    assert!(
        output.stderr.ends_with(
            "\nThe call was sent once and may have taken effect. Check before sending it again\n"
        ),
        "{output:?}"
    );
    assert_eq!(server().methods("broken"), ["tools/list", "tools/call"]);
}

#[test]
fn a_service_that_gives_no_list_says_why() {
    failed(
        &mcp("locked"),
        "locked answered 401, which refuses this login. The login is the operator's to set: \
         {\"error\":\"invalid_token\"}",
    );
    assert_eq!(server().seen("locked").len(), 1);
    failed(
        &mcp("neither"),
        "neither speaks neither MCP 2026-07-28 (it answered 404: <h1>Not here</h1>) nor \
         2025-11-25 (it answered 404: <h1>Not here</h1>)",
    );
}
