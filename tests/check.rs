use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Case(PathBuf);

impl Case {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "openapi-diff-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn check(&self, before: &str, after: &str) -> (Output, Value) {
        self.run("before.yaml", Some(before), "after.yaml", after)
    }

    fn run(
        &self,
        before_name: &str,
        before: Option<&str>,
        after_name: &str,
        after: &str,
    ) -> (Output, Value) {
        if let Some(before) = before {
            fs::write(self.0.join(before_name), before).unwrap();
        }
        fs::write(self.0.join(after_name), after).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_openapi-diff"))
            .current_dir(&self.0)
            .args(["check", before_name, after_name, "--format", "json"])
            .output()
            .unwrap();
        assert!(output.stderr.is_empty());
        let report = serde_json::from_slice(&output.stdout).unwrap();
        (output, report)
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const EMPTY: &str = "openapi: 3.0.3\npaths: {}\n";

fn doc(body: &str) -> String {
    format!("openapi: 3.0.3\npaths:\n{body}\n")
}

fn assert_report(output: &Output, report: &Value, code: i32, status: &str, rules: &[&str]) {
    assert_eq!(output.status.code(), Some(code), "{report}");
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["status"], status);
    let actual: Vec<_> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["rule_id"].as_str().unwrap())
        .collect();
    assert_eq!(actual, rules);
}

#[test]
fn identical_addition_removal_and_exact_path_matching() {
    let case = Case::new();
    let old = doc("  /projects/{id}: { delete: {} }");
    let new = doc("  /projects/{projectId}: { delete: {} }");
    for (before, after, code, status, rules) in [
        (old.as_str(), old.as_str(), 0, "clean", &[][..]),
        (EMPTY, old.as_str(), 0, "clean", &["operation.added"][..]),
        (
            old.as_str(),
            EMPTY,
            1,
            "breaking",
            &["operation.removed"][..],
        ),
        (
            old.as_str(),
            new.as_str(),
            1,
            "breaking",
            &["operation.removed", "operation.added"][..],
        ),
    ] {
        let (output, report) = case.check(before, after);
        assert_report(&output, &report, code, status, rules);
    }
}

