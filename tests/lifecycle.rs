#![cfg(unix)]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const BASE: &str = r#"
[upgrade]
window = 2
release_unit = "minor"
allow_skipped_releases = true

[compat]
require_marker = true
require_eager_migration = true
"#;

const CHANGE: &str = r#"
[verification]
prepare = ["sh", "workflows.sh", "prepare"]
upgrade = ["sh", "workflows.sh", "upgrade"]
snapshot = ["sh", "workflows.sh", "snapshot"]

[verification.rejection]
exit_code = 42
diagnostic = "unsupported upgrade source"
snapshot = ["sh", "workflows.sh", "snapshot"]

[verification.assertions]
workflow-step = ["sh", "workflows.sh", "assert"]

[verification.legacy_present]
workflow-step = ["sh", "workflows.sh", "legacy"]

[[change]]
id = "workflow-step"
kind = "persisted-data"
introduced = "1.2"
last_legacy_writer = "1.1"
reason = "Saved workflows in 1.1 can contain the retired step."
migration = "strip-check-cameras"
"#;

fn write_policy(root: &Path, releases: &str, change: &str, retirement: &str) {
    fs::write(
        root.join("goldfish.toml"),
        format!("releases = {releases}\n{BASE}{change}{retirement}"),
    )
    .unwrap();
}

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    expect_success(output);
}

fn commit(root: &Path) {
    git(root, &["add", "-A"]);
    git(
        root,
        &[
            "-c",
            "user.name=Goldfish Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture release",
        ],
    );
}

fn tag_writers(root: &Path) {
    for (tag, steps) in [
        ("v1.1.0", "notify check-cameras dispatch"),
        ("v1.2.0", "notify dispatch"),
        ("v1.3.0", "notify dispatch"),
    ] {
        fs::write(
            root.join("write-workflow.sh"),
            format!("# {tag}\nprintf '%s\\n' {steps} > \"$1\"\n"),
        )
        .unwrap();
        commit(root);
        git(root, &["tag", tag]);
    }
}

fn goldfish(root: &Path, args: &[&str]) -> Output {
    let fixtures = tempfile::tempdir().unwrap();
    goldfish_with_fixtures(root, fixtures.path(), args)
}

fn goldfish_with_fixtures(root: &Path, fixtures: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_goldfish"))
        .env("TMPDIR", fixtures)
        .arg("--root")
        .arg(root)
        .args(args)
        .output()
        .unwrap()
}

fn expect_success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn expect_failure(output: Output, message: &str) {
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success());
    assert!(
        stderr.contains(message),
        "expected {message:?}, got {stderr:?}"
    );
}

const DATED_HISTORY: &str = r#"
releases = ["1.1", "1.2"]
[release_dates]
"1.1" = "2024-02-28"
"1.2" = "2024-02-29"
"#;

const PUBLISH: &str = r#"
[publish]
default = "production"
record_release = true

[publish.production]
description = "Private VPS"
build = ['printf "%s\n" "$GOLDFISH_VERSION $GOLDFISH_TARGET $GOLDFISH_PREVIOUS_VERSION" > steps']
deploy = ['test "$PWD" = "$GOLDFISH_ROOT" && test "$GOLDFISH_DESTINATION" = production && test "$GOLDFISH_COMMIT" = "$(git rev-parse HEAD)" && echo deploy >> steps']
healthcheck = ['echo healthcheck >> steps']
post_publish = ['grep -qF "\"1.4.0\"" goldfish.toml && echo post_publish >> steps']

[publish.staging]
deploy = ['echo staging > steps']
record_release = false
"#;

#[test]
fn publish_previews_and_runs_one_destination_then_records_the_release_line() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    write_policy(root, r#"["1.3"]"#, PUBLISH, "");
    fs::write(root.join(".gitignore"), "/steps\n").unwrap();
    commit(root);
    let path = root.join("goldfish.toml");
    let before = fs::read_to_string(&path).unwrap();
    let list = expect_success(goldfish(root, &["publish", "--list"]));
    assert!(list.contains("production (default): Private VPS"));
    let preview = expect_success(goldfish(root, &["publish", "1.4.3+42", "--dry-run"]));
    assert!(preview.contains("Would publish 1.4.3+42 to production"));
    assert!(preview.contains("Record: 1.4.0"));
    expect_failure(
        goldfish(root, &["publish", "1.4.3+42"]),
        "non-interactive publishing requires --yes",
    );
    assert!(!root.join("steps").exists());

    expect_success(goldfish(
        root,
        &["publish", "1.4.3+42", "--to", "staging", "--yes"],
    ));
    assert_eq!(fs::read_to_string(root.join("steps")).unwrap(), "staging\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), before);

    expect_success(goldfish(root, &["publish", "1.4.3+42", "--yes"]));
    assert_eq!(
        fs::read_to_string(root.join("steps")).unwrap(),
        "1.4.3+42 1.4.0 1.3.0\ndeploy\nhealthcheck\npost_publish\n"
    );
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains(r#"releases = ["1.3", "1.4.0"]"#)
    );
}

#[test]
fn publish_rechecks_the_working_tree_and_head_before_deploying() {
    for (build, message) in [
        (
            "echo changed > source",
            "working tree changed before deployment",
        ),
        (
            "git -c user.name=Test -c user.email=test@example.com -c commit.gpgsign=false commit --allow-empty -qm moved",
            "HEAD changed before deployment",
        ),
    ] {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        git(root, &["init", "-q"]);
        fs::write(root.join("source"), "original").unwrap();
        let config = format!(
            r#"
[publish.prod]
build = ['{build}']
deploy = ['touch deployed']
record_release = true
"#
        );
        write_policy(root, "[]", &config, "");
        commit(root);
        let path = root.join("goldfish.toml");
        let before = fs::read_to_string(&path).unwrap();
        expect_failure(
            goldfish(root, &["publish", "1.2", "--to", "prod", "--yes"]),
            message,
        );
        assert!(!root.join("deployed").exists());
        assert_eq!(fs::read_to_string(path).unwrap(), before);
    }
}

#[test]
fn publish_stops_on_preflight_and_health_failures_and_reports_post_publish_failure() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let path = root.join("goldfish.toml");
    write_policy(root, r#"["1.1"]"#, PUBLISH, EXTERNAL_CHANGE);
    commit(root);
    let args = &["publish", "1.2", "--yes"];
    expect_failure(goldfish(root, args), "missing marker");
    fs::write(root.join("fallback.py"), "# goldfish:compat old-client\n").unwrap();
    expect_failure(goldfish(root, args), "clean Git working tree");
    assert!(!root.join("steps").exists());

    let bad_health = PUBLISH.replace("echo healthcheck >> steps", "exit 42");
    fs::write(root.join(".gitignore"), "/steps\n").unwrap();
    write_policy(root, r#"["1.1"]"#, &bad_health, EXTERNAL_CHANGE);
    commit(root);
    let before = fs::read_to_string(&path).unwrap();
    expect_failure(
        goldfish(root, args),
        "1.2 was deployed to production, but the health check failed",
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    assert_eq!(
        fs::read_to_string(root.join("steps")).unwrap(),
        "1.2 1.2.0 1.1.0\ndeploy\n"
    );

    write_policy(root, r#"["1.1"]"#, PUBLISH, EXTERNAL_CHANGE);
    commit(root);
    expect_failure(
        goldfish(root, args),
        "was deployed to production, but post-publish failed",
    );
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains(r#"releases = ["1.1", "1.2.0"]"#)
    );
}

#[test]
fn publish_prebuilt_artifact_checks_health_and_finalizes_before_recording() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let config = r#"
[publish.vps]
deploy = ['printf "%s\n" "$GOLDFISH_TAG" > deployed']
healthcheck = ['test -f healthy']
finalize = ['grep -qF "releases = []" goldfish.toml && test ! -f blocked && touch finalized']
record_release = true
"#;
    write_policy(root, "[]", config, "");
    fs::write(
        root.join(".gitignore"),
        "/deployed\n/healthy\n/blocked\n/finalized\n",
    )
    .unwrap();
    commit(root);
    let args = &[
        "publish",
        "1.4.3",
        "--to",
        "vps",
        "--tag",
        "2026.12.31-1",
        "--yes",
    ];
    let path = root.join("goldfish.toml");
    let before = fs::read_to_string(&path).unwrap();
    expect_failure(goldfish(root, args), "healthcheck command 1 failed");
    assert_eq!(
        fs::read_to_string(root.join("deployed")).unwrap(),
        "2026.12.31-1\n"
    );
    assert!(!root.join("finalized").exists());
    fs::write(root.join("healthy"), "").unwrap();
    fs::write(root.join("blocked"), "").unwrap();
    expect_failure(goldfish(root, args), "finalization failed");
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    fs::remove_file(root.join("blocked")).unwrap();
    expect_success(goldfish(root, args));
    assert!(root.join("finalized").exists());
    assert!(
        fs::read_to_string(path)
            .unwrap()
            .contains(r#"releases = ["1.4.0"]"#)
    );
}

#[test]
fn publish_preserves_policy_changes_made_during_deployment() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let config = r##"
[publish.vps]
deploy = ['echo "# deployment note" >> goldfish.toml']
record_release = true
post_publish = ['touch post-publish-ran']
"##;
    write_policy(root, "[]", config, "");
    commit(root);
    let path = root.join("goldfish.toml");
    let before = fs::read_to_string(&path).unwrap();
    expect_failure(
        goldfish(root, &["publish", "1.2", "--to", "vps", "--yes"]),
        "was deployed to vps, but recording release 1.2.0 failed",
    );
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        format!("{before}# deployment note\n")
    );
    assert!(!root.join("post-publish-ran").exists());
}

#[test]
fn time_window_expires_without_a_release_but_published_checks_use_the_release_date() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let policy =
        format!("{DATED_HISTORY}{BASE}{EXTERNAL_CHANGE}").replace("window = 2", "window_days = 2");
    fs::write(root.join("goldfish.toml"), &policy).unwrap();
    fs::write(root.join("fallback.py"), "# goldfish:compat old-client\n").unwrap();
    let json = |args: &[&str]| -> serde_json::Value {
        serde_json::from_str(&expect_success(goldfish(root, args))).unwrap()
    };
    let boundary = json(&["status", "--as-of", "2024-03-01", "--json"]);
    let entry = &boundary["changes"][0];
    assert_eq!(entry["state"], "required");
    assert_eq!(entry["window_days"], 2);
    assert_eq!(entry["required_through"], "2024-03-01");
    assert_eq!(entry["review_eligible_on"], "2024-03-02");
    assert_eq!(entry["days_remaining"], 1);
    let after = json(&["status", "--review-only", "--as-of", "2024-03-02", "--json"]);
    assert_eq!(after["target"], "1.2.0");
    assert_eq!(after["changes"][0]["id"], "old-client");
    let published = json(&["status", "--target", "1.2", "--json"]);
    assert_eq!(published["as_of"], "2024-02-29");
    assert_eq!(published["changes"][0]["state"], "required");
    expect_failure(
        goldfish(
            root,
            &["status", "--target", "1.2", "--as-of", "2024-03-02"],
        ),
        "must match the date recorded",
    );
    let explained = json(&["explain", "old-client", "--as-of", "2024-03-01", "--json"]);
    assert_eq!(explained["review_eligible_on"], "2024-03-02");
    let calendar = json(&["forecast", "--days", "1", "--as-of", "2024-03-01", "--json"]);
    assert_eq!(
        calendar["dates"],
        serde_json::json!([{"date": "2024-03-02", "newly_eligible": ["old-client"]}])
    );
    let simulated = json(&["forecast", "--next", "2", "--every-days", "1", "--json"]);
    assert_eq!(
        simulated["releases"][0]["newly_eligible"],
        serde_json::json!([])
    );
    assert_eq!(
        simulated["releases"][1]["newly_eligible"],
        serde_json::json!(["old-client"])
    );
    assert_eq!(
        fs::read_to_string(root.join("goldfish.toml")).unwrap(),
        policy
    );
}

#[test]
fn timed_retirement_records_the_date_and_revalidates_it_at_publication() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let path = root.join("goldfish.toml");
    let policy = format!("{DATED_HISTORY}{BASE}{EXTERNAL_CHANGE}")
        .replace("window = 2", "window_days = 2")
        .replace(
            "[compat]",
            "[compat]\nrequire_external_consumer_window = true",
        );
    fs::write(&path, policy).unwrap();
    commit(root);
    let retire = [
        "retire",
        "old-client",
        "--target",
        "1.3",
        "--evidence",
        "https://example.com/approval",
        "--as-of",
    ];
    expect_failure(
        goldfish(root, &[retire.as_slice(), &["2024-03-01"]].concat()),
        "a supported source still needs",
    );
    expect_success(goldfish(
        root,
        &[retire.as_slice(), &["2024-03-02"]].concat(),
    ));
    expect_success(goldfish(
        root,
        &["check", "--target", "1.3", "--base", "HEAD"],
    ));
    let planned = fs::read_to_string(&path).unwrap();
    expect_failure(
        goldfish(root, &["release", "1.3", "--date", "2024-03-01"]),
        "a supported source still needs",
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), planned);
    expect_success(goldfish(root, &["release", "1.3", "--date", "2024-03-03"]));
    commit(root);
    let published = fs::read_to_string(&path).unwrap();
    fs::write(&path, published.replace("2024-02-28", "2024-02-27")).unwrap();
    expect_failure(
        goldfish(root, &["check", "--target", "1.3", "--base", "HEAD"]),
        "publication date cannot change",
    );
    fs::write(&path, published.replace("2024-03-03", "2024-03-01")).unwrap();
    expect_failure(
        goldfish(root, &["check", "--target", "1.4", "--as-of", "2024-04-01"]),
        "cannot retire in 1.3.0",
    );
}

