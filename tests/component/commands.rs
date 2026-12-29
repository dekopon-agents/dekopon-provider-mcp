use crate::broker::{Output, json, mcp, named_login, run};
use crate::server::{BIG, LOGIN, server};
use dekopon_core::SecretUseProposal;
use serde_json::json;

fn refused(output: &Output, said: &str) {
    assert_eq!(output.status, 2, "{output:?}");
    assert_eq!(output.stderr, format!("{said}\n"));
    assert_eq!(output.stdout, "");
}

fn failed(output: &Output, status: u8, said: &str) {
    assert_eq!(output.status, status, "{output:?}");
    assert_eq!(output.stderr, format!("{said}\n"));
    assert_eq!(output.stdout, "");
}

#[test]
fn mcp_alone_lists_the_services_and_its_help_says_how_to_start() {
    let list = mcp("");
    assert_eq!(list.status, 0, "{list:?}");
    assert!(
        list.stdout
            .starts_with("26 MCP services. `mcp asking` lists its tools")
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
        for text in [
            help.stdout.as_str(),
            include_str!("../../README.md"),
            include_str!("../../skills/mcp/SKILL.md"),
        ] {
            for exit in [
                "Exit 75: busy or rate limited; stderr gives the wait when the service named one.",
                "Exit 5: it may have taken effect.",
                "Exit 124: time ran out and nothing was called.",
            ] {
                assert!(text.contains(exit), "{exit}");
            }
        }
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
fn search_explains_a_match_left_out_of_the_list() {
    let found = mcp("tracker --search mismarked");
    assert_eq!(found.status, 0, "{found:?}");
    assert_eq!(
        found.stdout,
        "None of tracker's 5 tools matches \"mismarked\". `mcp tracker` lists them.\n\
         left out: mismarked, whose definition breaks MCP's rules: x-mcp-header N is not on text, \
         an integer or true/false\n"
    );
    assert!(
        mcp("tracker --search marks")
            .stdout
            .contains("left out: mismarked,")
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
        1,
        "{\"error\": \"no issue 7\",\n \"hint\": \"list_issues shows them\"}",
    );
}

#[test]
fn a_question_back_is_refused_with_the_question_shown() {
    failed(
        &mcp("tracker guess_issue"),
        1,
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

const WARNING: &str =
    "The call was sent once and may have taken effect. Check before sending it again";

#[test]
fn an_rpc_refusal_keeps_the_http_status_and_hint_only_outside_success() {
    for (tool, status) in [("read_page", 401), ("guess_issue", 403)] {
        failed(
            &mcp(&format!("denied {tool}")),
            1,
            &format!(
                "Unauthorized\ndenied answered {status}, which refuses this login or the lack of one. \
                 `mcp` shows the login a service needs; without one there, ask the operator"
            ),
        );
    }
    failed(&mcp("denied close_issue 7"), 1, "Unauthorized");
    failed(
        &mcp("denied list_issues P1"),
        1,
        "Bad project\n{\"project\":\"P1\"}\ndenied answered 422",
    );
}

#[test]
fn a_busy_service_gives_its_wait_unless_it_named_none() {
    failed(
        &mcp("busy create_issue --project P1 --title A"),
        75,
        "busy answered 429, which means too many requests; wait before the next: Slow down",
    );
    let hint = "busy answered 429, which means too many requests; wait 30 seconds before the next";
    failed(&mcp("busy read_page"), 75, &format!("{hint}: Slow down"));
    failed(&mcp("busy guess_issue"), 75, &format!("Slow down\n{hint}"));
    failed(
        &mcp("busy close_issue 7"),
        5,
        &format!("Internal error\n{hint}\n{WARNING}"),
    );
    assert_eq!(
        server().methods("busy"),
        ["tools/list", "tools/call"].repeat(4)
    );
}

#[test]
fn the_last_list_attempt_sets_the_exit_and_keeps_both_reasons() {
    failed(
        &mcp("limited"),
        75,
        "limited speaks neither MCP 2026-07-28 (it answered 400: Initialize first) nor \
         2025-11-25 (Slow down\n\
         it answered 429, which means too many requests; wait until Wed, 21 Oct 2015 07:28:00 GMT \
         before the next)",
    );
}

#[test]
fn a_failed_list_says_nothing_was_called_only_for_a_tool() {
    let why = "listdown answered 500: List failed";
    failed(
        &mcp("listdown read_page"),
        1,
        &format!("{why}\nNothing was called."),
    );
    failed(&mcp("listdown"), 1, why);
    failed(&mcp("listdown --search read"), 1, why);
    assert_eq!(server().methods("listdown"), ["tools/list"; 3]);
}

#[test]
fn a_cut_page_ends_with_an_ellipsis_at_a_character_boundary() {
    failed(
        &mcp("longpage"),
        1,
        &format!("longpage answered 500: {}…", "x".repeat(299)),
    );
}

#[test]
fn an_uncertain_call_is_never_sent_again() {
    for (tool, why) in [
        ("read_page", "failures answered 500: Server failed"),
        ("guess_issue", "Internal error"),
        (
            "close_issue 7",
            "failures answered close_issue with \"unknown\", a kind of result this command doesn't know.",
        ),
    ] {
        failed(
            &mcp(&format!("failures {tool}")),
            5,
            &format!("{why}\n{WARNING}"),
        );
    }
    assert_eq!(
        server().methods("failures"),
        ["tools/list", "tools/call"].repeat(3)
    );

    let output = mcp("broken create_issue --project P1 --title A");
    assert_eq!(output.status, 5, "{output:?}");
    assert!(
        output.stderr.starts_with("broken gave no answer: "),
        "{output:?}"
    );
    assert!(
        output.stderr.ends_with(&format!("\n{WARNING}\n")),
        "{output:?}"
    );
    assert_eq!(server().methods("broken"), ["tools/list", "tools/call"]);
}

#[test]
fn a_service_that_gives_no_list_says_why() {
    failed(
        &mcp("locked"),
        1,
        "locked answered 401, which refuses this login or the lack of one. `mcp` shows the login a \
         service needs; without one there, ask the operator: \
         {\"error\":\"invalid_token\"}",
    );
    assert_eq!(server().seen("locked").len(), 1);
    failed(
        &mcp("neither"),
        1,
        "neither speaks neither MCP 2026-07-28 (it answered 404: <h1>Not here</h1>) nor \
         2025-11-25 (it answered 404: <h1>Not here</h1>)",
    );
}

#[test]
fn a_request_for_help_never_calls_a_tool() {
    for (words, page) in [
        (
            "refresh --help",
            "refresh\n\nmcp helped refresh [flags]\n\n  --help=true|false\n      Send help\n",
        ),
        (
            "post --title --help",
            "post\n\nmcp helped post TITLE [flags]\n",
        ),
        (
            "post --title a -h",
            "post\n\nmcp helped post TITLE [flags]\n",
        ),
    ] {
        let help = mcp(&format!("helped {words}"));
        assert_eq!(help.status, 0, "{help:?}");
        assert!(help.stdout.starts_with(page), "{}", help.stdout);
    }
    assert_eq!(server().methods("helped"), ["tools/list"; 3]);

    // Behind an `=` both are plain values.
    assert_eq!(
        mcp("forms refresh --help=true").stdout,
        "refresh got {\"help\":true}\n"
    );
    assert_eq!(
        mcp("forms post --title=--help").stdout,
        "post got {\"title\":\"--help\"}\n"
    );
}

#[test]
fn arguments_that_make_no_whole_form_are_refused_before_any_call() {
    for (words, said) in [
        (
            "post --title --draft",
            "post: --title wants TEXT, and --draft is a flag; for that very text, write --title=--draft",
        ),
        (
            "label --labels name=bug,is_suggestion=treu",
            "label: --labels is_suggestion: wants true|false, got \"treu\"",
        ),
        (
            "find_person --org a",
            "find_person: it needs --id INT, or --name TEXT",
        ),
        ("share --with team --quietly", "share: it needs --team INT"),
    ] {
        let tool = words.split(' ').next().unwrap_or_default();
        refused(
            &mcp(&format!("refused {words}")),
            &format!("{said}\nNothing was called. `mcp refused {tool} --help` shows its arguments"),
        );
    }
    assert_eq!(server().methods("refused"), ["tools/list"; 4]);

    assert_eq!(
        mcp("forms find_person --org a --name b").stdout,
        "find_person got {\"org\":\"a\",\"name\":\"b\"}\n"
    );
    assert_eq!(
        mcp("forms share --with team --team 4").stdout,
        "share got {\"with\":\"team\",\"team\":4}\n"
    );
    // The way past a schema that is wrong about itself.
    assert_eq!(
        mcp("forms find_person --args {}").stdout,
        "find_person got {}\n"
    );
}

#[test]
fn help_shows_each_form_a_tool_s_arguments_can_take() {
    let find = mcp("forms find_person --help").stdout;
    assert_eq!(
        find,
        "\
find_person

mcp forms find_person ORG [flags]
and all of one of these lines:
  --id INT
  --name TEXT

  --org TEXT (required)
  --id INT
  --name TEXT
  -a, --args JSON|-
      all arguments at once as a JSON object, sent unchecked; - reads stdin
"
    );
    let share = mcp("forms share --help").stdout;
    assert_eq!(
        share,
        "\
share

mcp forms share [flags]
and all of one of these lines:
  --with person --email TEXT
  --with team --team INT [--quietly true|false]

  --with person | team (required)
  --email TEXT
  --team INT
  --quietly true|false
  -a, --args JSON|-
      all arguments at once as a JSON object, sent unchecked; - reads stdin
"
    );
    // `--repo a/b,c/d` would be one text, so the page doesn't offer it.
    let label = mcp("forms label --help").stdout;
    assert!(
        label.contains("\n  --repo TEXT (repeat for more)\n"),
        "{label}"
    );
}

#[test]
fn a_result_of_null_is_printed_and_not_taken_for_none() {
    assert_eq!(mcp("forms look_up").stdout, "null\n");
    // Before 2026-07-28 a structured result was an object, so there null is no result.
    assert_eq!(mcp("asking look_up").stdout, "No match\n");
}

#[test]
fn a_long_number_goes_out_with_every_digit() {
    let whole = format!(r#"{{"project":"P1","id":{BIG}}}"#);
    let filter = format!(r#"[{{"column":"id","op":"eq","value":{BIG}}}]"#);
    let words = ["tracker", "list_issues"];
    for (flags, piped) in [
        (&["--args", &whole][..], None),
        (&["--args", "-"], Some(whole.as_str())),
        (&["P1", "--limit", BIG], None),
        (&["P1", "--filters", &filter], None),
    ] {
        let output = run(&[&words[..], flags].concat(), piped, None);
        assert_eq!(output.status, 0, "{output:?}");
        let sent = output
            .stdout
            .split_once("\"sent\"")
            .expect("the arguments")
            .1;
        assert!(sent.contains(&format!(":{BIG}")), "{output:?}");
    }
    let seen = server().seen("tracker");
    let whole = seen
        .iter()
        .filter(|seen| seen.raw.contains(&format!(":{BIG}")));
    assert_eq!(whole.count(), 4);
}

#[test]
fn a_question_in_the_middle_of_an_older_reply_is_shown() {
    failed(
        &mcp("asking ask"),
        5,
        "asking asked a question back, which this command can't answer: elicitation/create \
         {\"message\":\"Which?\"}\n\
         The call was sent once and may have taken effect. Check before sending it again",
    );
}

#[test]
fn a_service_s_own_crash_may_have_done_the_work() {
    failed(
        &mcp("forms crash"),
        5,
        &format!("Internal error\nforms answered 500\n{WARNING}"),
    );
}

#[test]
fn a_login_is_named_before_the_service_and_only_asked_for_when_named() {
    assert_eq!(named_login("private list_issues P1"), None);
    // After the tool's name, the flag is the tool's own.
    assert_eq!(named_login("private list_issues --secret x"), None);
    let named = named_login(&format!("--secret {LOGIN} private list_issues P1"));
    let wanted = SecretUseProposal::HttpBearer {
        secret: LOGIN.parse().expect("the name"),
    };
    assert_eq!(named, Some(wanted));

    // What an agent reads has the whole command.
    let command = format!("mcp --secret {LOGIN} private");
    assert!(mcp("").stdout.contains(&format!(
        "Issues, behind a login. It needs a login: `{command} ...`\n"
    )));
    assert!(
        mcp("private")
            .stdout
            .contains(&format!("`{command} TOOL --help` shows one"))
    );
    assert!(
        mcp("private list_issues --help")
            .stdout
            .contains(&format!("\n{command} list_issues PROJECT [flags]\n"))
    );
    assert!(
        mcp("private list_issues")
            .stderr
            .contains(&format!("`{command} list_issues --help`"))
    );
    let wrong = mcp("--secret token private");
    assert_eq!(wrong.status, 2, "{wrong:?}");
    assert!(wrong.stderr.contains("drn:secret:<path>"), "{wrong:?}");
}