#[test]
fn inherited_overridden_and_case_insensitive_parameters() {
    let case = Case::new();
    let old = doc("  /projects:
    parameters:
      - {name: X-Token, in: header, required: true}
      - {name: Filter, in: query}
    get:
      parameters:
        - {name: x-token, in: header}
    post: {}");
    let new = doc("  /projects:
    parameters:
      - {name: X-TOKEN, in: header, required: true}
      - {name: Filter, in: query, required: true}
    get:
      parameters:
        - {name: visit, in: cookie, required: true}
    post: {}");
    let (output, report) = case.check(&old, &new);
    assert_report(
        &output,
        &report,
        1,
        "breaking",
        &["request.parameter.required"; 4],
    );
    let subjects: Vec<_> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| (&change["method"], &change["subject"]))
        .collect();
    assert_eq!(
        subjects,
        vec![
            (&json!("GET"), &json!("cookie:visit")),
            (&json!("GET"), &json!("header:x-token")),
            (&json!("GET"), &json!("query:Filter")),
            (&json!("POST"), &json!("query:Filter")),
        ]
    );
    let (output, report) = case.check(&new, &old);
    assert_report(&output, &report, 0, "clean", &[]);
}

#[test]
fn newly_required_bodies_and_root_fields() {
    let case = Case::new();
    let absent = doc("  /projects: { post: {} }");
    let optional = doc("  /projects:
    post:
      requestBody:
        content:
          application/json:
            schema:
              type: object
              properties:
                owner: {type: string}
              required: [existing]");
    let required = doc("  /projects:
    post:
      requestBody:
        required: true
        content:
          application/json:
            schema:
              type: object
              required: [owner, existing, region]");
    let (output, report) = case.check(&absent, &required);
    assert_report(&output, &report, 1, "breaking", &["request.body.required"]);
    let (output, report) = case.check(&optional, &required);
    assert_report(
        &output,
        &report,
        1,
        "breaking",
        &[
            "request.body.property.required",
            "request.body.property.required",
            "request.body.required",
        ],
    );
    assert_eq!(report["findings"][0]["subject"], "owner");
    assert_eq!(report["findings"][1]["subject"], "region");
    let (output, report) = case.check(&required, &optional);
    assert_report(&output, &report, 0, "clean", &[]);
}

#[test]
fn local_chains_and_escaped_pointers() {
    let case = Case::new();
    let old = doc("  /projects: { post: { requestBody: { content: { application/json: { schema: { type: object } } } } } }");
    let new = doc("  /projects:
    $ref: '#/x-paths/alias'
x-paths:
  alias: { $ref: '#/x-paths/item' }
  item:
    post:
      parameters:
        - { $ref: '#/components/parameters/alias' }
      requestBody:
        $ref: '#/components/requestBodies/project'
components:
  parameters:
    alias: { $ref: '#/components/parameters/p' }
    p: { name: owner, in: query, required: true }
  requestBodies:
    project:
      content:
        application/json:
          schema: { $ref: '#/components/schemas/alias' }
  schemas:
    alias: { $ref: '#/components/schemas/a~1b~0%20c' }
    'a/b~ c':
      type: object
      required: [owner]
      properties:
        ignored: { $ref: '#/components/schemas/missing' }");
    let (output, report) = case.check(&old, &new);
    assert_report(
        &output,
        &report,
        1,
        "breaking",
        &[
            "request.body.property.required",
            "request.parameter.required",
        ],
    );
    assert_eq!(report["diagnostics"], json!([]));
}

#[test]
fn reference_errors_keep_partial_results_and_take_precedence() {
    let case = Case::new();
    let old = doc("  /removed: { delete: {} }\n  /projects: { get: {} }");
    for (reference, message) in [
        ("#/components/parameters/missing", "was not found"),
        ("external.yaml#/parameter", "External reference"),
        ("#/components/parameters/cycle", "Cyclic reference"),
    ] {
        let new = doc(&format!(
            "  /projects:
    get:
      parameters:
        - {{ $ref: '{reference}' }}
components:
  parameters:
    cycle: {{ $ref: '#/components/parameters/alias' }}
    alias: {{ $ref: '#/components/parameters/cycle' }}"
        ));
        let (output, report) = case.check(&old, &new);
        assert_report(&output, &report, 2, "error", &["operation.removed"]);
        let diagnostic = &report["diagnostics"][0];
        assert_eq!(diagnostic["file"], "after.yaml");
        assert!(diagnostic["location"].as_str().unwrap().ends_with("/$ref"));
        assert!(diagnostic["message"].as_str().unwrap().contains(message));
        assert_eq!(case.check(&old, &new).0.stdout, output.stdout);
    }
}

#[test]
fn compositions_are_incomplete_but_body_rule_still_runs() {
    let case = Case::new();
    let old = doc("  /projects: {post: {requestBody: {content: {application/json: {schema: {type: object}}}}}}");
    for keyword in ["allOf", "oneOf", "anyOf", "not"] {
        let new = old
            .replace("content:", "required: true, content:")
            .replace("type: object", &format!("type: object, {keyword}: {{}}"));
        let (output, report) = case.check(&old, &new);
        assert_report(&output, &report, 2, "error", &["request.body.required"]);
        assert!(report["diagnostics"][0]["location"]
            .as_str()
            .unwrap()
            .ends_with(keyword));
    }
}

#[test]
fn mixed_file_formats_and_errors() {
    let case = Case::new();
    let (output, report) = case.run(
        "before.json",
        Some(r#"{"openapi":"3.0.1","paths":{}}"#),
        "after.yaml",
        EMPTY,
    );
    assert_report(&output, &report, 0, "clean", &[]);
    let (output, report) = case.run("missing.yaml", None, "after.yaml", EMPTY);
    assert_report(&output, &report, 2, "error", &[]);
    assert_eq!(report["diagnostics"][0]["side"], "before");
    for (input, message) in [
        ("openapi: 3.1.0\npaths: {}", "Unsupported OpenAPI version"),
        ("openapi: 3.0.3\npaths: []", "Expected an object"),
        ("openapi: 3.0.3\npaths: [}", "Could not parse YAML"),
    ] {
        let (output, report) = case.check(EMPTY, input);
        assert_report(&output, &report, 2, "error", &[]);
        let diagnostic = &report["diagnostics"][0];
        assert!(diagnostic["message"].as_str().unwrap().contains(message));
        if message.contains("parse") {
            assert!(diagnostic["line"].is_number() && diagnostic["column"].is_number());
        }
    }
}

#[test]
fn text_streams_and_cli_exit_codes() {
    let case = Case::new();
    fs::write(case.0.join("clean.yaml"), EMPTY).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_openapi-diff"))
            .current_dir(&case.0)
            .args(args)
            .output()
            .unwrap()
    };
    let clean = run(&["check", "clean.yaml", "clean.yaml"]);
    assert_eq!(clean.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&clean.stdout).trim(),
        "No breaking changes detected by the supported rules"
    );
    let missing = run(&["check", "clean.yaml", "missing.yaml"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(missing.stdout.is_empty());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("missing.yaml"));
    assert_eq!(run(&["check"]).status.code(), Some(2));
    assert_eq!(run(&["--help"]).status.code(), Some(0));
    assert_eq!(run(&["--version"]).status.code(), Some(0));
}