#[test]
fn time_windows_require_complete_ordered_history_and_verification_combines_overrides() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let path = root.join("goldfish.toml");
    fs::write(&path, format!("releases = [\"1.1\", \"1.2\"]\n{BASE}")).unwrap();
    expect_success(goldfish(root, &["release", "1.2", "--date", "2024-03-01"]));
    expect_failure(
        goldfish(root, &["release", "1.1", "--date", "2024-03-02"]),
        "nondecreasing",
    );
    expect_success(goldfish(root, &["release", "1.1", "--date", "2024-02-29"]));
    let complete = fs::read_to_string(&path)
        .unwrap()
        .replace("window = 2", "window_days = 1");
    for (invalid, message) in [
        (
            complete.replace("\"1.1.0\" = \"2024-02-29\"\n", ""),
            "requires a date",
        ),
        (
            complete.replace("2024-02-29", "2023-02-29"),
            "invalid Goldfish policy",
        ),
        (
            complete.replace("window_days = 1", "window_days = 0"),
            "must be positive",
        ),
        (
            complete.replace("window_days = 1", "window_days = 1\nwindow = 2"),
            "exactly one",
        ),
    ] {
        fs::write(&path, invalid).unwrap();
        expect_failure(goldfish(root, &["status", "--target", "1.2"]), message);
    }
    fs::write(&path, format!("{complete}\n{CHANGE}window = 2\n")).unwrap();
    let args = [
        "status",
        "--target",
        "1.3",
        "--as-of",
        "2024-03-02",
        "--json",
    ];
    let report: serde_json::Value =
        serde_json::from_str(&expect_success(goldfish(root, &args))).unwrap();
    assert_eq!(report["sources"], serde_json::json!(["1.2.0"]));
    assert_eq!(
        report["verification"]["sources"][1],
        serde_json::json!({"source":"1.1.0","reasons":["persisted-data window (2): workflow-step"]})
    );
    fs::write(&path, format!("{complete}\n{CHANGE}window_days = 2\n")).unwrap();
    let report: serde_json::Value =
        serde_json::from_str(&expect_success(goldfish(root, &args))).unwrap();
    assert_eq!(
        report["verification"]["sources"][1]["reasons"],
        serde_json::json!(["persisted-data window (2 days): workflow-step"])
    );
}

#[test]
fn expired_time_windows_still_verify_rejections_and_legacy_witnesses() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    tag_writers(root);
    let policy = format!("{DATED_HISTORY}{BASE}{CHANGE}").replace("window = 2", "window_days = 1");
    fs::write(root.join("goldfish.toml"), policy).unwrap();
    fs::write(
        root.join("workflows.sh"),
        r#"# goldfish:compat workflow-step
set -eu
data="$GOLDFISH_WORK_DIR/workflow"
case "$1" in
  prepare) sh "$GOLDFISH_SOURCE_DIR/write-workflow.sh" "$data" ;;
  upgrade) echo 'unsupported upgrade source' >&2; exit 42 ;;
  legacy) grep -qw check-cameras "$data" ;;
  snapshot) cat "$data" ;;
  *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    let output = expect_success(goldfish(
        root,
        &["verify", "--target", "1.3", "--as-of", "2024-03-03"],
    ));
    assert!(output.contains("Confirmed legacy data for workflow-step from 1.1.0"));
    assert!(output.contains("Verified rejection of 1.1.0 -> 1.3.0"));
    assert!(output.contains("Verified rejection of 1.2.0 -> 1.3.0"));
}

#[test]
fn diff_reports_working_tree_markers_and_policy_impact_without_enforcing_base() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    write_policy(root, r#"["1.1", "1.2"]"#, EXTERNAL_CHANGE, "");
    fs::write(root.join("old file.py"), "# goldfish:compat old-client\n").unwrap();
    commit(root);
    let args = ["diff", "--base", "HEAD", "--target", "1.3.2+42"];
    assert!(expect_success(goldfish(root, &args)).contains("No compatibility changes"));
    fs::remove_file(root.join("old file.py")).unwrap();
    fs::write(root.join("new.py"), "\n# goldfish:compat new-client\n").unwrap();
    let new = EXTERNAL_CHANGE
        .replace("old-client", "new-client")
        .replace("1.2", "1.3")
        .replace("1.1", "1.2");
    let config = format!("releases = [\"1.1\", \"1.2\"]\n{BASE}{EXTERNAL_CHANGE}retired = \"1.3\"\nretirement_evidence = \"https://example.com/approval\"\n{new}").replace("window = 2", "window = 1");
    fs::write(root.join("goldfish.toml"), config).unwrap();
    let report = expect_success(goldfish(root, &args));
    for line in [
        "upgrade.window: 2 -> 1",
        "Retired old-client in 1.3.0",
        "https://example.com/approval",
        "Added new-client",
        "new-client required by: none -> 1.2.0",
        "- marker old-client at old file.py:1",
        "+ marker new-client at new.py:2",
        "Direct upgrade sources: 1.2.0, 1.1.0 -> 1.2.0",
    ] {
        assert!(report.contains(line), "{report}");
    }
    expect_failure(
        goldfish(root, &["diff", "--base", "not-a-commit", "--target", "1.3"]),
        "rev-parse",
    );
}

#[test]
fn doctor_checks_supported_and_rejected_tags_without_executing_hooks() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let args = ["doctor", "--target", "1.4"];
    let releases = r#"["1.1", "1.2", "1.3"]"#;
    let (start, rest) = CHANGE.split_once("[verification.rejection]").unwrap();
    let (_, end) = rest.split_once("[verification.assertions]").unwrap();
    write_policy(
        root,
        releases,
        &format!("{start}[verification.assertions]{end}"),
        "",
    );
    let output = goldfish(root, &args);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    for problem in [
        "missing marker",
        "missing [verification.rejection]",
        "missing source tag v1.1.0",
        "missing source tag v1.2.0",
        "missing source tag v1.3.0",
    ] {
        assert!(errors.contains(problem), "{errors}");
    }
    tag_writers(root);
    write_policy(root, releases, CHANGE, "");
    fs::write(
        root.join("workflows.sh"),
        "# goldfish:compat workflow-step\ntouch ran-hook\nexit 1\n",
    )
    .unwrap();
    assert!(expect_success(goldfish(root, &args)).contains("Ready for 1.4.0"));
    assert!(!root.join("ran-hook").exists());
    write_policy(root, releases, "", "");
    fs::remove_file(root.join("workflows.sh")).unwrap();
    assert!(expect_success(goldfish(root, &["doctor"])).contains("Ready for 1.3.0"));
}

#[test]
fn diff_reports_rejection_sources_without_running_hooks() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    write_policy(root, r#"["1.1", "1.2", "1.3"]"#, CHANGE, "");
    commit(root);
    assert!(
        expect_success(goldfish(
            root,
            &["diff", "--base", "HEAD", "--target", "1.4"]
        ))
        .contains("Rejections: 1.1.0 -> 1.1.0")
    );
}

#[test]
fn verifies_tagged_route_on_one_store_and_still_requires_direct_rejection() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    for version in ["1.0.0", "1.1.0", "1.2.0"] {
        fs::write(root.join("version"), version).unwrap();
        fs::write(root.join("write.sh"), format!("echo {version} > \"$GOLDFISH_WORK_DIR/origin\"\ncp \"$GOLDFISH_WORK_DIR/origin\" \"$GOLDFISH_WORK_DIR/version\"\n")).unwrap();
        // Each release accepts only its predecessor and its own already-upgraded state.
        fs::write(
            root.join("upgrade.sh"),
            r#"set -eu
data=$GOLDFISH_WORK_DIR/version
case "$(cat "$data"):$(cat version)" in
    1.0.0:1.1.0|1.1.0:1.2.0|1.2.0:1.3.0) cat version > "$data" ;;
    1.1.0:1.1.0|1.2.0:1.2.0|1.3.0:1.3.0) ;;
    *) echo unsupported >&2; exit 42 ;;
