//! One call to a public service that needs no login. It leaves this machine, so it runs only when
//! asked: `cargo test --test component -- --ignored`.

use crate::broker::{json, mcp};

#[test]
#[ignore = "calls mcp.deepwiki.com"]
fn deepwiki_answers_the_built_component() {
    let list = mcp("deepwiki");
    assert!(list.stdout.contains("read_wiki_structure"), "{list:?}");
    let help = mcp("deepwiki read_wiki_structure --help");
    assert!(
        help.stdout.contains("--repoName TEXT (required)"),
        "{help:?}"
    );
    let topics = mcp("deepwiki read_wiki_structure modelcontextprotocol/modelcontextprotocol");
    let topics = json(&topics);
    println!("{topics}");
    assert!(
        topics["result"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    let typo = mcp("deepwiki read_wiki_structure --repoNme a/b");
    assert_eq!(typo.status, 2, "{typo:?}");
}
