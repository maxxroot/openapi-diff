# OpenAPI Diff

OpenAPI Diff compares two OpenAPI contracts and flags changes that can break existing API clients.

```text
BREAKING  POST /projects — request body property `owner_id` is now required
BREAKING  DELETE /projects/{id} — operation removed
INFO      GET /health — operation added
```

## Try the demo

```sh
git clone https://github.com/maxxroot/openapi-diff.git
cd openapi-diff
cargo run -- check examples/before.yaml examples/after.yaml
cargo run -- check examples/before.yaml examples/before.yaml
```

The first comparison exits with code `1`. The second prints `No breaking changes detected by the supported rules` and exits with code `0`.

## Install and use

Build and install with stable Rust and Cargo.

```sh
cargo install --path . --locked
openapi-diff check examples/before.yaml examples/after.yaml
openapi-diff check examples/before.yaml examples/after.yaml --format json
openapi-diff check --help
openapi-diff --version
```

Pass the baseline file first and the proposed file second. Each file can be YAML or JSON. Use `--format text` (the default) for terminal output, or `--format json` for automation. Text findings go to stdout and diagnostics go to stderr.

## Rules and exit codes

| Rule ID | Severity | Trigger |
| --- | --- | --- |
| `operation.removed` | Breaking | An HTTP operation disappears. |
| `operation.added` | Info | An HTTP operation appears. |
| `request.parameter.required` | Breaking | A query, header, or cookie parameter is introduced as required or becomes required. |
| `request.body.required` | Breaking | A body is introduced as required or becomes required. |
| `request.body.property.required` | Breaking | A new or previously optional root property becomes required in an existing JSON object body. |

Operation identity is the HTTP method and literal path. Renaming `/projects/{id}` to `/projects/{projectId}` produces a removal and an addition because the path strings differ. Operation-level parameter definitions override path-level definitions for the same location and name. Header names are matched case-insensitively. A missing `required` flag defaults to false.

| Exit code | JSON status | Meaning |
| --- | --- | --- |
| `0` | `clean` | The comparison completed with no breaking changes under the supported rules. |
| `1` | `breaking` | The comparison completed with at least one breaking change. |
| `2` | `error` | Arguments, input, or comparison failed. An incomplete comparison takes precedence over findings already detected. |

## JSON reports

Once `check --format json` starts, stdout contains one object, including for unreadable files and incomplete comparisons. For example, comparing the demo baseline against an identical copy returns:

```json
{
  "schema_version": 1,
  "status": "clean",
  "findings": [],
  "diagnostics": []
}
```

A finding contains `rule_id`, `severity` (`breaking` or `info`), uppercase `method`, `path`, and `message`. Findings with a subject include `subject`. Parameter subjects use the form `location:name`; property subjects contain the property name. Findings are sorted by severity, path, method, rule ID, and subject.

A diagnostic contains `file`, `side` (`before` or `after`), a document location such as `#/paths/~1projects`, and `message`. Parse diagnostics include `line` and `column` when available. Diagnostics are sorted by file, side, location, line, column, and message. Partial findings stay in the report.

## Use it in another repository's CI

This workflow compares `openapi.yaml` at the PR base commit with the file at the PR head commit. It extracts both versions using `git show` and leaves the working tree alone. Pin `--rev` to a reviewed commit from this repository before adding the workflow.

```yaml
name: API compatibility

on: pull_request

permissions:
  contents: read

jobs:
  contract:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
          persist-credentials: false
      - run: rustup toolchain install stable --profile minimal
      - run: >-
          cargo +stable install --locked
          --git https://github.com/maxxroot/openapi-diff.git
          --rev REPLACE_WITH_REVIEWED_COMMIT
      - name: Compare OpenAPI contracts
        env:
          BASE_SHA: ${{ github.event.pull_request.base.sha }}
          HEAD_SHA: ${{ github.event.pull_request.head.sha }}
        run: |
          specs=$(mktemp -d)
          trap 'rm -rf "$specs"' EXIT
          git show "${BASE_SHA}:openapi.yaml" > "$specs/before.yaml"
          git show "${HEAD_SHA}:openapi.yaml" > "$specs/after.yaml"
          openapi-diff check "$specs/before.yaml" "$specs/after.yaml"
```

GitHub Actions fails the comparison step on code `1` or `2`. Code `0` passes even when the report contains informational findings.

## V1 scope

- Supports OpenAPI 3.0.x files. Validation covers the root and fields used by the comparison rules.
- Follows local references as required, including Path Items, parameters, request bodies, and schemas. A missing, cyclic, or external reference that prevents evaluation produces an incomplete report. A Path Item with competing definitions of a field used by a rule also produces a diagnostic.
- Compares root `required` sets only when both sides have an `application/json` object schema. Root schema composition using `allOf`, `oneOf`, `anyOf`, or `not` produces an incomplete report when it prevents evaluation.
- Response contracts, nested properties, type and enum changes, parameter and property removals, content negotiation, and security schemas are outside V1. Local execution uses no server, telemetry, or remote reference downloads.

## License

[GNU Affero General Public License v3.0 only](LICENSE) (`AGPL-3.0-only`).