esac
"#,
        )
        .unwrap();
        commit(root);
        git(root, &["tag", &format!("v{version}")]);
    }
    fs::write(root.join("version"), "1.3.0").unwrap();
    let config = r#"
[verification]
prepare = ['sh', '-c', 'sh "$GOLDFISH_SOURCE_DIR/write.sh"']
upgrade = ['sh', 'upgrade.sh']
snapshot = ['sh', '-c', 'cat "$GOLDFISH_WORK_DIR/version" "$GOLDFISH_WORK_DIR/origin"']
[verification.rejection]
exit_code = 42
diagnostic = 'unsupported'
snapshot = ['sh', '-c', 'cat "$GOLDFISH_WORK_DIR/version" "$GOLDFISH_WORK_DIR/origin"']
[[verification.routes]]
releases = ['1.0','1.1','1.2','1.3']
assertion = ['sh', '-c', 'test "$(cat "$GOLDFISH_WORK_DIR/version")" = "$GOLDFISH_TARGET" && grep -qxF 1.0.0 "$GOLDFISH_WORK_DIR/origin" && echo "$GOLDFISH_TARGET" >> assertions']
"#;
    fs::write(
        root.join("goldfish.toml"),
        format!(
            "releases = ['1.0','1.1','1.2']\n{}{config}",
            BASE.replace("window = 2", "window = 1")
        ),
    )
    .unwrap();
    let verify = ["verify", "--target", "1.3"];
    let output = expect_success(goldfish(root, &verify));
    assert!(output.contains("Verified rejection of 1.0.0 -> 1.3.0"));
    assert_eq!(
        fs::read_to_string(root.join("assertions")).unwrap(),
        "1.1.0\n1.1.0\n1.2.0\n1.2.0\n1.3.0\n1.3.0\n"
    );

    let output = goldfish(root, &["status", "--target", "1.3", "--verify", "--json"]);
    assert!(output.status.success(), "{:?}", output);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["target"], "1.3.0");
    let progress = String::from_utf8(output.stderr).unwrap();
    assert!(progress.contains("Route intermediate v1.1.0"));
    assert!(progress.contains("Verified 1.0.0 -> 1.1.0 (including retry)"));

    // Break only the intermediate tag. Direct upgrades still exercise healthy code.
    let upgrade = fs::read_to_string(root.join("upgrade.sh")).unwrap();
    git(root, &["restore", "--source=v1.1.0", "write.sh", "version"]);
    fs::write(root.join("upgrade.sh"), "exit 0\n").unwrap();
    commit(root);
    git(root, &["tag", "-f", "v1.1.0"]);
    fs::write(root.join("version"), "1.3.0").unwrap();
    fs::write(root.join("upgrade.sh"), &upgrade).unwrap();
    expect_failure(
        goldfish(root, &verify),
        "1.0.0 -> 1.1.0, route assertion failed",
    );

    fs::write(
        root.join("upgrade.sh"),
        upgrade.replace(
            "echo unsupported",
            "echo changed > \"$data\"; echo unsupported",
        ),
    )
    .unwrap();
    expect_failure(
        goldfish(root, &verify),
        "rejected upgrade changed stored data",
    );
}

#[test]
fn verifies_introduction_skipped_upgrades_and_retirement() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    tag_writers(root);
    write_policy(root, r#"["1.1"]"#, "", "");
    commit(root);

    fs::write(
        root.join("workflows.sh"),
        include_str!("fixtures/workflows.sh"),
    )
    .unwrap();
    let fallback = root.join("fallback.rs");
    fs::write(&fallback, "// goldfish:compat workflow-step\nfn skip(step: &str) -> bool { step == \"check-cameras\" }\n").unwrap();
    write_policy(root, r#"["1.1"]"#, CHANGE, "");
    let check_introduction = ["check", "--target", "1.2", "--base", "HEAD"];
    fs::write(root.join("clean-legacy-fixture"), "").unwrap();
    expect_failure(
        goldfish(root, &check_introduction),
        "fixture has no retired step",
    );
    fs::remove_file(root.join("clean-legacy-fixture")).unwrap();
    fs::write(root.join("lazy-migration"), "").unwrap();
    expect_failure(
        goldfish(root, &check_introduction),
        "retired step remains in stored data",
    );
    fs::remove_file(root.join("lazy-migration")).unwrap();
    fs::write(root.join("non-idempotent-migration"), "").unwrap();
    expect_failure(
        goldfish(root, &check_introduction),
        "snapshot changed after retrying upgrade",
    );
    fs::remove_file(root.join("non-idempotent-migration")).unwrap();
    assert!(expect_success(goldfish(root, &check_introduction)).contains("1.1.0 -> 1.2.0"));

    write_policy(root, r#"["1.1", "1.2"]"#, CHANGE, "");
    commit(root);
    let output = expect_success(goldfish(root, &["verify", "--target", "1.3"]));
    assert!(output.contains("1.1.0 -> 1.3.0") && output.contains("1.2.0 -> 1.3.0"));

    fs::remove_file(fallback).unwrap();
    let check_pr = ["check", "--target", "1.3", "--base", "HEAD"];
    expect_failure(goldfish(root, &check_pr), "missing marker");
    let config = root.join("goldfish.toml");
    let policy = fs::read_to_string(&config).unwrap();
    expect_failure(
        goldfish(root, &["retire", "workflow-step", "--target", "1.3"]),
        "a supported source still needs the compatibility code",
    );
    assert_eq!(fs::read_to_string(&config).unwrap(), policy);
    write_policy(root, r#"["1.1", "1.2"]"#, "", "");
    expect_failure(goldfish(root, &check_pr), "declaration removed");

    let releases = r#"["1.1", "1.2", "1.3"]"#;
    write_policy(root, releases, CHANGE, "");
    fs::write(root.join("fallback.rs"), "// goldfish:compat workflow-step\nfn skip(step: &str) -> bool { step == \"check-cameras\" }\n").unwrap();
    commit(root);
    let retire = ["retire", "workflow-step", "--target", "1.4"];
    expect_failure(goldfish(root, &retire), "fallback.rs:1");
    git(root, &["diff", "--exit-code", "--", "goldfish.toml"]);
    fs::remove_file(root.join("fallback.rs")).unwrap();
    expect_success(goldfish(root, &retire));
    let check_retirement = ["check", "--target", "1.4", "--base", "HEAD"];
    fs::write(root.join("broken-source-fixture"), "").unwrap();
    expect_failure(goldfish(root, &check_retirement), "1.2.0 -> 1.4.0, prepare");
    fs::remove_file(root.join("broken-source-fixture")).unwrap();
    let retirement = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        retirement.replace("exit_code = 42", "exit_code = 43"),
    )
    .unwrap();
    expect_failure(
        goldfish(root, &check_retirement),
        "change verification settings separately",
    );
    fs::write(
        &config,
        retirement.replace("strip-check-cameras", "other-migration"),
    )
    .unwrap();
    expect_failure(
        goldfish(root, &check_retirement),
        "change its last legacy writer or migration separately",
    );
    fs::write(&config, &retirement).unwrap();
    for (flag, error) in [
        ("clean-legacy-fixture", "fixture has no retired step"),
        ("accept-unsupported", "expected unsupported upgrade"),
        ("crash-unsupported", "expected unsupported upgrade"),
        ("mutate-unsupported", "rejected upgrade changed stored data"),
    ] {
        fs::write(root.join(flag), "").unwrap();
        expect_failure(goldfish(root, &check_retirement), error);
        fs::remove_file(root.join(flag)).unwrap();
    }
    let output = expect_success(goldfish(root, &check_retirement));
    assert!(output.contains("1.2.0 -> 1.4.0") && output.contains("1.3.0 -> 1.4.0"));
    assert!(output.contains("Verified rejection of 1.1.0 -> 1.4.0"));
    assert!(output.contains("Prepared 1.1.0 fixture from refs/tags/v1.1.0 at"));
    git(root, &["tag", "-d", "v1.1.0"]);
    expect_failure(
        goldfish(root, &check_retirement),
        "missing source tag v1.1.0",
    );
}

#[test]
fn replays_only_the_failed_assertion_on_the_retained_fixture() {
    let test = tempfile::tempdir().unwrap();
    let root = test.path().join("project's checkout");
    let fixtures = test.path().join("replay fixtures");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&fixtures).unwrap();
    git(&root, &["init", "-q"]);
    tag_writers(&root);
    let source_commit = expect_success(
        Command::new("git")
            .current_dir(&root)
            .args(["rev-parse", "v1.1.0"])
            .output()
            .unwrap(),
    );
    fs::write(
        root.join("workflows.sh"),
        include_str!("fixtures/workflows.sh"),
    )
    .unwrap();
    fs::write(
        root.join("fallback.rs"),
        "// goldfish:compat workflow-step\n",
    )
    .unwrap();
    fs::write(
        root.join("API's check.sh"),
        r#"set -eu
test "$1" = 'argument with spaces'
test "$(git -C "$GOLDFISH_SOURCE_DIR" rev-parse HEAD)" = "$(git rev-parse v1.1.0)"
test "$GOLDFISH_SOURCE:$GOLDFISH_TARGET" = 1.1.0:1.2.0
test "$(cat "$GOLDFISH_WORK_DIR/workflow")" = "$(printf '%s\n' notify dispatch)"
test -f python-environment || { echo 'missing baseline Python environment' >&2; exit 1; }
echo 'API check passed'
"#,
    )
    .unwrap();
    let change = CHANGE.replace(
        r#"["sh", "workflows.sh", "assert"]"#,
        r#"["sh", "API's check.sh", "argument with spaces"]"#,
    );
    write_policy(&root, r#"["1.1"]"#, &change, "");
    let args = ["verify", "--target", "1.2"];
    let output = goldfish_with_fixtures(&root, &fixtures, &args);
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains(&format!(
            "1.1.0 -> 1.2.0, assert workflow-step failed (source commit {})",
            source_commit.trim()
        )),
        "{stderr}"
    );
    assert!(
        stderr.contains("missing baseline Python environment"),
        "{stderr}"
    );
    assert_eq!(fs::read_dir(&fixtures).unwrap().count(), 1);

    let replay = stderr.split_once("Replay in Bash:\n").unwrap().1.trim_end();
    fs::remove_file(root.join("workflows.sh")).unwrap();
    fs::write(root.join("python-environment"), "").unwrap();
    let output = Command::new("bash").arg("-c").arg(replay).output().unwrap();
    assert_eq!(expect_success(output), "API check passed\n");
}

const EXTERNAL_CHANGE: &str = r#"
[[change]]
id = "old-client"
kind = "external-consumer"
introduced = "1.2"
last_legacy_writer = "1.1"
reason = "Old clients send the retired request format."
"#;

#[test]
fn retirement_preview_reports_blockers_and_never_takes_the_policy_lock() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    write_policy(root, r#"["1.1", "1.2"]"#, EXTERNAL_CHANGE, "");
    let config = root.join("goldfish.toml");
    let original = fs::read(&config).unwrap();
    fs::write(root.join("goldfish.toml.lock"), "busy").unwrap();
    fs::write(root.join("app.py"), "# goldfish:compat old-client\n").unwrap();
    let mut args = vec!["retire", "old-client", "--target", "1.3", "--dry-run"];
    let blocked = goldfish(root, &args);
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("app.py:1"));
    expect_failure(blocked, "retirement_evidence HTTPS link");
    args.extend(["--evidence", "https://example.com/signoff"]);
    expect_failure(goldfish(root, &args), "app.py:1");
    fs::remove_file(root.join("app.py")).unwrap();
    let preview = expect_success(goldfish(root, &args));
    assert!(preview.contains("Would set retired = \"1.3.0\""));
    assert!(preview.contains("Sign-off permits early retirement"));
    assert_eq!(fs::read(&config).unwrap(), original);
    assert_eq!(
        fs::read_to_string(root.join("goldfish.toml.lock")).unwrap(),
        "busy"
    );
}

