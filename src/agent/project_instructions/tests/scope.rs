use super::*;

fn project(directory: &Directory) {
    for folder in ["web", "api"] {
        fs::create_dir(directory.path().join(folder)).unwrap();
    }
    fs::write(directory.path().join(FILE_NAME), "Root rules").unwrap();
    fs::write(directory.path().join("web").join(FILE_NAME), "Web rules").unwrap();
    fs::write(directory.path().join("web/app.ts"), "app").unwrap();
    fs::write(directory.path().join("api").join(FILE_NAME), "Api rules").unwrap();
}

fn messages(request: &Request) -> &[Value] {
    request.body.get("messages").unwrap().as_array().unwrap()
}

#[test]
fn a_wide_launch_only_loads_the_workspace_rules() {
    let directory = Directory::new();
    fs::write(directory.path().join(FILE_NAME), "Workspace rules").unwrap();
    for folder in ["client", "server", "examples"] {
        let branch = directory.path().join(folder);
        fs::create_dir(&branch).unwrap();
        fs::write(
            branch.join(FILE_NAME),
            format!("{folder} rules\n").repeat(4096),
        )
        .unwrap();
    }
    let fixture = HttpFixture::new(vec![(200, completion("Ready", vec![]))]);
    let mut agent = agent(&directory, &fixture);
    agent
        .run_turn("Inspect this workspace", &mut |_| Ok(()))
        .unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 1);
    let snapshot = current(&requests[0]);
    assert!(snapshot.contains("Workspace rules"));
    for folder in ["client", "server", "examples"] {
        assert!(!snapshot.contains(&format!("{folder} rules")));
    }
}

#[test]
fn applicable_files_over_the_old_size_limit_reach_the_model_in_full() {
    let directory = Directory::new();
    let root = directory.path().join("project");
    fs::create_dir_all(root.join("src")).unwrap();
    let enclosing = "Keep the workspace conventions.\n".repeat(2200);
    let launch = "Keep the project conventions.\n".repeat(100);
    let descendant = "Keep the source conventions.\n".repeat(100);
    for (path, text) in [
        (directory.path().join(FILE_NAME), &enclosing),
        (root.join(FILE_NAME), &launch),
        (root.join("src").join(FILE_NAME), &descendant),
    ] {
        fs::write(path, text).unwrap();
    }
    let fixture = HttpFixture::new(vec![(200, completion("Ready", vec![]))]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(&root).unwrap(),
    );
    agent.run_turn("Inspect @src/", &mut |_| Ok(())).unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 1);
    let snapshot = current(&requests[0]);
    let positions = [&enclosing, &launch, &descendant].map(|text| snapshot.find(text).unwrap());
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn an_isolated_collaborator_refreshes_the_original_projects_enclosing_files() {
    let workspace = Directory::new();
    let project = workspace.path().join("project");
    fs::create_dir(&project).unwrap();
    let enclosing_file = workspace.path().join(FILE_NAME);
    fs::write(&enclosing_file, "Original workspace rule").unwrap();

    let isolated = Directory::new();
    fs::write(isolated.path().join(FILE_NAME), "Rule in the copy").unwrap();
    let fixture = HttpFixture::new(vec![
        (200, completion("First assignment done", vec![])),
        (200, completion("Second assignment done", vec![])),
    ]);
    let mut child = agent(&isolated, &fixture);
    child
        .instruction_scope
        .inherit_ancestors_from(&fs::canonicalize(project).unwrap());
    child.run_turn("First assignment", &mut |_| Ok(())).unwrap();
    fs::write(enclosing_file, "Updated workspace rule").unwrap();
    child
        .run_turn("Second assignment", &mut |_| Ok(()))
        .unwrap();

    let requests = fixture.finish();
    assert!(current(&requests[0]).contains("Original workspace rule"));
    let updated = current(&requests[1]);
    assert!(updated.contains("Updated workspace rule"));
    assert!(updated.contains("Rule in the copy"));
    assert!(!updated.contains("Original workspace rule"));
}

