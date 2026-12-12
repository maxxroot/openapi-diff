mod contract;

use contract::{Contract, Node, PathItem};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Breaking,
    Info,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Clean,
    Breaking,
    Error,
}

#[derive(Serialize)]
pub struct Finding {
    pub rule_id: &'static str,
    pub severity: Severity,
    pub method: &'static str,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub message: String,
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Diagnostic {
    pub file: String,
    pub side: &'static str,
    pub location: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{} ({})", self.file, self.side)?;
        if let (Some(line), Some(column)) = (self.line, self.column) {
            write!(out, ":{line}:{column}")?;
        }
        write!(out, " {}: {}", self.location, self.message)
    }
}

#[derive(Serialize)]
pub struct Report {
    pub schema_version: u32,
    pub status: Status,
    pub findings: Vec<Finding>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Report {
    pub fn exit_code(&self) -> u8 {
        match self.status {
            Status::Clean => 0,
            Status::Breaking => 1,
            Status::Error => 2,
        }
    }
}

const METHODS: [(&str, &str); 8] = [
    ("get", "GET"),
    ("put", "PUT"),
    ("post", "POST"),
    ("delete", "DELETE"),
    ("options", "OPTIONS"),
    ("head", "HEAD"),
    ("patch", "PATCH"),
    ("trace", "TRACE"),
];

enum Operation<'a> {
    Absent,
    Unknown,
    Present {
        item: &'a PathItem<'a>,
        operation: Node<'a>,
    },
}

pub fn compare_files(before: &Path, after: &Path) -> Report {
    let mut diagnostics = Vec::new();
    let before = capture(Contract::load(before, "before"), &mut diagnostics);
    let after = capture(Contract::load(after, "after"), &mut diagnostics);
    let mut findings = Vec::new();
    if let (Some(before), Some(after)) = (before, after) {
        let paths: BTreeSet<_> = before.paths().chain(after.paths()).collect();
        for path in paths {
            let old_item = before.path_item(path, &mut diagnostics);
            let new_item = after.path_item(path, &mut diagnostics);
            for (key, method) in METHODS {
                let old = operation(old_item.as_ref(), key, &mut diagnostics);
                let new = operation(new_item.as_ref(), key, &mut diagnostics);
                let mut changes = Changes {
                    path,
                    method,
                    findings: &mut findings,
                };
                match (old, new) {
                    (Operation::Present { .. }, Operation::Absent) => changes.add(
                        "operation.removed",
                        Severity::Breaking,
                        None,
                        "operation removed",
                    ),
                    (Operation::Absent, Operation::Present { .. }) => {
                        changes.add("operation.added", Severity::Info, None, "operation added")
                    }
                    (
                        Operation::Present {
                            item: old_item,
                            operation: old,
                        },
                        Operation::Present {
                            item: new_item,
                            operation: new,
                        },
                    ) => {
                        compare_parameters(
                            old_item,
                            &old,
                            new_item,
                            &new,
                            &mut changes,
                            &mut diagnostics,
                        );
                        compare_bodies(&old, &new, &mut changes, &mut diagnostics);
                    }
                    _ => {}
                }
            }
        }
    }
    findings.sort_by(|a, b| {
        (a.severity, &a.path, a.method, a.rule_id, &a.subject)
            .cmp(&(b.severity, &b.path, b.method, b.rule_id, &b.subject))
    });
    diagnostics.sort();
    diagnostics.dedup();
    let status = if !diagnostics.is_empty() {
        Status::Error
    } else if findings
        .iter()
        .any(|finding| finding.severity == Severity::Breaking)
    {
        Status::Breaking
    } else {
        Status::Clean
    };
    Report {
        schema_version: 1,
        status,
        findings,
        diagnostics,
    }
}

fn capture<T>(result: Result<T, Diagnostic>, diagnostics: &mut Vec<Diagnostic>) -> Option<T> {
    result.map_err(|error| diagnostics.push(error)).ok()
}

// Outer None means comparison failed. Inner None means the path is absent.
fn operation<'a>(
    item: Option<&'a Option<PathItem<'a>>>,
    key: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Operation<'a> {
    let item = match item {
        None => return Operation::Unknown,
        Some(None) => return Operation::Absent,
        Some(Some(item)) => item,
    };
    match capture(item.field(key), diagnostics) {
        None => Operation::Unknown,
        Some(None) => Operation::Absent,
        Some(Some(operation)) => match capture(operation.object(), diagnostics) {
            Some(_) => Operation::Present { item, operation },
            None => Operation::Unknown,
        },
    }
}