#[test]
fn external_consumer_retires_with_signoff_instead_of_upgrade_fixtures() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    write_policy(root, r#"["1.1", "1.2"]"#, EXTERNAL_CHANGE, "");
    let mut args = vec!["retire", "old-client", "--target", "1.3"];
    expect_failure(
        goldfish(root, &args),
        "requires a retirement_evidence HTTPS link",
    );
    args.extend(["--evidence", "https://example.com/approval"]);
    expect_success(goldfish(root, &args));
    let config = root.join("goldfish.toml");
    let retirement = fs::read_to_string(&config).unwrap();
    assert!(expect_success(goldfish(root, &args)).contains("already recorded"));
    args[5] = "https://example.com/different-approval";
    expect_failure(
        goldfish(root, &args),
        "recorded retirement evidence cannot be changed",
    );
    args[3] = "1.4";
    expect_failure(goldfish(root, &args), "already retired in 1.3.0");
    assert_eq!(fs::read_to_string(&config).unwrap(), retirement);
    expect_success(goldfish(root, &["check", "--target", "1.3"]));
}

#[test]
fn strict_external_consumer_retirement_requires_clear_window_and_signoff() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let config = root.join("goldfish.toml");
    let strict_change =
        format!("require_external_consumer_window = true\n{EXTERNAL_CHANGE}window = 3\n");
    write_policy(root, r#"["1.1", "1.2", "1.3"]"#, &strict_change, "");
    commit(root);
    let active = fs::read_to_string(&config).unwrap();
    let mut retire = [
        "retire",
        "old-client",
        "--target",
        "1.4",
        "--evidence",
        "https://example.com/approval",
    ];
    let blocked = "a supported source still needs the compatibility code";
    expect_failure(goldfish(root, &retire), blocked);
    assert_eq!(fs::read_to_string(&config).unwrap(), active);

    let edited =
        format!("{active}retired = '1.4'\nretirement_evidence = 'https://example.com/approval'\n");
    fs::write(&config, &edited).unwrap();
    let check = ["check", "--target", "1.4", "--base", "HEAD"];
    expect_failure(goldfish(root, &check), blocked);
    fs::write(
        &config,
        edited.replace(
            "require_external_consumer_window = true",
            "require_external_consumer_window = false",
        ),
    )
    .unwrap();
    expect_failure(goldfish(root, &check), "change policy settings separately");

    write_policy(root, r#"["1.1", "1.2", "1.3", "1.4"]"#, &strict_change, "");
    retire[3] = "1.5";
    expect_failure(
        goldfish(root, &retire[..4]),
        "requires a retirement_evidence HTTPS link",
    );
    expect_success(goldfish(root, &retire));
    expect_success(goldfish(root, &["check", "--target", "1.5"]));
}

#[test]
fn add_appends_to_inline_change_arrays() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let config = root.join("goldfish.toml");
    let add = |id| {
        goldfish(
            root,
            &[
                "add",
                id,
                "--kind",
                "external-consumer",
                "--introduced",
                "1.2",
                "--last-legacy-writer",
                "1.1",
                "--reason",
                "Old client",
            ],
        )
    };

    let empty = format!("releases = ['1.1']\nchange = [] # keep array\n{BASE}");
    fs::write(&config, &empty).unwrap();
    expect_success(add("old-client"));
    let updated = fs::read_to_string(&config).unwrap();
    let declaration = updated.split_once("change = [").unwrap().1;
    let declaration = declaration.split_once("] # keep array").unwrap().0;
    assert!(declaration.contains("id = \"old-client\""));
    assert_eq!(updated, empty.replace("[]", &format!("[{declaration}]")));

    let multiline = format!(
        "releases = ['1.1']\nchange = [\n    {}, # keep entry\n] # keep array\n{BASE}",
        declaration.trim()
    )
    .replace('\n', "\r\n");
    fs::write(&config, &multiline).unwrap();
    expect_success(add("older-client"));
    assert_eq!(
        fs::read_to_string(config).unwrap(),
        multiline.replace(
            "\r\n] # keep array",
            &format!(
                "\r\n    {},\r\n] # keep array",
                declaration.trim().replace("old-client", "older-client")
            ),
        ),
    );
}

#[test]
fn marker_scan_ignores_binary_files_and_preserves_text_line_numbers() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    write_policy(
        root,
        r#"["1.1"]"#,
        r#"
[[change]]
id = "old-client"
kind = "external-consumer"
introduced = "1.2"
last_legacy_writer = "1.1"
reason = "Old client"
"#,
        "",
    );

    for (name, invalid_byte) in [("nul", 0), ("invalid-utf8", 255)] {
        let mut bytes = b"# goldfish:compat unknown\n# goldfish:compat-invalid\n".to_vec();
        bytes.resize(32 * 1024, b'a');
        bytes.push(invalid_byte);
        fs::write(root.join(name), bytes).unwrap();
    }
    expect_failure(
        goldfish(root, &["check", "--target", "1.2"]),
        "old-client: missing marker",
    );

    // Split a multibyte character across the scanner's read boundary.
    let source = format!("{}é\r\n# goldfish:compat old-client", " ".repeat(8191));
    fs::write(root.join("fallback.py"), source).unwrap();
    expect_success(goldfish(root, &["check", "--target", "1.2"]));
    let status = expect_success(goldfish(root, &["status", "--target", "1.2"]));
    assert!(status.contains("fallback.py:2"));
}

#[test]
fn retire_updates_only_the_selected_inline_declaration() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let config = root.join("goldfish.toml");
    let policy = format!(
        r#"releases = ["1.1", "1.2"]
change = [
    {{ id = "other", kind = "external-consumer", introduced = "1.2", last_legacy_writer = "1.1", reason = "Other client" }},
    {{ id = "old-client", kind = "external-consumer", introduced = "1.2", last_legacy_writer = "1.1", reason = "Old client", retirement_evidence = 'https://example.com/approval' }}, # keep this comment
]
{BASE}"#
    );
    fs::write(&config, &policy).unwrap();
    expect_failure(
        goldfish(root, &["retire", "missing", "--target", "1.3"]),
        "unknown compatibility change: missing",
    );
    assert_eq!(fs::read_to_string(&config).unwrap(), policy);
    expect_success(goldfish(root, &["retire", "old-client", "--target", "1.3"]));
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        policy.replace(
            "'https://example.com/approval' }",
            "'https://example.com/approval' , retired = \"1.3.0\" }"
        )
    );
}

