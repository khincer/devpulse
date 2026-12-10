use super::*;
use serde_json::{Value, json};

fn response(rows: Vec<Value>, end: Option<&str>) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "data": {
            "viewer": { "id": "U_viewer" },
            "repository": {
                "nameWithOwner": "Example/Workbench",
                "pullRequests": {
                    "pageInfo": { "hasNextPage": end.is_some(), "endCursor": end },
                    "nodes": rows,
                },
            },
        },
    }))
    .unwrap()
}

fn row(number: u32, decision: Option<&str>, reviewer: Value, more_requests: bool) -> Value {
    json!({
        "number": number,
        "title": "Improve project notes",
        "author": { "login": "octocat" },
        "isDraft": true,
        "headRefName": "fork-notes",
        "baseRefName": "main",
        "headRefOid": "a".repeat(40),
        "reviewDecision": decision,
        "reviewRequests": {
            "pageInfo": { "hasNextPage": more_requests },
            "nodes": [{ "requestedReviewer": reviewer }],
        }
    })
}

#[test]
fn keeps_review_requirement_and_direct_viewer_request_independent() {
    let rows = vec![
        row(
            5,
            Some("REVIEW_REQUIRED"),
            json!({ "__typename": "User", "id": "U_viewer" }),
            false,
        ),
        row(
            6,
            Some("REVIEW_REQUIRED"),
            json!({ "__typename": "Team" }),
            false,
        ),
        row(
            7,
            Some("APPROVED"),
            json!({ "__typename": "User", "id": "U_viewer" }),
            false,
        ),
        row(
            8,
            None,
            json!({ "__typename": "User", "id": "U_other" }),
            true,
        ),
    ];
    let page = parse_page(&response(rows, None), "example/workbench", None).unwrap();
    let badges: Vec<_> = page
        .pull_requests
        .iter()
        .map(|pr| (pr.review_required, pr.viewer_review_requested))
        .collect();
    assert_eq!(
        badges,
        vec![
            (Some(true), Some(true)),
            (Some(true), Some(false)),
            (Some(false), Some(true)),
            (None, None)
        ]
    );
    assert!(page.pull_requests[0].is_draft);
    assert_eq!(page.pull_requests[0].head, "fork-notes");
    assert_eq!(
        page.pull_requests[0].url,
        "https://github.com/Example/Workbench/pull/5"
    );
}

#[test]
fn binds_continuation_to_repository_and_viewer() {
    let bytes = response(vec![row(5, None, Value::Null, false)], Some("cGFnZTI="));
    let first = parse_page(&bytes, "example/workbench", None).unwrap();
    let cursor = first.next_cursor.unwrap();
    assert_eq!(cursor.repository, "Example/Workbench");
    assert_eq!(cursor.viewer, "U_viewer");
    assert_eq!(cursor.after, "cGFnZTI=");

    let second = parse_page(
        &response(vec![row(3, None, Value::Null, false)], None),
        "example/workbench",
        Some(&cursor),
    )
    .unwrap();
    assert_eq!(second.pull_requests[0].number, 3);
    assert!(second.next_cursor.is_none());
    let mut stale = cursor.clone();
    stale.viewer = "U_other".into();
    assert_eq!(
        parse_page(&bytes, "example/workbench", Some(&stale)).unwrap_err(),
        PullRequestUnavailable::StaleCursor
    );
    assert_eq!(
        checked_cursor(Some(&cursor), "example/other").unwrap_err(),
        PullRequestUnavailable::StaleCursor
    );
    assert_eq!(
        parse_page(&bytes, "example/workbench", Some(&cursor)).unwrap_err(),
        PullRequestUnavailable::InvalidResponse
    );
}

#[test]
fn rejects_wrong_repository_and_partial_graphql_results() {
    let bytes = response(vec![row(5, None, Value::Null, false)], None);
    assert_eq!(
        parse_page(&bytes, "example/other", None).unwrap_err(),
        PullRequestUnavailable::InvalidResponse
    );
    let mut partial: Value = serde_json::from_slice(&bytes).unwrap();
    partial["errors"] = json!([{ "message": "Could not resolve repository" }]);
    assert_eq!(
        parse_page(
            &serde_json::to_vec(&partial).unwrap(),
            "example/workbench",
            None
        )
        .unwrap_err(),
        PullRequestUnavailable::InvalidResponse
    );
}

#[test]
fn refuses_browser_navigation_if_the_current_origin_disagrees() {
    let expected = "https://github.com/Example/Workbench/pull/5";
    assert_eq!(
        checked_pull_request_url("example/workbench", 5, expected).unwrap(),
        "https://github.com/example/workbench/pull/5"
    );
    for (repository, number, submitted) in [
        ("example/other", 5, expected),
        ("example/workbench", 6, expected),
        (
            "example/workbench",
            0,
            "https://github.com/example/workbench/pull/0",
        ),
        (
            "example/workbench",
            5,
            "https://github.com.evil/example/workbench/pull/5",
        ),
    ] {
        assert!(checked_pull_request_url(repository, number, submitted).is_err());
    }
}