#[test]
fn a_tool_path_adds_its_rules_within_the_turn_as_one_appended_snapshot() {
    let directory = Directory::new();
    project(&directory);
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "read-app",
                    "read",
                    Value::object([("path", Value::string("web/app.ts"))]),
                )],
            ),
        ),
        (200, completion("Read it", vec![])),
        (200, completion("Again", vec![])),
    ]);
    let mut agent = agent(&directory, &fixture);
    agent.run_turn("Inspect the app", &mut |_| Ok(())).unwrap();
    agent.run_turn("Continue", &mut |_| Ok(())).unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 3);
    assert!(current(&requests[0]).contains("Root rules"));
    assert!(!current(&requests[0]).contains("Web rules"));
    for request in &requests[1..] {
        assert!(current(request).contains("Root rules"));
        assert!(current(request).contains("Source: web/AGENTS.md"));
        assert!(current(request).contains("Web rules"));
        // The sibling branch was never named.
        assert!(!request.body.encode().contains("Api rules"));
        assert_eq!(crate::test_support::snapshot_count(&request.body), 2);
    }
    // Each request extends the previous one; the new rules are appended.
    for pair in requests.windows(2) {
        let (before, after) = (messages(&pair[0]), messages(&pair[1]));
        assert_eq!(after[..before.len()], *before);
    }
}

#[test]
fn naming_a_new_directory_preserves_rules_from_an_earlier_directory_until_the_next_turn() {
    let directory = Directory::new();
    project(&directory);
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![tool_call(
                    "read-api",
                    "read",
                    Value::object([("path", Value::string("api/AGENTS.md"))]),
                )],
            ),
        ),
        (200, completion("Read it", vec![])),
        (200, completion("Again", vec![])),
    ]);
    let mut agent = agent(&directory, &fixture);
    agent
        .run_turn("Inspect @web/app.ts and the API", &mut |event| {
            if matches!(event, Event::ToolFinished { ref id, .. } if id == "read-api") {
                fs::rename(
                    directory.path().join("web"),
                    directory.path().join("parked"),
                )
                .unwrap();
            }
            Ok(())
        })
        .unwrap();
    agent.run_turn("Continue", &mut |_| Ok(())).unwrap();
    let requests = fixture.finish();
    assert!(current(&requests[0]).contains("Web rules"));
    assert!(current(&requests[1]).contains("Web rules"));
    assert!(current(&requests[1]).contains("Api rules"));
    assert!(!current(&requests[2]).contains("Web rules"));
    assert!(current(&requests[2]).contains("Api rules"));
}

#[test]
fn a_file_reference_adds_its_rules_before_the_first_request() {
    let directory = Directory::new();
    project(&directory);
    let fixture = HttpFixture::new(vec![(200, completion("Done", vec![]))]);
    let mut agent = agent(&directory, &fixture);
    agent
        .run_turn("Fix the title in @web/app.ts", &mut |_| Ok(()))
        .unwrap();
    let requests = fixture.finish();
    assert!(current(&requests[0]).contains("Web rules"));
    assert!(!current(&requests[0]).contains("Api rules"));
    assert_eq!(crate::test_support::snapshot_count(&requests[0].body), 1);
}

#[test]
fn search_results_and_whole_tree_listings_add_no_rules() {
    let directory = Directory::new();
    project(&directory);
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "",
                vec![
                    tool_call(
                        "search-all",
                        "search",
                        Value::object([("pattern", Value::string("rules"))]),
                    ),
                    tool_call("list-all", "list", Value::object([])),
                ],
            ),
        ),
        (200, completion("Searched", vec![])),
    ]);
    let mut agent = agent(&directory, &fixture);
    agent.run_turn("Find the rules", &mut |_| Ok(())).unwrap();
    let requests = fixture.finish();
    assert_eq!(requests.len(), 2);
    assert_eq!(crate::test_support::snapshot_count(&requests[1].body), 1);
    assert!(!current(&requests[1]).contains("Web rules"));
}