#[test]
fn major_upgrade_bridge_uses_one_slot_in_the_window() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    write_policy(root, r#"["0.7", "0.8", "0.9", "1.0", "1.1"]"#, "", "");
    let output = expect_success(goldfish(root, &["status", "--target", "1.2"]));
    assert!(output.contains("default direct upgrade sources: 1.1.0, 1.0.0\n"));
    assert!(!output.contains("previous-major bridge"));

    write_policy(root, r#"["0.7", "0.8", "0.9", "1.0"]"#, "", "");
    let output = expect_success(goldfish(root, &["status", "--target", "1.1"]));
    assert!(output.contains("default direct upgrade sources: 1.0.0, 0.9.0\n"));
    assert!(output.contains("0.9.0: default window (2); previous-major bridge"));

    write_policy(root, r#"["0.7", "0.8", "0.9"]"#, "", "");
    let output = expect_success(goldfish(root, &["status", "--target", "1.0"]));
    assert!(output.contains("default direct upgrade sources: 0.9.0\n"));
}

#[test]
fn status_explains_a_bridge_added_by_a_longer_data_window() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    write_policy(
        root,
        r#"["1.1", "1.2", "2.0", "2.1"]"#,
        CHANGE,
        "window = 3\n",
    );
    let output = expect_success(goldfish(
        root,
        &["status", "--target", "2.2", "--json", "--review-only"],
    ));
    let report: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(report["sources"], serde_json::json!(["2.1.0", "2.0.0"]));
    assert_eq!(
        report["verification"],
        serde_json::json!({"state": "planned", "sources": [
            {"source": "2.1.0", "reasons": ["default window (2)"]},
            {"source": "2.0.0", "reasons": ["default window (2)"]},
            {"source": "1.2.0", "reasons": ["persisted-data window (3): workflow-step", "previous-major bridge"]}
        ]})
    );
}

#[test]
fn change_window_overrides_retirement_without_dropping_global_verification() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    tag_writers(root);
    fs::write(
        root.join("workflows.sh"),
        include_str!("fixtures/workflows.sh"),
    )
    .unwrap();
    let fallback = root.join("fallback.rs");
    fs::write(&fallback, "// goldfish:compat workflow-step\n").unwrap();

    let releases = r#"["1.1", "1.2", "1.3"]"#;
    write_policy(root, releases, CHANGE, "window = 0\n");
    expect_failure(
        goldfish(root, &["status", "--target", "1.4"]),
        "workflow-step: window must be positive",
    );

    write_policy(root, releases, CHANGE, "window = 3\n");
    let output = expect_success(goldfish(root, &["status", "--target", "1.4"]));
    assert!(output.contains("workflow-step: required for 1.1.0"));
    fs::write(root.join("extend-window"), "").unwrap();
    let output = expect_success(goldfish(root, &["verify", "--target", "1.4"]));
    for source in ["1.1.0", "1.2.0", "1.3.0"] {
        assert_eq!(
            output
                .matches(&format!("Verified {source} -> 1.4.0"))
                .count(),
            1
        );
    }
    let config = root.join("goldfish.toml");
    let policy = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        policy.replace(
            "allow_skipped_releases = true",
            "allow_skipped_releases = false",
        ),
    )
    .unwrap();
    fs::write(root.join("sequential"), "").unwrap();
    let output = expect_success(goldfish(root, &["status", "--target", "1.4", "--verify"]));
    assert!(output.contains("workflow-step: eligible by release window"));
    assert!(output.contains("Verified 1.3.0 -> 1.4.0"));
    assert_eq!(output.matches("Verified rejection of ").count(), 2);
    let output = goldfish(root, &["status", "--target", "1.4", "--verify", "--json"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("Verified 1.3.0 -> 1.4.0"));
    let report: serde_json::Value = serde_json::from_str(&expect_success(output)).unwrap();
    assert_eq!(
        report["verification"],
        serde_json::json!({"state": "executed", "sources": [
            {"source": "1.3.0", "reasons": ["default window (2)"]}
        ]})
    );
    fs::remove_file(root.join("sequential")).unwrap();
    fs::remove_file(root.join("extend-window")).unwrap();

    write_policy(root, releases, CHANGE, "window = 3\nretired = \"1.4\"\n");
    expect_failure(
        goldfish(root, &["check", "--target", "1.4"]),
        "a supported source still needs the compatibility code",
    );

    let releases = r#"["1.1", "1.2"]"#;
    write_policy(root, releases, CHANGE, "");
    commit(root);
    let check = ["check", "--target", "1.3", "--base", "HEAD"];
    fs::remove_file(&fallback).unwrap();
    let retirement = "window = 1\nretired = \"1.3\"\n";
    write_policy(root, releases, CHANGE, retirement);
    expect_failure(goldfish(root, &check), "change its window separately");

    fs::write(&fallback, "// goldfish:compat workflow-step\n").unwrap();
    write_policy(root, releases, CHANGE, "window = 1\n");
    // Narrowing the window makes the fallback due, which fails check by default.
    expect_failure(
        goldfish(root, &check),
        "workflow-step: remove the fallback and run goldfish retire workflow-step --target 1.3.0",
    );
    commit(root);
    fs::remove_file(fallback).unwrap();
    write_policy(root, releases, CHANGE, retirement);
    let output = expect_success(goldfish(root, &check));
    assert!(output.contains("Verified 1.1.0 -> 1.3.0"));
    assert!(output.contains("Verified 1.2.0 -> 1.3.0"));
    fs::write(root.join("lazy-migration"), "").unwrap();
    expect_failure(
        goldfish(root, &check),
        "1.1.0 -> 1.3.0, assert workflow-step",
    );
}

#[test]
fn retains_historical_declaration_after_removing_its_assertion() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let declaration = CHANGE.split_once("[[change]]").unwrap().1;
    write_policy(
        root,
        r#"["1.1", "1.2", "1.3", "1.4", "1.5"]"#,
        &format!("\n[[change]]{declaration}"),
        "retired = \"1.4\"\n",
    );
    let output = expect_success(goldfish(root, &["status", "--target", "1.6"]));
    assert!(output.contains("workflow-step: retired in 1.4.0"));
}

#[test]
fn registered_changes_enter_the_review_queue_independently() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let verification = CHANGE.split_once("[[change]]").unwrap().0;
    write_policy(root, r#"["1.1"]"#, verification, "");
    let persisted = [
        "add",
        "workflow-step",
        "--kind",
        "persisted-data",
        "--introduced",
        "1.2",
        "--last-legacy-writer",
        "1.1",
        "--reason",
        "Saved workflow needs migration",
    ];
    let path = root.join("goldfish.toml");
    let before = fs::read_to_string(&path).unwrap();
    expect_failure(
        goldfish(root, &persisted),
        "an eager migration ID is required",
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    let mut args = persisted.to_vec();
    args.extend(["--migration", "strip-check-cameras"]);
    let output = expect_success(goldfish(root, &args));
    assert!(output.contains("goldfish:compat workflow-step"));
    let external = [
        "add",
        "old-client",
        "--kind",
        "external-consumer",
        "--introduced",
        "1.2",
        "--last-legacy-writer",
        "1.1",
        "--reason",
        "Older clients use \"name\"",
        "--window",
        "3",
    ];
    expect_success(goldfish(root, &external));
    let declarations = fs::read_to_string(&path).unwrap();
    expect_failure(goldfish(root, &external), "duplicate change ID");
    assert_eq!(fs::read_to_string(&path).unwrap(), declarations);
    fs::write(
        root.join("fallback.py"),
        "# goldfish:compat workflow-step\n# goldfish:compat old-client\n",
    )
    .unwrap();
    let report = |target, filtered| {
        let mut args = vec!["status", "--json", "--target", target];
        if filtered {
            args.push("--review-only");
        }
        serde_json::from_str::<serde_json::Value>(&expect_success(goldfish(root, &args))).unwrap()
    };
    for target in ["1.2", "1.3"] {
        assert_eq!(report(target, true)["changes"], serde_json::json!([]));
        assert_eq!(
            report(target, false)["changes"][0]["requiring_sources"],
            serde_json::json!(["1.1.0"])
        );
        expect_success(goldfish(root, &["release", target]));
    }
    let queue = report("1.4", true);
    let changes = queue["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(
        changes[0]["locations"],
        serde_json::json!(["fallback.py:1"])
    );
    assert_eq!(changes[0]["window"], 2);
    assert_eq!(report("1.4", false)["changes"][1]["state"], "required");
    expect_success(goldfish(root, &["release", "1.4"]));
    let queue = report("1.5", true);
    assert_eq!(queue["changes"][1]["window"], 3);
    assert!(
        queue["changes"][1]["action"]
            .as_str()
            .unwrap()
            .contains("sign-off")
    );
}

#[test]
fn add_can_place_a_marker_at_a_source_location() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    write_policy(root, r#"["1.1"]"#, "", "");
    let config = root.join("goldfish.toml");
    let before = fs::read_to_string(&config).unwrap();
    let source = root.join("fallback.py");
    let original = "def handle():\r\n\treturn old_client()";
    fs::write(&source, original).unwrap();
    let args = [
        "add",
        "old-client",
        "--kind",
        "external-consumer",
        "--introduced",
        "1.2",
        "--last-legacy-writer",
        "1.1",
        "--reason",
        "Older clients use the old interface",
    ];
    let run = |extra: &[&str]| goldfish(root, &[args.as_slice(), extra].concat());

    expect_failure(run(&["--at", "fallback.py:3"]), "line does not exist");
    fs::write(root.join(".gitignore"), "ignored.py\n").unwrap();
    fs::write(root.join("ignored.py"), original).unwrap();
    expect_failure(run(&["--at", "ignored.py:2"]), "source file is ignored");
    fs::write(
        root.join("fallback.rs"),
        "// goldfish:compat other\nold_client();\n",
    )
    .unwrap();
    expect_failure(run(&["--at", "fallback.rs:2"]), "different or malformed");
    fs::write(root.join("fallback.sql"), "SELECT old_client();\n").unwrap();
    let sql = expect_success(run(&["--at", "fallback.sql:1", "--dry-run"]));
    assert!(sql.contains("-- goldfish:compat old-client"));
    fs::write(root.join("fallback.custom"), "old_client();\n").unwrap();
    let custom = expect_success(run(&[
        "--at",
        "fallback.custom:1",
        "--comment-prefix",
        "//",
        "--dry-run",
    ]));
    assert!(custom.contains("// goldfish:compat old-client"));
    fs::remove_file(root.join("fallback.rs")).unwrap();
    let preview = expect_success(run(&["--at", "fallback.py:2", "--dry-run"]));
    assert!(preview.contains("[[change]]"));
    assert!(preview.contains("\t# goldfish:compat old-client"));
    assert_eq!(fs::read_to_string(&config).unwrap(), before);
    assert_eq!(fs::read_to_string(&source).unwrap(), original);

    expect_success(run(&["--at", "fallback.py:2"]));
    expect_failure(run(&["--at", "fallback.py:2"]), "duplicate change ID");
    assert_eq!(
        fs::read_to_string(&source).unwrap(),
        "def handle():\r\n\t# goldfish:compat old-client\r\n\treturn old_client()"
    );
    expect_success(goldfish(root, &["check", "--target", "1.2"]));
}

#[test]
fn counted_retirement_validates_all_blocks_before_removing_any() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    write_policy(root, r#"["1.1"]"#, "", "");
    let first = root.join("a.py");
    let second = root.join("z.py");
    let config = root.join("goldfish.toml");
    fs::write(
        &first,
        "start()\r\nold()\r\n\r\nfinish()\r\nold_again()\r\n",
    )
    .unwrap();
    fs::write(&second, "start()\nold()\nfinish()").unwrap();
    let add = [
        "add",
        "old-client",
        "--kind",
        "external-consumer",
        "--introduced",
        "1.2",
        "--last-legacy-writer",
        "1.1",
        "--reason",
        "Old client",
        "--at",
        "a.py:2",
        "--lines",
    ];
    expect_failure(
        goldfish(root, &[add.as_slice(), &["9"]].concat()),
        "beyond the end",
    );
    expect_success(goldfish(root, &[add.as_slice(), &["2"]].concat()));
    let mark = |at, count| goldfish(root, &["mark", "old-client", "--at", at, "--lines", count]);
    expect_success(mark("a.py:6", "1"));
    expect_failure(mark("a.py:2", "4"), "contains another Goldfish marker");
    fs::write(
        &second,
        "start()\n# goldfish:compat old-client\nold()\nfinish()",
    )
    .unwrap();
    expect_success(goldfish(root, &["check", "--target", "1.2"]));
    let first_marked = fs::read_to_string(&first).unwrap();
    assert!(first_marked.contains("# goldfish:compat old-client lines=2 sha256="));
    let policy = fs::read_to_string(&config).unwrap();
    let mut retire = vec!["retire", "old-client", "--target", "1.3", "--remove"];
    expect_failure(goldfish(root, &retire), "retirement_evidence");
    retire.extend(["--evidence", "https://example.com/approval"]);
    expect_failure(goldfish(root, &retire), "plain marker");
    expect_success(mark("z.py:3", "1"));
    let second_marked = fs::read_to_string(&second).unwrap();
    let drifted = second_marked.replace("old()\n", "old()\nmore_old()\n");
    fs::write(&second, &drifted).unwrap();
    expect_failure(goldfish(root, &retire), "checksum mismatch");
    assert_eq!(fs::read_to_string(&first).unwrap(), first_marked);
    assert_eq!(fs::read_to_string(&second).unwrap(), drifted);
    assert_eq!(fs::read_to_string(&config).unwrap(), policy);
    expect_success(mark("z.py:2", "2"));
    let refreshed = fs::read_to_string(&second).unwrap();
    let preview = expect_success(goldfish(
        root,
        &[retire.as_slice(), &["--dry-run"]].concat(),
    ));
    assert!(preview.contains("Would delete at a.py:2:"));
    assert!(preview.contains("-more_old()"));
    assert_eq!(fs::read_to_string(&first).unwrap(), first_marked);
    assert_eq!(fs::read_to_string(&second).unwrap(), refreshed);
    assert_eq!(fs::read_to_string(&config).unwrap(), policy);
    commit(root);
    expect_success(goldfish(root, &retire));
    assert_eq!(
        fs::read_to_string(&first).unwrap(),
        "start()\r\nfinish()\r\n"
    );
    assert_eq!(fs::read_to_string(&second).unwrap(), "start()\nfinish()");
    assert!(expect_success(goldfish(root, &retire)).contains("already recorded"));
    expect_success(goldfish(
        root,
        &["check", "--target", "1.3", "--base", "HEAD"],
    ));
}

#[test]
fn init_does_not_overwrite_existing_policy() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    expect_success(goldfish(root, &["init"]));
    expect_success(goldfish(root, &["check", "--target", "v1.1"]));
    expect_failure(goldfish(root, &["init"]), "goldfish.toml");
}