struct Changes<'a> {
    path: &'a str,
    method: &'static str,
    findings: &'a mut Vec<Finding>,
}

impl Changes<'_> {
    fn add(
        &mut self,
        rule_id: &'static str,
        severity: Severity,
        subject: Option<String>,
        message: impl Into<String>,
    ) {
        self.findings.push(Finding {
            rule_id,
            severity,
            method: self.method,
            path: self.path.into(),
            subject,
            message: message.into(),
        });
    }
}

fn compare_parameters(
    old_item: &PathItem<'_>,
    old: &Node<'_>,
    new_item: &PathItem<'_>,
    new: &Node<'_>,
    changes: &mut Changes<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let old = capture(parameters(old_item, old), diagnostics);
    let new = capture(parameters(new_item, new), diagnostics);
    if let (Some(old), Some(new)) = (old, new) {
        for ((location, name), required) in new {
            if required && !old.get(&(location, name.clone())).copied().unwrap_or(false) {
                changes.add(
                    "request.parameter.required",
                    Severity::Breaking,
                    Some(format!("{location}:{name}")),
                    format!("request {location} parameter `{name}` is now required"),
                );
            }
        }
    }
}

type Parameters = BTreeMap<(&'static str, String), bool>;

fn parameters(item: &PathItem<'_>, operation: &Node<'_>) -> Result<Parameters, Diagnostic> {
    let mut effective = BTreeMap::new();
    for list in [item.field("parameters")?, operation.field("parameters")]
        .into_iter()
        .flatten()
    {
        let mut level = BTreeMap::new();
        for parameter in list.elements()? {
            let parameter = parameter.resolve()?;
            let location = match parameter.required_string("in")? {
                "query" => "query",
                "header" => "header",
                "cookie" => "cookie",
                "path" => continue,
                _ => return Err(parameter.error("Invalid parameter location")),
            };
            let name = parameter.required_string("name")?;
            let name = if location == "header" {
                name.to_ascii_lowercase()
            } else {
                name.into()
            };
            // Only effective definitions control the required flag.
            if level.insert((location, name), parameter.clone()).is_some() {
                return Err(parameter.error("Duplicate parameter in the same list"));
            }
        }
        effective.extend(level);
    }
    effective
        .into_iter()
        .map(|(key, parameter)| Ok((key, parameter.flag("required")?)))
        .collect()
}

fn compare_bodies(
    old: &Node<'_>,
    new: &Node<'_>,
    changes: &mut Changes<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let old_body = capture(
        old.field("requestBody")
            .map(|node| node.resolve())
            .transpose(),
        diagnostics,
    );
    let new_body = capture(
        new.field("requestBody")
            .map(|node| node.resolve())
            .transpose(),
        diagnostics,
    );
    let (Some(old_body), Some(new_body)) = (old_body, new_body) else {
        return;
    };
    let old_required = capture(body_required(old_body.as_ref()), diagnostics);
    let new_required = capture(body_required(new_body.as_ref()), diagnostics);
    if (old_required, new_required) == (Some(false), Some(true)) {
        changes.add(
            "request.body.required",
            Severity::Breaking,
            None,
            "request body is now required",
        );
    }
    let old_schema = capture(json_schema(old_body.as_ref()), diagnostics);
    let new_schema = capture(json_schema(new_body.as_ref()), diagnostics);
    if let (Some(Some(old_schema)), Some(Some(new_schema))) = (old_schema, new_schema) {
        let old_fields = capture(old_schema.required_fields(), diagnostics);
        let new_fields = capture(new_schema.required_fields(), diagnostics);
        if let (Some(Some(old_fields)), Some(Some(new_fields))) = (old_fields, new_fields) {
            for name in new_fields.difference(&old_fields) {
                changes.add(
                    "request.body.property.required",
                    Severity::Breaking,
                    Some((*name).into()),
                    format!("request body property `{name}` is now required"),
                );
            }
        }
    }
}

fn body_required(body: Option<&Node<'_>>) -> Result<bool, Diagnostic> {
    body.map_or(Ok(false), |body| body.flag("required"))
}

fn json_schema<'a>(body: Option<&Node<'a>>) -> Result<Option<Node<'a>>, Diagnostic> {
    let Some(content) = body.and_then(|body| body.field("content")) else {
        return Ok(None);
    };
    content.object()?;
    let Some(media) = content.field("application/json") else {
        return Ok(None);
    };
    media.object()?;
    Ok(media.field("schema"))
}