#[test]
fn release_appends_to_the_history_and_leaves_other_policy_text_intact() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let path = root.join("goldfish.toml");
    expect_success(goldfish(root, &["init"]));
    let starter = fs::read_to_string(&path).unwrap();
    expect_success(goldfish(root, &["release", "v1.1", "--date", "2026-01-01"]));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!(
            "{}\n[release_dates]\n\"1.1.0\" = \"2026-01-01\"\n",
            starter.replace("releases = []", r#"releases = ["1.1.0"]"#)
        )
    );

    let original = starter.replace(
        "releases = []",
        "'releases' = [\r\n  '1.1', # first release\r\n] # published versions",
    );
    fs::write(&path, &original).unwrap();
    expect_success(goldfish(root, &["release", "1.3", "--date", "2026-02-01"]));
    let updated = original.replace(
        "] # published versions",
        "  \"1.3.0\",\r\n] # published versions",
    ) + "\n[release_dates]\n\"1.3.0\" = \"2026-02-01\"\n";
    assert_eq!(fs::read_to_string(&path).unwrap(), updated);

    expect_success(goldfish(root, &["release", "v1.1.0"]));
    expect_failure(goldfish(root, &["release", "1.2"]), "release history");
    expect_success(goldfish(root, &["release", "1.3.1"]));
    assert_eq!(fs::read_to_string(&path).unwrap(), updated);

    expect_success(goldfish(
        root,
        &[
            "add",
            "old-client",
            "--kind",
            "external-consumer",
            "--introduced",
            "1.4",
            "--last-legacy-writer",
            "1.3",
            "--reason",
            "Older clients use the old interface",
        ],
    ));
    let with_change = fs::read_to_string(&path).unwrap();
    expect_failure(goldfish(root, &["release", "1.5"]), "record release 1.5.0");
    assert_eq!(fs::read_to_string(&path).unwrap(), with_change);
    expect_success(goldfish(root, &["release", "1.4"]));
    expect_success(goldfish(root, &["release", "1.5"]));
}

#[test]
fn stable_build_metadata_does_not_create_compatibility_releases() {
    for (unit, first, after_patch) in [
        ("minor", "1.2.0", vec!["1.2.0"]),
        ("patch", "1.2.3", vec!["1.2.3", "1.2.4"]),
    ] {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let path = root.join("goldfish.toml");
        expect_success(goldfish(root, &["init"]));
        let starter = fs::read_to_string(&path).unwrap().replace(
            "release_unit = \"minor\"",
            &format!("release_unit = \"{unit}\""),
        );
        fs::write(&path, &starter).unwrap();

        expect_success(goldfish(root, &["release", "v1.2.3+ci.42"]));
        let recorded = fs::read_to_string(&path).unwrap();
        let policy = goldfish::policy::Policy::parse(&recorded).unwrap();
        let now = goldfish::policy::ReleaseDate::today();
        let stored = policy.release_dates[&first.parse().unwrap()];
        assert!((0..=1).contains(&now.days_since(stored)));
        expect_success(goldfish(root, &["release", "1.2.3+43"]));
        assert_eq!(fs::read_to_string(&path).unwrap(), recorded);

        expect_success(goldfish(root, &["release", "1.2.4+44"]));
        expect_failure(
            goldfish(root, &["release", "1.3.0-rc.1+45"]),
            "expected a stable release",
        );
        expect_failure(goldfish(root, &["release", "1.3.0+"]), "invalid value");
        assert_eq!(
            goldfish::policy::Policy::parse(&fs::read_to_string(&path).unwrap())
                .unwrap()
                .releases
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            after_patch
        );

        let plain = expect_success(goldfish(root, &["status", "--target", "1.3", "--json"]));
        let with_build = expect_success(goldfish(
            root,
            &["status", "--target", "1.3.0+45", "--json"],
        ));
        assert_eq!(plain, with_build);
        if unit == "minor" {
            let with_patch = expect_success(goldfish(
                root,
                &["status", "--target", "1.3.2+45", "--json"],
            ));
            assert_eq!(plain, with_patch);
        }
    }
}

#[cfg(feature = "github-issues")]
#[test]
fn previews_and_publishes_one_issue_for_an_eligible_fallback() {
    use std::os::unix::fs::PermissionsExt;

    let repo = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let policy = format!("{BASE}\n[github_issues]\nrepository = \"example/project\"\n{CHANGE}");
    fs::write(
        root.join("goldfish.toml"),
        format!("releases = [\"1.1\", \"1.2\", \"1.3\"]\n{policy}"),
    )
    .unwrap();
    fs::write(
        root.join("fallback.py"),
        "# goldfish:compat workflow-step\nprint('legacy')\n",
    )
    .unwrap();

    fs::write(
        root.join("worker.py"),
        "import sys\r\n# goldfish:compat workflow-step\r\n# 1\r\n# 2\r\n# 3\r\n# 4\r\n# 5\r\n# outside excerpt\r\n",
    )
    .unwrap();

    let gh = bin.path().join("gh");
    fs::write(
        &gh,
        r#"#!/bin/sh
set -eu
if [ "$4" = '--paginate' ]; then
    [ "$5" = 'repos/example/project/issues?state=all&per_page=100' ]
    if [ -f issue-key ]; then cat issue-key; fi
else
    [ "$4" = '--method' ] && [ "$5" = 'POST' ] && [ "$6" = 'repos/example/project/issues' ]
    test ! -f issue-key
    printf '%s\n' '<!-- goldfish:retirement:workflow-step -->' > issue-key
    printf '%s\n' 'https://github.com/example/project/issues/42'
fi
"#,
    )
    .unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin.path().to_path_buf())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let issue_command = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_goldfish"))
            .env("PATH", &path)
            .arg("--root")
            .arg(root)
            .arg("issues")
            .args(args)
            .output()
            .unwrap()
    };

    let early = expect_success(issue_command(&["--target", "1.3", "--publish"]));
    assert!(early.contains("No fallbacks"));
    fs::write(
        root.join("goldfish.toml"),
        format!("releases = [\"1.1\", \"1.2\", \"1.3\"]\n{policy}window = 1\n"),
    )
    .unwrap();
    let preview = expect_success(issue_command(&[]));
    assert!(preview.contains("Compatibility window: 1"));
    assert!(preview.contains("Upgrade sources to verify: 1.2.0, 1.1.0"));
    expect_failure(
        issue_command(&["--target", "1.4", "--publish"]),
        "not listed as a published release",
    );
    assert!(!root.join("issue-key").exists());

    fs::write(
        root.join("goldfish.toml"),
        format!("releases = [\"1.1\", \"1.2\", \"1.3\", \"1.4\"]\n{policy}"),
    )
    .unwrap();
    let preview = expect_success(issue_command(&[]));
    assert!(preview.contains("Would propose in example/project"));
    assert!(preview.contains(
        "` fallback.py:1 `\n\n```\n# goldfish:compat workflow-step\nprint('legacy')\n```"
    ));
    assert!(preview.contains(
        "` worker.py:2 `\n\n```\n# goldfish:compat workflow-step\n# 1\n# 2\n# 3\n# 4\n# 5\n```"
    ));
    assert!(!root.join("issue-key").exists());

    let publish = ["--target", "1.4", "--publish"];
    assert!(expect_success(issue_command(&publish)).contains("/issues/42"));
    assert!(expect_success(issue_command(&publish)).contains("issue already exists"));

    fs::remove_file(root.join("issue-key")).unwrap();
    fs::write(
        root.join("goldfish.toml"),
        format!("releases = [\"1.1\", \"1.2\", \"1.3\"]\n[release_dates]\n\"1.1\" = \"2024-02-28\"\n\"1.2\" = \"2024-02-29\"\n\"1.3\" = \"2024-03-01\"\n{policy}")
            .replace("window = 2", "window_days = 2"),
    ).unwrap();
    assert!(
        expect_success(issue_command(&["--as-of", "2024-03-01", "--publish"]))
            .contains("No fallbacks")
    );
    assert!(!root.join("issue-key").exists());
    let publish = ["--as-of", "2024-03-02", "--publish"];
    assert!(expect_success(issue_command(&publish)).contains("/issues/42"));
    assert!(expect_success(issue_command(&publish)).contains("issue already exists"));
}

const FORECAST_CHANGES: &str = r#"
[[change]]
id = "default-window"
kind = "external-consumer"
introduced = "1.2"
last_legacy_writer = "1.1"
reason = "Version 1.1 clients still send the old field."

[[change]]
id = "longer-window"
kind = "external-consumer"
introduced = "1.2"
last_legacy_writer = "1.1"
reason = "Version 1.1 exports are read for three releases."
window = 3

[[change]]
id = "already-due"
kind = "external-consumer"
introduced = "1.1"
last_legacy_writer = "1.0"
reason = "Version 1.0 clients use the old header."
window = 1

[[change]]
id = "retired-early"
kind = "external-consumer"
introduced = "1.1"
last_legacy_writer = "1.0"
reason = "Version 1.0 clients used the old route."
retired = "1.2"
retirement_evidence = "https://example.com/signoff"

[[change]]
id = "future-change"
kind = "external-consumer"
introduced = "1.4"
last_legacy_writer = "1.2"
reason = "Version 1.2 clients will keep the old enum."
"#;

fn forecast_json(root: &Path, args: &[&str]) -> serde_json::Value {
    let mut full = vec!["forecast", "--json"];
    full.extend(args);
    serde_json::from_str(&expect_success(goldfish(root, &full))).unwrap()
}

/// Summarize JSON rows as "target +newly =remaining".
fn forecast_rows(report: &serde_json::Value) -> Vec<String> {
    report["releases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            format!(
                "{} +{} ={}",
                row["target"].as_str().unwrap(),
                row["newly_eligible"].as_array().unwrap().len(),
                row["remaining_required"].as_u64().unwrap()
            )
        })
        .collect()
}

#[test]
fn forecast_projects_first_review_release_per_change() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    write_policy(root, r#"["1.0", "1.1", "1.2"]"#, FORECAST_CHANGES, "");
    assert_eq!(
        forecast_json(root, &[]),
        serde_json::json!({
            "latest": "1.2.0",
            "release_unit": "minor",
            "already_due": ["already-due"],
            "releases": [
                {"target": "1.3.0", "newly_eligible": [], "remaining_required": 2},
                {"target": "1.4.0", "newly_eligible": ["default-window"], "remaining_required": 2},
                {"target": "1.5.0", "newly_eligible": ["longer-window", "future-change"],
                    "remaining_required": 0},
                {"target": "1.6.0", "newly_eligible": [], "remaining_required": 0}
            ]
        })
    );
    assert_eq!(
        forecast_rows(&forecast_json(root, &["--next", "1"])),
        ["1.3.0 +0 =2"]
    );
}

#[test]
fn forecast_text_lists_each_fallback_once_with_assumptions() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let change = FORECAST_CHANGES.split("\n[[change]]").nth(1).unwrap();
    write_policy(
        root,
        r#"["1.1", "1.2"]"#,
        &format!("\n[[change]]{change}"),
        "",
    );
    let output = expect_success(goldfish(root, &["forecast"]));
    let lines: Vec<Vec<&str>> = output
        .lines()
        .map(|line| line.split_whitespace().collect())
        .collect();
    assert_eq!(
        output.lines().next(),
        Some("Forecast after 1.2.0 (minor releases, next 4)")
    );
    assert!(output.contains("Already due for removal review at 1.2.0: none\n"));
    assert!(output.contains("RELEASE  NEWLY ELIGIBLE  REMAINING REQUIRED  IDS\n"));
    assert_eq!(lines[3], ["1.3.0", "0", "1", "-"]);
    assert_eq!(lines[4], ["1.4.0", "1", "0", "default-window"]);
    assert_eq!(lines[5], ["1.5.0", "0", "0", "-"]);
    assert_eq!(lines[6], ["1.6.0", "0", "0", "-"]);
    assert_eq!(output.matches("default-window").count(), 1);
    assert!(output.contains("under the current policy"));
    assert!(output.contains("not sign-off or verification"));
    assert!(output.contains("retirement evidence or a verified upgrade"));
}

#[test]
fn forecast_respects_patch_units_skips_and_major_bridge() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let policy = |releases: &str, unit: &str, skips: bool, change: &str| {
        fs::write(
            root.join("goldfish.toml"),
            format!(
                "releases = {releases}\n[upgrade]\nwindow = 2\nrelease_unit = \"{unit}\"\n\
                 allow_skipped_releases = {skips}\n[compat]\nrequire_marker = true\n\
                 require_eager_migration = true\n[[change]]\nid = \"fallback\"\n\
                 kind = \"external-consumer\"\nreason = \"Old clients.\"\n{change}"
            ),
        )
        .unwrap();
    };

    policy(
        r#"["1.0.0", "1.0.1"]"#,
        "patch",
        true,
        "introduced = \"1.0.1\"\nlast_legacy_writer = \"1.0.0\"\n",
    );
    let report = forecast_json(root, &["--next", "3"]);
    assert_eq!(report["release_unit"], "patch");
    assert_eq!(
        forecast_rows(&report),
        ["1.0.2 +0 =1", "1.0.3 +1 =0", "1.0.4 +0 =0"]
    );

    // Without skipped releases only the immediately preceding release is a source.
    policy(
        r#"["1.1", "1.2"]"#,
        "minor",
        false,
        "introduced = \"1.2\"\nlast_legacy_writer = \"1.1\"\nwindow = 3\n",
    );
    assert_eq!(
        forecast_rows(&forecast_json(root, &["--next", "2"])),
        ["1.3.0 +1 =0", "1.4.0 +0 =0"]
    );

    // The last 1.x release bridges into 2.x and occupies one window slot.
    policy(
        r#"["1.4", "2.0"]"#,
        "minor",
        true,
        "introduced = \"2.0\"\nlast_legacy_writer = \"1.4\"\nwindow = 3\n",
    );
    assert_eq!(
        forecast_rows(&forecast_json(root, &["--next", "3"])),
        ["2.1.0 +0 =1", "2.2.0 +0 =1", "2.3.0 +1 =0"]
    );
}

#[test]
fn forecast_rejects_missing_history_bad_horizons_and_overflow() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    write_policy(root, "[]", "", "");
    expect_failure(goldfish(root, &["forecast"]), "no published releases");

    write_policy(root, r#"["1.1"]"#, "", "");
    for horizon in ["0", "101", "four"] {
        expect_failure(goldfish(root, &["forecast", "--next", horizon]), "--next");
    }
    let report = forecast_json(root, &["--next", "100"]);
    assert_eq!(report["releases"][99]["target"], "1.101.0");

    write_policy(root, r#"["1.18446744073709551614"]"#, "", "");
    let output = goldfish(root, &["forecast", "--next", "2", "--json"]);
    assert!(output.stdout.is_empty());
    expect_failure(output, "cannot forecast past 1.18446744073709551615.0");
}

#[test]
fn forecast_is_read_only_without_git_markers_or_hooks() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    // No Git repository, markers or workflows.sh: any scan, check or hook would fail.
    write_policy(root, r#"["1.1", "1.2"]"#, CHANGE, "");
    let path = root.join("goldfish.toml");
    let before = fs::read(&path).unwrap();
    let report = forecast_json(root, &["--next", "2"]);
    assert_eq!(forecast_rows(&report), ["1.3.0 +0 =1", "1.4.0 +1 =0"]);
    assert_eq!(
        report["releases"][1]["newly_eligible"],
        serde_json::json!(["workflow-step"])
    );
    expect_success(goldfish(root, &["forecast"]));
    assert_eq!(fs::read(&path).unwrap(), before);
    let entries: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, ["goldfish.toml"]);
}

#[test]
fn explain_reports_lifecycle_states_and_matches_review_forecast() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    write_policy(root, r#"["1.0", "1.1", "1.2"]"#, FORECAST_CHANGES, "");

    let explain = |id, target| -> serde_json::Value {
        serde_json::from_str(&expect_success(goldfish(
            root,
            &["explain", id, "--target", target, "--json"],
        )))
        .unwrap()
    };
    let required = explain("default-window", "v1.3.2+42");
    assert_eq!(required["target"], "1.3.0");
    assert_eq!(required["state"], "required");
    assert_eq!(
        required["reason"],
        "Version 1.1 clients still send the old field."
    );
    assert_eq!(required["window"], 2);
    assert_eq!(
        required["supported_sources"],
        serde_json::json!(["1.2.0", "1.1.0"])
    );
    assert_eq!(required["requiring_sources"], serde_json::json!(["1.1.0"]));
    assert_eq!(required["sign_off_required"], true);
    assert_eq!(required["window_required_for_retirement"], false);

    let forecast = forecast_json(root, &["--next", "2"]);
    let review = &forecast["releases"][1];
    assert_eq!(
        review["newly_eligible"],
        serde_json::json!(["default-window"])
    );
    assert_eq!(required["projected_review"], review["target"]);
    assert_eq!(explain("longer-window", "1.3")["projected_review"], "1.5.0");

    let due = explain("already-due", "1.3");
    let status: serde_json::Value = serde_json::from_str(&expect_success(goldfish(
        root,
        &["status", "--target", "1.3", "--review-only", "--json"],
    )))
    .unwrap();
    assert_eq!(due["state"], "review");
    assert_eq!(due["state"], status["changes"][0]["state"]);
    assert_eq!(due["id"], status["changes"][0]["id"]);
    assert_eq!(due["projected_review"], "1.3.0");

    let future = explain("future-change", "1.3");
    assert_eq!(future["state"], "not-introduced");
    assert_eq!(future["projected_review"], "1.5.0");
    let retired = explain("retired-early", "1.2");
    assert_eq!(retired["state"], "retired");
    assert_eq!(retired["retired"], "1.2.0");
    assert_eq!(
        retired["retirement_evidence"],
        "https://example.com/signoff"
    );
    assert!(retired["projected_review"].is_null());

    expect_failure(
        goldfish(root, &["explain", "missing", "--target", "1.3"]),
        "unknown compatibility change: missing",
    );
    expect_failure(
        goldfish(root, &["explain", "default-window", "--target", "1.1"]),
        "predates the latest published release",
    );
}

#[test]
fn explain_is_read_only_and_respects_retirement_policy() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    write_policy(root, r#"["1.1", "1.2"]"#, CHANGE, "");
    let path = root.join("goldfish.toml");
    let before = fs::read(&path).unwrap();
    let output = expect_success(goldfish(
        root,
        &["explain", "workflow-step", "--target", "1.3"],
    ));
    for text in [
        "Still required",
        "Projected review:   1.4.0",
        "Verify upgrades with the fallback removed",
    ] {
        assert!(output.contains(text), "missing {text:?} in {output}");
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);

    let policy = format!("releases = [\"1.0.0\", \"1.0.1\"]\n{BASE}")
        .replace("\"minor\"", "\"patch\"")
        .replace(
            "allow_skipped_releases = true",
            "allow_skipped_releases = false",
        );
    fs::write(
        &path,
        format!(
            r#"{policy}
require_external_consumer_window = true

[[change]]
id = "fallback"
kind = "external-consumer"
introduced = "1.0.1"
last_legacy_writer = "1.0.0"
reason = "Old clients."
window = 3
"#
        ),
    )
    .unwrap();
    let report: serde_json::Value = serde_json::from_str(&expect_success(goldfish(
        root,
        &["explain", "fallback", "--target", "1.0.1", "--json"],
    )))
    .unwrap();
    assert_eq!(report["release_unit"], "patch");
    assert_eq!(report["window"], 3);
    assert_eq!(report["allow_skipped_releases"], false);
    assert_eq!(report["projected_review"], "1.0.2");
    assert_eq!(report["window_required_for_retirement"], true);
}

const DUE_CHANGES: &str = r#"
[[change]]
id = "old-client"
kind = "external-consumer"
introduced = "1.2"
last_legacy_writer = "1.1"
reason = "Old clients send the retired request format."

[[change]]
id = "old-header"
kind = "external-consumer"
introduced = "1.2"
last_legacy_writer = "1.1"
reason = "Old proxies send the retired header."

[[change]]
id = "recent-client"
kind = "external-consumer"
introduced = "1.3"
last_legacy_writer = "1.2"
reason = "Clients from 1.2 send the previous request format."
"#;

fn with_on_due(policy: &str, on_due: Option<&str>) -> String {
    match on_due {
        Some(value) => policy.replace("[compat]\n", &format!("[compat]\non_due = {value}\n")),
        None => policy.to_owned(),
    }
}

/// Write a policy with three published releases and markers for every change in DUE_CHANGES.
fn due_repository(on_due: Option<&str>) -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let policy = format!("releases = [\"1.1\", \"1.2\", \"1.3\"]\n{BASE}{DUE_CHANGES}");
    fs::write(root.join("goldfish.toml"), with_on_due(&policy, on_due)).unwrap();
    for id in ["old-client", "old-header", "recent-client"] {
        fs::write(
            root.join(format!("{id}.py")),
            format!("# goldfish:compat {id}\n"),
        )
        .unwrap();
    }
    repo
}

fn goldfish_actions(root: &Path, args: &[&str], actions: bool) -> Output {
    let fixtures = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_goldfish"));
    command
        .env("TMPDIR", fixtures.path())
        .env_remove("GITHUB_ACTIONS");
    if actions {
        command.env("GITHUB_ACTIONS", "true");
    }
    command.arg("--root").arg(root).args(args).output().unwrap()
}

fn expect_due_failure(output: Output, due: &[&str], not_due: &[&str]) -> String {
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        !output.status.success(),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    assert!(!stdout.contains("Compatibility policy passed"), "{stdout}");
    assert!(stderr.contains("due for removal review"), "{stderr}");
    for id in due {
        assert!(
            stderr.contains(&format!("{id}: remove the fallback")),
            "expected {id} in {stderr}"
        );
        assert!(
            stderr.contains(&format!("goldfish retire {id}")),
            "expected retire action for {id} in {stderr}"
        );
    }
    for id in not_due {
        assert!(!stderr.contains(id), "unexpected {id} in {stderr}");
    }
    stderr
}

#[test]
fn check_fails_by_default_for_every_due_fallback_at_the_release_boundary() {
    for on_due in [None, Some("\"fail\"")] {
        let repo = due_repository(on_due);
        let root = repo.path();
        // At 1.3 the two-release window still includes 1.1, so nothing is due yet.
        let passed = expect_success(goldfish_actions(root, &["check", "--target", "1.3"], false));
        assert!(passed.contains("Compatibility policy passed for 1.3.0"));
        // At 1.4 the window is 1.3 and 1.2: both 1.1 fallbacks are due, 1.2 is still needed.
        let stderr = expect_due_failure(
            goldfish_actions(root, &["check", "--target", "1.4"], false),
            &["old-client", "old-header"],
            &["recent-client"],
        );
        assert!(stderr.contains("2 fallbacks due for removal review at 1.4.0"));
        assert!(stderr.contains("on_due = \"warn\""));
        // The Actions environment does not change fail mode's exit status.
        expect_due_failure(
            goldfish_actions(root, &["check", "--target", "1.4"], true),
            &["old-client", "old-header"],
            &["recent-client"],
        );
        // Once 1.4 is published, the window at 1.5 is 1.4 and 1.3 and the 1.2 fallback is due.
        expect_success(goldfish(root, &["release", "1.4"]));
        expect_due_failure(
            goldfish_actions(root, &["check", "--target", "1.5"], false),
            &["old-client", "old-header", "recent-client"],
            &[],
        );
    }
}

#[test]
fn check_warns_for_due_fallbacks_when_the_project_opts_in() {
    let repo = due_repository(Some("\"warn\""));
    let root = repo.path();
    let output = goldfish_actions(root, &["check", "--target", "1.4"], false);
    let stderr = String::from_utf8(output.stderr.clone()).unwrap();
    let stdout = expect_success(output);
    assert!(stdout.contains("Compatibility policy passed for 1.4.0"));
    assert!(!stdout.contains("::warning"), "{stdout}");
    for id in ["old-client", "old-header"] {
        assert!(
            stderr.contains(&format!(
                "warning: {id} is due for removal review at 1.4.0; remove the fallback and run goldfish retire {id} --target 1.4.0"
            )),
            "{stderr}"
        );
    }
    assert!(!stderr.contains("recent-client"), "{stderr}");

    let output = goldfish_actions(root, &["check", "--target", "1.4"], true);
    let stderr = String::from_utf8(output.stderr.clone()).unwrap();
    let stdout = expect_success(output);
    assert!(stdout.contains("Compatibility policy passed for 1.4.0"));
    for id in ["old-client", "old-header"] {
        assert!(
            stderr.contains(&format!("warning: {id} is due")),
            "{stderr}"
        );
        assert!(
            stdout.contains(&format!(
                "::warning title=Goldfish due fallback::{id} is due for removal review at 1.4.0; remove the fallback and run goldfish retire {id} --target 1.4.0\n"
            )),
            "{stdout}"
        );
    }
    assert!(!stdout.contains("recent-client"), "{stdout}");
    // No annotation while nothing is due.
    let quiet = expect_success(goldfish_actions(root, &["check", "--target", "1.3"], true));
    assert!(!quiet.contains("::warning"), "{quiet}");
}

#[test]
fn warn_mode_still_fails_unrelated_violations() {
    let repo = due_repository(Some("\"warn\""));
    let root = repo.path();
    fs::remove_file(root.join("recent-client.py")).unwrap();
    expect_failure(
        goldfish_actions(root, &["check", "--target", "1.4"], true),
        "recent-client: missing marker",
    );
    fs::write(
        root.join("recent-client.py"),
        "# goldfish:compat recent-client\n",
    )
    .unwrap();
    commit(root);
    let path = root.join("goldfish.toml");
    let policy = fs::read_to_string(&path).unwrap();
    let header = policy.find("[[change]]\nid = \"old-header\"").unwrap();
    let recent = policy.find("[[change]]\nid = \"recent-client\"").unwrap();
    fs::write(&path, format!("{}{}", &policy[..header], &policy[recent..])).unwrap();
    fs::remove_file(root.join("old-header.py")).unwrap();
    expect_failure(
        goldfish_actions(root, &["check", "--target", "1.4", "--base", "HEAD"], true),
        "old-header: declaration removed",
    );
}

#[test]
fn retired_fallbacks_leave_the_due_list() {
    let repo = due_repository(None);
    let root = repo.path();
    fs::remove_file(root.join("old-client.py")).unwrap();
    expect_success(goldfish(
        root,
        &[
            "retire",
            "old-client",
            "--target",
            "1.4",
            "--evidence",
            "https://example.com/approval",
        ],
    ));
    expect_due_failure(
        goldfish_actions(root, &["check", "--target", "1.4"], false),
        &["old-header"],
        &["old-client", "recent-client"],
    );
    fs::remove_file(root.join("old-header.py")).unwrap();
    expect_success(goldfish(
        root,
        &[
            "retire",
            "old-header",
            "--target",
            "1.4",
            "--evidence",
            "https://example.com/approval",
        ],
    ));
    let passed = expect_success(goldfish_actions(root, &["check", "--target", "1.4"], false));
    assert!(passed.contains("Compatibility policy passed for 1.4.0"));
}

#[test]
fn day_window_due_check_follows_the_evaluation_date() {
    for (on_due, warn) in [(None, false), (Some("\"warn\""), true)] {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        git(root, &["init", "-q"]);
        let policy = format!("{DATED_HISTORY}{BASE}{EXTERNAL_CHANGE}")
            .replace("window = 2", "window_days = 2");
        fs::write(root.join("goldfish.toml"), with_on_due(&policy, on_due)).unwrap();
        fs::write(root.join("fallback.py"), "# goldfish:compat old-client\n").unwrap();
        // 1.1 was published on 2024-02-28 and is supported through day 2.
        let output = goldfish_actions(
            root,
            &["check", "--target", "1.3", "--as-of", "2024-03-01"],
            true,
        );
        let stderr = String::from_utf8(output.stderr.clone()).unwrap();
        let stdout = expect_success(output);
        assert!(stdout.contains("Compatibility policy passed for 1.3.0"));
        assert!(!stdout.contains("::warning") && !stderr.contains("old-client"));
        let due = ["check", "--target", "1.3", "--as-of", "2024-03-02"];
        if warn {
            let output = goldfish_actions(root, &due, true);
            let stderr = String::from_utf8(output.stderr.clone()).unwrap();
            let stdout = expect_success(output);
            assert!(stderr.contains("warning: old-client is due for removal review at 1.3.0"));
            assert!(stdout.contains("::warning title=Goldfish due fallback::old-client is due"));
            assert!(stdout.contains("Compatibility policy passed for 1.3.0"));
        } else {
            let stderr =
                expect_due_failure(goldfish_actions(root, &due, false), &["old-client"], &[]);
            assert!(stderr.contains("1 fallback due for removal review at 1.3.0"));
        }
        // The release date, not --as-of, decides a published target.
        expect_success(goldfish_actions(root, &["check", "--target", "1.2"], false));
    }
}

#[test]
fn invalid_on_due_settings_are_rejected() {
    for value in ["\"ignore\"", "\"Warn\"", "true", "1"] {
        let repo = due_repository(Some(value));
        let root = repo.path();
        let output = goldfish_actions(root, &["check", "--target", "1.3"], false);
        let stderr = String::from_utf8(output.stderr.clone()).unwrap();
        expect_failure(output, "invalid Goldfish policy");
        assert!(stderr.contains("on_due"), "{stderr}");
        expect_failure(
            goldfish(root, &["status", "--target", "1.3"]),
            "invalid Goldfish policy",
        );
    }
}

#[test]
fn informational_commands_ignore_the_due_policy() {
    let repo = due_repository(None);
    let root = repo.path();
    let review = expect_success(goldfish(
        root,
        &["status", "--target", "1.4", "--review-only"],
    ));
    assert!(review.contains("old-client") && review.contains("old-header"));
    assert!(!review.contains("recent-client"));
    let explained = expect_success(goldfish(
        root,
        &["explain", "old-client", "--target", "1.4"],
    ));
    assert!(explained.contains("old-client"));
    expect_success(goldfish(root, &["forecast", "--next", "2"]));
    expect_success(goldfish(root, &["doctor", "--target", "1.4"]));
    commit(root);
    expect_success(goldfish(
        root,
        &["diff", "--base", "HEAD", "--target", "1.4"],
    ));
}
