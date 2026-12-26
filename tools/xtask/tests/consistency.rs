// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Repository consistency: release callers, their documents, the AI register and the plugin.
//!
//! Each check holds a document or manifest to the file it describes. They drift
//! silently when one moves without the other, and some would otherwise show up
//! only after a tag is pushed or a plugin is installed.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use regex::Regex;
use serde_json::{Value, json};
use yaml_rust2::{Yaml, YamlLoader};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn workflows() -> PathBuf {
    root().join(".github/workflows")
}

/// File names in `dir` that start with `prefix` and end with `suffix`, sorted.
fn names(dir: &Path, prefix: &str, suffix: &str) -> Vec<String> {
    let mut found: Vec<String> = fs::read_dir(dir)
        .expect("read_dir")
        .map(|entry| entry.expect("entry").file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(prefix) && name.ends_with(suffix))
        .collect();
    found.sort();
    found
}

fn toml_file(path: &Path) -> toml::Table {
    read(path)
        .parse()
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn yaml_file(path: &Path) -> Value {
    let mut documents = YamlLoader::load_from_str(&read(path)).expect("YAML");
    assert_eq!(documents.len(), 1, "{}", path.display());
    to_json(&documents.remove(0))
}

/// YAML as JSON, so a whole mapping compares with one `json!` literal.
fn to_json(yaml: &Yaml) -> Value {
    match yaml {
        Yaml::String(text) => Value::String(text.clone()),
        Yaml::Integer(number) => json!(number),
        Yaml::Real(text) => serde_json::from_str(text).expect("YAML real"),
        Yaml::Boolean(flag) => Value::Bool(*flag),
        Yaml::Null => Value::Null,
        Yaml::Array(items) => items.iter().map(to_json).collect(),
        Yaml::Hash(map) => map
            .iter()
            .map(|(key, value)| (key.as_str().expect("string key").to_owned(), to_json(value)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        other => panic!("unsupported YAML node {other:?}"),
    }
}

/// Every `*/*/RELEASING.md`, sorted.
fn recipes() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for top in fs::read_dir(root())
        .expect("root")
        .map(|entry| entry.expect("entry").path())
    {
        if top.is_dir() {
            for leaf in fs::read_dir(&top)
                .expect("dir")
                .map(|entry| entry.expect("entry").path())
            {
                if leaf.join("RELEASING.md").is_file() {
                    found.push(leaf.join("RELEASING.md"));
                }
            }
        }
    }
    found.sort();
    found
}

// ---- docs/ai-register-entries.md ----

fn package_version(directory: &str) -> String {
    let cargo = root().join("packages").join(directory).join("Cargo.toml");
    toml_file(&cargo)["package"]["version"]
        .as_str()
        .expect("version")
        .to_owned()
}

#[test]
fn every_ai_register_entry_names_its_components_current_version() {
    let row = Regex::new(
        r"(?m)^\| Name and version \| \[[^\]]+\]\(\.\./packages/([a-z0-9-]+)/README\.md\)[^|]*? (\d+\.\d+\.\d+),",
    )
    .unwrap();
    let text = read(&root().join("docs/ai-register-entries.md"));
    let rows: Vec<(String, String)> = row
        .captures_iter(&text)
        .map(|c| (c[1].to_owned(), c[2].to_owned()))
        .collect();
    let mut directories: Vec<&str> = rows.iter().map(|(directory, _)| directory.as_str()).collect();
    directories.sort_unstable();
    assert_eq!(directories, ["elizabeth-anne-alexander", "evatt", "review-ready-gate"]);
    for (directory, version) in &rows {
        assert_eq!(version, &package_version(directory), "{directory}");
    }
}

// ---- .claude-plugin/marketplace.json ----

#[test]
fn each_listed_plugin_exists_with_its_components_version_and_skills() {
    let marketplace: Value = serde_json::from_str(&read(&root().join(".claude-plugin/marketplace.json"))).unwrap();
    let plugins = marketplace["plugins"].as_array().expect("plugins");
    assert!(!plugins.is_empty());
    for entry in plugins {
        let name = &entry["name"];
        let relative = entry["source"].as_str().expect("source");
        assert!(relative.starts_with("./"), "{name}: {relative}");
        let source = root().join(relative);
        let manifest: Value = serde_json::from_str(&read(&source.join(".claude-plugin/plugin.json"))).unwrap();
        assert_eq!(&manifest["name"], name);
        assert_eq!(manifest["version"], read(&source.join("VERSION")).trim(), "{name}");
        let skills: Vec<PathBuf> = fs::read_dir(source.join("skills"))
            .expect("skills")
            .map(|e| e.expect("entry").path())
            .collect();
        assert!(!skills.is_empty(), "{name}");
        for skill in skills {
            assert!(skill.join("SKILL.md").is_file(), "{}", skill.display());
        }
    }
}

// ---- Release Policy pins: README.md, IMPORTS.md and the RELEASING.md recipes ----

/// Each `release-*.yml` caller's full-commit release-policy pin.
fn caller_pins() -> Vec<(String, String)> {
    let pin =
        Regex::new(r"(?m)uses: ryanduguid/release-policy/\.github/workflows/[a-z-]+\.yml@([0-9a-f]{40})$").unwrap();
    names(&workflows(), "release-", ".yml")
        .into_iter()
        .map(|name| {
            let text = read(&workflows().join(&name));
            let found = pin
                .captures(&text)
                .unwrap_or_else(|| panic!("{name} does not pin release-policy by full commit"));
            let commit = found[1].to_owned();
            (name, commit)
        })
        .collect()
}

fn pin_set() -> BTreeSet<String> {
    caller_pins().into_iter().map(|(_, pin)| pin).collect()
}

#[test]
fn every_release_caller_pins_a_full_commit() {
    assert_eq!(caller_pins().len(), 6, "{:?}", caller_pins());
}

#[test]
fn readme_names_the_pins_the_callers_run() {
    let readme = read(&root().join("README.md"));
    let section = readme.split_once("\n## Releases\n").expect("Releases section").1;
    let section = section.split_once("\n## ").map_or(section, |(head, _)| head);
    let named: BTreeSet<String> = Regex::new(r"`([0-9a-f]{40})`")
        .unwrap()
        .captures_iter(section)
        .map(|c| c[1].to_owned())
        .collect();
    assert_eq!(named, pin_set());
    for (workflow, _) in caller_pins() {
        let component = workflow.trim_start_matches("release-").trim_end_matches(".yml");
        assert!(section.contains(&format!("`{component}/v*`")), "{component}");
    }
}

#[test]
fn imports_names_the_pins_the_callers_run() {
    let imports = read(&root().join("IMPORTS.md"));
    // The sentence ends at the first code span followed by a full stop.
    let claim = Regex::new(r"(?s)Every active root release caller now pins a policy commit.*?`\.")
        .unwrap()
        .find(&imports)
        .expect("IMPORTS.md no longer states the callers' current pins");
    let named: BTreeSet<String> = Regex::new(r"`([0-9a-f]{7})`")
        .unwrap()
        .captures_iter(claim.as_str())
        .map(|c| c[1].to_owned())
        .collect();
    let short: BTreeSet<String> = pin_set().iter().map(|pin| pin[..7].to_owned()).collect();
    assert_eq!(named, short);
}

/// A literal digest in a recipe is the pin of some earlier day, not of the release.
#[test]
fn releasing_recipes_derive_the_signer_digest_from_the_caller() {
    let recipes = recipes();
    assert_eq!(recipes.len(), 6, "{recipes:?}");
    let pins = pin_set();
    for recipe in recipes {
        let text = read(&recipe);
        let shown = recipe.display();
        for pin in &pins {
            assert!(
                !text.contains(&format!("--signer-digest {pin}")),
                "{shown}: literal current pin"
            );
        }
        assert!(!text.contains("--signer-digest fcf25e5"), "{shown}: superseded pin");
        assert!(text.contains("--signer-digest \"$policy_sha\""), "{shown}");
        assert!(text.contains("?ref=$release_commit"), "{shown}");
    }
}

/// A released component's recipe tag is the version its manifest declares.
///
/// Components without a release caller keep their last Python release in the recipe.
#[test]
fn releasing_recipes_name_the_current_version() {
    let tag = Regex::new(r"(?m)^tag=([a-z-]+)/v(\S+)$").unwrap();
    let mut checked = 0;
    for recipe in recipes() {
        let directory = recipe.parent().expect("parent");
        let component = directory.file_name().expect("name").to_string_lossy();
        if !workflows().join(format!("release-{component}.yml")).exists() {
            continue;
        }
        let text = read(&recipe);
        let manifest = toml_file(&directory.join("Cargo.toml"));
        let tag = tag
            .captures(&text)
            .unwrap_or_else(|| panic!("{}: no tag", recipe.display()));
        let version = manifest["package"]["version"]
            .as_str()
            .unwrap_or_else(|| panic!("{component}: no version"));
        assert_eq!(&tag[1], component);
        assert_eq!(&tag[2], version, "{component}");
        checked += 1;
    }
    assert_eq!(checked, 6);
}

// ---- Release callers: required checks and push runs ----

/// Component jobs from successful main-branch runs, plus aggregates that require
/// every job in their workflow to succeed; never a skip-tolerant aggregate gate.
/// Review the list when a component's CI contract changes.
const REQUIRED: [(&str, &[&str]); 6] = [
    (
        "release-accounting-excel-toolkit.yml",
        &[
            ".github/workflows/no-ai-attribution.yml: Attribution policy / Attribution policy runner",
            ".github/workflows/standard-library-components.yml: lint (adapters/accounting-excel-toolkit)",
            ".github/workflows/standard-library-components.yml: verify (adapters/accounting-excel-toolkit, 3.14)",
            ".github/workflows/ci.yml: adapters/accounting-excel-toolkit / rust (ubuntu-latest)",
            ".github/workflows/ci.yml: adapters/accounting-excel-toolkit / rust (windows-latest)",
            ".github/workflows/joined-conformance.yml: verify",
            ".github/workflows/codeql.yml: Analyze Python",
            ".github/workflows/codeql.yml: codeql-gates",
        ],
    ),
    (
        "release-elizabeth-anne-alexander.yml",
        &[
            ".github/workflows/no-ai-attribution.yml: Attribution policy / Attribution policy runner",
            ".github/workflows/ci.yml: dependency-audit",
            ".github/workflows/ci.yml: packages/elizabeth-anne-alexander / rust (ubuntu-latest)",
            ".github/workflows/ci.yml: packages/elizabeth-anne-alexander / rust (windows-latest)",
            ".github/workflows/joined-conformance.yml: verify",
            ".github/workflows/codeql.yml: Analyze Rust",
            ".github/workflows/codeql.yml: codeql-gates",
        ],
    ),
    (
        "release-evatt.yml",
        &[
            ".github/workflows/no-ai-attribution.yml: Attribution policy / Attribution policy runner",
            ".github/workflows/ci.yml: dependency-audit",
            ".github/workflows/ci.yml: packages/evatt / rust (ubuntu-latest)",
            ".github/workflows/ci.yml: packages/evatt / rust (windows-latest)",
            ".github/workflows/codeql.yml: Analyze Rust",
            ".github/workflows/codeql.yml: codeql-gates",
        ],
    ),
    (
        "release-monthly-close-control-plane.yml",
        &[
            ".github/workflows/no-ai-attribution.yml: Attribution policy / Attribution policy runner",
            ".github/workflows/ci.yml: dependency-audit",
            ".github/workflows/ci.yml: packages/monthly-close-control-plane / rust (ubuntu-latest)",
            ".github/workflows/ci.yml: packages/monthly-close-control-plane / rust (windows-latest)",
            ".github/workflows/joined-conformance.yml: verify",
            ".github/workflows/reviewer-quick-start.yml: guide",
            ".github/workflows/codeql.yml: Analyze Rust",
            ".github/workflows/codeql.yml: codeql-gates",
        ],
    ),
    (
        "release-review-ready-gate.yml",
        &[
            ".github/workflows/no-ai-attribution.yml: Attribution policy / Attribution policy runner",
            ".github/workflows/ci.yml: dependency-audit",
            ".github/workflows/ci.yml: packages/review-ready-gate / rust (ubuntu-latest)",
            ".github/workflows/ci.yml: packages/review-ready-gate / rust (windows-latest)",
            ".github/workflows/joined-conformance.yml: verify",
            ".github/workflows/codeql.yml: Analyze Rust",
            ".github/workflows/codeql.yml: codeql-gates",
        ],
    ),
    (
        "release-xero-trial-balance-export.yml",
        &[
            ".github/workflows/no-ai-attribution.yml: Attribution policy / Attribution policy runner",
            ".github/workflows/ci.yml: dependency-audit",
            ".github/workflows/ci.yml: packages/xero-trial-balance-export / rust (ubuntu-latest)",
            ".github/workflows/ci.yml: packages/xero-trial-balance-export / rust (windows-latest)",
            ".github/workflows/ci.yml: tools/xtask / rust (ubuntu-latest)",
            ".github/workflows/joined-conformance.yml: verify",
            ".github/workflows/codeql.yml: Analyze Rust",
            ".github/workflows/codeql.yml: codeql-gates",
        ],
    ),
];

/// The release job's `required-checks` lines, after its policy pin and permissions are checked.
fn required_checks(job: &str) -> Vec<String> {
    let uses = r"(?m)^    uses: ryanduguid/release-policy/\.github/workflows/release-(?:python|archive|skills|binary)\.yml@[0-9a-f]{40}$";
    assert!(Regex::new(uses).unwrap().is_match(job), "release-policy pin");
    let permissions = job.split_once("    permissions:\n").expect("permissions").1;
    let permissions = permissions
        .split_once("    uses:")
        .map_or(permissions, |(head, _)| head);
    assert!(
        Regex::new(r"(?m)^      actions: read(?: #.*)?$")
            .unwrap()
            .is_match(permissions),
        "actions: read"
    );
    let block = Regex::new(r"(?m)^      required-checks: \|\n((?:        [^\n]*\n)+)")
        .unwrap()
        .captures(job)
        .expect("missing explicit component checks");
    block[1].lines().map(|line| line.trim().to_owned()).collect()
}

#[test]
fn every_release_caller_requires_its_component_checks() {
    let mut callers = names(&workflows(), "release", ".yml");
    callers.extend(names(&workflows(), "release", ".yaml"));
    callers.sort();
    assert_eq!(callers, REQUIRED.map(|(name, _)| name));
    for (filename, expected) in REQUIRED {
        let text = read(&workflows().join(filename));
        let job = text.split_once("\n  release:\n").expect("release job").1;
        let mut actual = required_checks(job);
        let mut unique = actual.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(actual.len(), unique.len(), "{filename}: duplicate check selector");
        actual.sort();
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        assert_eq!(actual, expected, "{filename}");
        for selector in &actual {
            let (path, name) = selector.split_once(": ").expect("selector");
            assert!(root().join(path).is_file(), "{path}");
            assert!(!name.ends_with(" / gates"), "{name}");
        }
    }
}

/// The policy reads the push run of the exact main commit, and a check skipped by a
/// path filter blocks the release, so the selecting workflows must not diff a push
/// against `github.event.before`.
#[test]
fn push_runs_are_not_path_filtered() {
    for filename in [
        "ci.yml",
        "codeql.yml",
        "joined-conformance.yml",
        "reviewer-quick-start.yml",
        "standard-library-components.yml",
    ] {
        assert!(
            !read(&workflows().join(filename)).contains("github.event.before"),
            "{filename}"
        );
    }
}

/// release-python builds without isolation from a locked backend; no caller uses it now,
/// so a caller that returns to it must bring that check back first.
#[test]
fn no_release_caller_builds_python() {
    for name in names(&workflows(), "release-", ".yml") {
        assert!(
            !read(&workflows().join(&name)).contains("release-python.yml@"),
            "{name}"
        );
    }
}

// ---- Native release callers and their crates ----

/// Component directory leaf and the Cargo binary its release ships.
const NATIVE: [(&str, &str); 3] = [
    ("elizabeth-anne-alexander", "elizabeth-anne-alexander"),
    ("monthly-close-control-plane", "close-control"),
    ("review-ready-gate", "review-ready"),
];

#[test]
fn native_callers_use_the_binary_release_family() {
    let uses = Regex::new(r"^ryanduguid/release-policy/\.github/workflows/release-binary\.yml@[0-9a-f]{40}$").unwrap();
    for (component, binary) in NATIVE {
        // Close-control's caller also packs an MCP Bundle; a dispatch only rehearses.
        let bundled = component == "monthly-close-control-plane";
        let document = yaml_file(&workflows().join(format!("release-{component}.yml")));
        let push = json!({"tags": [format!("{component}/v*")]});
        assert_eq!(
            document["on"],
            json!({"push": push, "workflow_dispatch": null}),
            "{component}"
        );
        assert_eq!(document["permissions"], json!({"contents": "read"}), "{component}");
        let jobs = document["jobs"].as_object().expect("jobs");
        let mut names: Vec<&str> = jobs.keys().map(String::as_str).collect();
        names.sort_unstable();
        let expected: &[&str] = if bundled {
            &["bundle", "executable", "release"]
        } else {
            &["release"]
        };
        assert_eq!(names, expected, "{component}");
        let job = &jobs["release"];
        let permissions = json!({"actions": "read", "attestations": "write", "contents": "write", "id-token": "write"});
        assert_eq!(job["permissions"], permissions, "{component}");
        assert!(uses.is_match(job["uses"].as_str().expect("uses")), "{component}");
        let inputs = &job["with"];
        assert_eq!(inputs["artifact-stem"], component);
        assert_eq!(inputs["tag-prefix"], component);
        assert_eq!(inputs["source-directory"], format!("packages/{component}"));
        assert_eq!(inputs["binary"], binary);
        // Matches the manifest's `publish = ["crates-io"]`; the workflow uploads nothing there.
        assert_eq!(inputs["crate-registry"], "crates-io", "{component}");
        assert_eq!(
            inputs["data-files"],
            "data/Python-LICENSE.txt\ndata/Rust-COPYRIGHT-library.html\ndata/THIRD-PARTY-LICENSES.txt\ndata/Unicode-LICENSE.txt\n",
            "{component}"
        );
        assert_eq!(
            inputs["dry-run"], "${{ github.event_name == 'workflow_dispatch' }}",
            "{component}"
        );
        if bundled {
            close_control_bundle(jobs);
        }
    }
}

/// The bundle jobs only read and build for x86_64 musl Linux and Windows, the bundle
/// carries the archives' licence files, and the release attaches the bundle they packed.
fn close_control_bundle(jobs: &serde_json::Map<String, Value>) {
    for name in ["bundle", "executable"] {
        assert_eq!(jobs[name]["permissions"], json!({"contents": "read"}), "{name}");
    }
    assert_eq!(
        jobs["executable"]["strategy"]["matrix"]["include"],
        json!([
            {"target": "x86_64-unknown-linux-musl", "runner": "ubuntu-24.04"},
            {"target": "x86_64-pc-windows-msvc", "runner": "windows-2025"},
        ])
    );
    let release = &jobs["release"];
    assert_eq!(release["needs"], "bundle");
    let inputs = &release["with"];
    let artefact = "monthly-close-control-plane-mcpb-${{ github.run_attempt }}";
    assert_eq!(inputs["extra-assets-artifact"], artefact);
    assert_eq!(inputs["extra-assets"], "monthly-close-control-plane.mcpb\n");
    let bundle = &jobs["bundle"];
    let members = bundle["env"]["MEMBERS"].as_str().expect("MEMBERS");
    assert_eq!(
        members.split_whitespace().collect::<Vec<_>>(),
        [
            "LICENSE",
            "NOTICE",
            "Python-LICENSE.txt",
            "Rust-COPYRIGHT-library.html",
            "THIRD-PARTY-LICENSES.txt",
            "Unicode-LICENSE.txt",
            "manifest.json",
            "server/close-control",
            "server/close-control.exe",
        ]
    );
    close_control_bundle_steps(jobs, artefact);
}

/// The bundle takes the component's `LICENSE` and `NOTICE`, one step names its artefact,
/// and no step overwrites an artefact or runs npm code.
fn close_control_bundle_steps(jobs: &serde_json::Map<String, Value>, artefact: &str) {
    let steps: Vec<&Value> = jobs
        .values()
        .flat_map(|job| job["steps"].as_array().into_iter().flatten())
        .collect();
    // The component's NOTICE differs from the repository root's.
    let pack = steps
        .iter()
        .find(|step| step["name"] == "Pack the bundle")
        .and_then(|step| step["run"].as_str())
        .expect("pack step");
    assert!(pack.contains("crate=packages/monthly-close-control-plane\n"));
    assert!(pack.contains(r#"LICENSE | NOTICE) source="$crate/$member""#));
    // Every job holds the token that replaces an artefact, so only the bundle job may
    // name the bundle's, and no step may overwrite one or run unlocked npm code.
    let named = steps.iter().filter(|step| step["with"]["name"] == artefact);
    assert_eq!(named.count(), 1);
    let npm = Regex::new(r"\bnp[mx]\b").unwrap();
    for step in steps {
        assert_eq!(step["with"]["overwrite"], Value::Null, "{}", step["name"]);
        assert!(
            !npm.is_match(step["run"].as_str().unwrap_or_default()),
            "{}",
            step["name"]
        );
    }
}

#[test]
fn native_crates_provide_what_the_binary_release_requires() {
    let semver = Regex::new(r"^(0|[1-9][0-9]*)(\.(0|[1-9][0-9]*)){2}\n$").unwrap();
    let exact = Regex::new(r"^\d+\.\d+\.\d+$").unwrap();
    for (component, binary) in NATIVE {
        let krate = root().join("packages").join(component);
        let version = read(&krate.join("VERSION"));
        assert!(semver.is_match(&version), "{component}: VERSION {version:?}");
        let version = version.trim();
        let manifest = toml_file(&krate.join("Cargo.toml"));
        assert_eq!(manifest["package"]["version"].as_str(), Some(version), "{component}");
        assert_eq!(
            manifest["package"]["publish"],
            toml::Value::Array(vec!["crates-io".into()]),
            "{component}"
        );
        let bins = manifest
            .get("bin")
            .and_then(toml::Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        // Cargo gives a crate without a [[bin]] one executable, named after the package.
        assert!(
            binary == component || bins.iter().any(|item| item["name"].as_str() == Some(binary)),
            "{component}: {binary}"
        );
        let toolchain = toml_file(&krate.join("rust-toolchain.toml"));
        let channel = toolchain["toolchain"]["channel"].as_str().expect("channel");
        assert!(exact.is_match(channel), "{component}: {channel}");
        crate_documents(component, &krate, version);
    }
}

/// The exporter ships 2 commands with the CA bundle's sources, and a dispatch only rehearses.
#[test]
fn exporter_caller_ships_both_commands_and_the_bundle_sources() {
    let component = "xero-trial-balance-export";
    let document = yaml_file(&workflows().join(format!("release-{component}.yml")));
    assert_eq!(
        document["on"],
        json!({"push": {"tags": [format!("{component}/v*")]}, "workflow_dispatch": null})
    );
    assert_eq!(document["permissions"], json!({"contents": "read"}));
    let jobs = document["jobs"].as_object().expect("jobs");
    assert_eq!(jobs.keys().collect::<Vec<_>>(), ["release"]);
    let job = &jobs["release"];
    let permissions = json!({"actions": "read", "attestations": "write", "contents": "write", "id-token": "write"});
    assert_eq!(job["permissions"], permissions);
    let uses = Regex::new(r"^ryanduguid/release-policy/\.github/workflows/release-binary\.yml@[0-9a-f]{40}$").unwrap();
    assert!(uses.is_match(job["uses"].as_str().expect("uses")));
    let inputs = &job["with"];
    assert_eq!(inputs["artifact-stem"], component);
    assert_eq!(inputs["tag-prefix"], component);
    assert_eq!(inputs["source-directory"], format!("packages/{component}"));
    assert_eq!(inputs["binary"], "export-tb xero-tb-auth");
    // Matches the manifest's `publish = ["crates-io"]`; the workflow uploads nothing there.
    assert_eq!(inputs["crate-registry"], "crates-io");
    assert_eq!(
        inputs["data-files"],
        "data/cacert.pem\ndata/certifi-LICENSE\ndata/Python-LICENSE.txt\ndata/Rust-COPYRIGHT-library.html\ndata/THIRD-PARTY-LICENSES.txt\ndata/Unicode-LICENSE.txt\n"
    );
    assert_eq!(inputs["dry-run"], "${{ github.event_name == 'workflow_dispatch' }}");

    let krate = root().join("packages").join(component);
    let version = read(&krate.join("VERSION"));
    let version = version.strip_suffix('\n').expect("one VERSION line");
    let manifest = toml_file(&krate.join("Cargo.toml"));
    assert_eq!(manifest["package"]["version"].as_str(), Some(version));
    assert_eq!(
        manifest["package"]["publish"],
        toml::Value::Array(vec!["crates-io".into()])
    );
    let bins: Vec<&str> = manifest["bin"]
        .as_array()
        .expect("bins")
        .iter()
        .filter_map(|item| item["name"].as_str())
        .collect();
    for binary in ["export-tb", "xero-tb-auth"] {
        assert!(bins.contains(&binary), "{binary}");
    }
    crate_documents(component, &krate, version);
}

/// evatt ships one binary on GitHub Releases only, with `publish = false` and no registry.
#[test]
fn evatt_caller_ships_the_binary_with_no_registry() {
    let component = "evatt";
    let document = yaml_file(&workflows().join(format!("release-{component}.yml")));
    let push = json!({"push": {"tags": [format!("{component}/v*")]}, "workflow_dispatch": null});
    assert_eq!(document["on"], push);
    assert_eq!(document["permissions"], json!({"contents": "read"}));
    let jobs = document["jobs"].as_object().expect("jobs");
    assert_eq!(jobs.keys().collect::<Vec<_>>(), ["release"]);
    let job = &jobs["release"];
    assert_eq!(
        job["permissions"],
        json!({"actions": "read", "attestations": "write", "contents": "write", "id-token": "write"})
    );
    let uses = Regex::new(r"^ryanduguid/release-policy/\.github/workflows/release-binary\.yml@[0-9a-f]{40}$").unwrap();
    assert!(uses.is_match(job["uses"].as_str().expect("uses")));
    let inputs = &job["with"];
    assert_eq!(inputs["artifact-stem"], component);
    assert_eq!(inputs["tag-prefix"], component);
    assert_eq!(inputs["source-directory"], format!("packages/{component}"));
    assert_eq!(inputs["binary"], component);
    assert_eq!(inputs["crate-registry"], "none");
    assert_eq!(
        inputs["data-files"],
        "data/Python-LICENSE.txt\ndata/Rust-COPYRIGHT-library.html\ndata/THIRD-PARTY-LICENSES.txt\ndata/Unicode-LICENSE.txt\n"
    );
    assert_eq!(inputs["dry-run"], "${{ github.event_name == 'workflow_dispatch' }}");

    let krate = root().join("packages").join(component);
    let version = read(&krate.join("VERSION"));
    let version = version.strip_suffix('\n').expect("one VERSION line");
    let manifest = toml_file(&krate.join("Cargo.toml"));
    assert_eq!(manifest["package"]["version"].as_str(), Some(version));
    assert_eq!(manifest["package"]["publish"].as_bool(), Some(false));
    let bins = manifest["bin"].as_array().expect("bins");
    assert!(bins.iter().any(|item| item["name"].as_str() == Some(component)));
    let exact = Regex::new(r"^\d+\.\d+\.\d+$").unwrap();
    let toolchain = toml_file(&krate.join("rust-toolchain.toml"));
    let channel = toolchain["toolchain"]["channel"].as_str().expect("channel");
    assert!(exact.is_match(channel), "{component}: {channel}");
    crate_documents(component, &krate, version);
}

/// Every release workflow that takes a manual dispatch does so for a dry run, as
/// the tests above require, and the weekly rehearsal starts each of them.
#[test]
fn the_weekly_rehearsal_starts_exactly_the_releases_with_a_dry_run() {
    let mut dispatched = names(&workflows(), "release-", ".yml");
    dispatched.retain(|name| {
        yaml_file(&workflows().join(name))["on"]
            .get("workflow_dispatch")
            .is_some()
    });
    let rehearsal = yaml_file(&workflows().join("weekly-release-rehearsal.yml"));
    let started: Vec<&str> = rehearsal["jobs"]["rehearse"]["steps"][0]["env"]["WORKFLOWS"]
        .as_str()
        .expect("WORKFLOWS")
        .lines()
        .collect();
    assert_eq!(started, dispatched);
}

/// ci.yml's release-preflight runs the policy's tag-time manifest check on each
/// pull request, so each matrix row must carry its binary release caller's inputs.
#[test]
fn release_preflight_repeats_each_binary_release_callers_inputs() {
    let ci = yaml_file(&workflows().join("ci.yml"));
    let job = &ci["jobs"]["release-preflight"];
    let uses = Regex::new(r"^ryanduguid/release-policy/\.github/workflows/release-binary-preflight\.yml@[0-9a-f]{40}$")
        .unwrap();
    assert_eq!(job["permissions"], json!({"contents": "read"}));
    assert!(uses.is_match(job["uses"].as_str().expect("uses")));
    assert_eq!(
        job["with"],
        json!({
            "artifact-stem": "${{ matrix.artifact-stem }}",
            "binary": "${{ matrix.binary }}",
            "crate-registry": "${{ matrix.crate-registry }}",
            "source-directory": "packages/${{ matrix.artifact-stem }}",
            "tag-prefix": "${{ matrix.artifact-stem }}",
        })
    );
    let mut expected = Vec::new();
    for name in names(&workflows(), "release-", ".yml") {
        let document = yaml_file(&workflows().join(&name));
        let release = &document["jobs"]["release"];
        if !release["uses"]
            .as_str()
            .is_some_and(|u| u.contains("/.github/workflows/release-binary.yml@"))
        {
            continue;
        }
        let inputs = &release["with"];
        let stem = inputs["artifact-stem"].as_str().expect("artifact-stem");
        assert_eq!(inputs["source-directory"], format!("packages/{stem}"), "{name}");
        assert_eq!(inputs["tag-prefix"], stem, "{name}");
        let binary = inputs["binary"].as_str().unwrap_or("");
        let registry = inputs["crate-registry"].as_str().unwrap_or("none");
        expected.push(json!({
            "artifact-stem": stem,
            "binary": binary,
            "crate-registry": registry,
        }));
    }
    assert_eq!(job["strategy"]["matrix"]["include"], Value::Array(expected));
}

/// Release notes, citation and licence documents, with a tracked lock file and about.toml.
fn crate_documents(component: &str, krate: &Path, version: &str) {
    let notes = read(&krate.join("RELEASE_NOTES.md"));
    let heading = notes.lines().next().unwrap_or_default();
    // The release gate requires exactly `# v<version>` at tag time; an
    // `(unreleased)` suffix is allowed between releases.
    assert!(notes.starts_with(&format!("# v{version}")), "{component}: {heading}");
    // CITATION.cff names the latest release, so between releases it trails
    // VERSION; once the notes are ready to tag it must match.
    let citation = krate.join("CITATION.cff");
    if citation.is_file() && heading == format!("# v{version}") {
        assert_eq!(yaml_file(&citation)["version"], version, "{component}: CITATION.cff");
    }
    for document in ["LICENSE", "NOTICE", "README.md"] {
        assert!(krate.join(document).is_file(), "{component}: {document}");
    }
    let tracked = Command::new("git")
        .current_dir(root())
        .args([
            "ls-files",
            "--error-unmatch",
            &format!("packages/{component}/Cargo.lock"),
            // The CI notices step checks only packages with a tracked about.toml.
            &format!("packages/{component}/about.toml"),
        ])
        .output()
        .expect("git");
    assert!(
        tracked.status.success(),
        "{component}: Cargo.lock or about.toml is not tracked"
    );
}

// ---- MCP Registry listing ----

#[test]
fn registry_listing_names_the_current_version_and_publishes_only_by_dispatch() {
    let component = "monthly-close-control-plane";
    let path = root().join(format!("packages/{component}/server.json"));
    let server: Value = serde_json::from_str(&read(&path)).expect("server.json");
    assert_eq!(server["version"], package_version(component), "server.json");
    let document = yaml_file(&workflows().join("publish-mcp.yml"));
    assert_eq!(document["on"], json!({"workflow_dispatch": null}));
    assert_eq!(document["permissions"], json!({"contents": "read"}));
    let jobs = document["jobs"].as_object().expect("jobs");
    assert_eq!(
        jobs.keys().collect::<Vec<_>>(),
        ["bundle", "preflight", "publish", "readback"]
    );
    for (name, job) in jobs {
        let permissions = match name.as_str() {
            "bundle" => json!({"attestations": "read", "contents": "write"}),
            "publish" => json!({"contents": "read", "id-token": "write"}),
            _ => json!({"contents": "read"}),
        };
        assert_eq!(job["permissions"], permissions, "{name}");
    }
}

fn keys(object: &Value) -> BTreeSet<&str> {
    object.as_object().expect("object").keys().map(String::as_str).collect()
}

/// mcp-publisher drops keys it does not know, so a misspelt key would vanish from a permanent record.
#[test]
fn registry_listing_has_exactly_the_keys_it_publishes() {
    let path = root().join("packages/monthly-close-control-plane/server.json");
    let server: Value = serde_json::from_str(&read(&path)).expect("server.json");
    assert_eq!(server["name"], "io.github.ryanduguid/monthly-close-control-plane");
    assert_eq!(
        server["repository"]["url"],
        "https://github.com/ryanduguid/accounting-review-pipeline"
    );
    // publish-mcp.yml adds the package, because the bundle's digest exists only after the release.
    assert!(server.get("packages").is_none(), "packages");
    assert!(server.get("remotes").is_none(), "remotes");
    let top = [
        "$schema",
        "name",
        "title",
        "description",
        "websiteUrl",
        "repository",
        "version",
    ];
    assert_eq!(keys(&server), BTreeSet::from(top));
    assert_eq!(
        keys(&server["repository"]),
        BTreeSet::from(["url", "source", "subfolder"])
    );
}

/// A stale re-run, a repeat dispatch or an unpinned action in the privileged job could publish the wrong record.
#[test]
fn registry_workflow_guards_main_and_repeats_safely() {
    let document = yaml_file(&workflows().join("publish-mcp.yml"));
    assert_eq!(
        document["concurrency"],
        json!({"group": "mcp-registry", "cancel-in-progress": false})
    );
    let jobs = &document["jobs"];
    for name in ["preflight", "publish"] {
        let guard = jobs[name]["steps"][0]["run"].as_str().expect("guard step");
        for needle in [
            "\"$GITHUB_REF\" = \"refs/heads/main\"",
            "git ls-remote",
            "= \"$GITHUB_SHA\"",
        ] {
            assert!(guard.contains(needle), "{name}: {needle}");
        }
    }
    for name in ["bundle", "publish", "readback"] {
        let condition = jobs[name]["if"].as_str().expect("if");
        assert!(condition.contains("github.ref == 'refs/heads/main'"), "{name}");
    }
    let steps = jobs["publish"]["steps"].as_array().expect("steps");
    let uses: Vec<&str> = steps.iter().filter_map(|step| step["uses"].as_str()).collect();
    let pinned = Regex::new("^actions/checkout@[0-9a-f]{40}$").expect("regex");
    assert!(uses.len() == 1 && pinned.is_match(uses[0]), "{uses:?}");
    let publish = r#""$RUNNER_TEMP/mcp-publisher" publish --skip-existing "$SERVER_JSON""#;
    assert!(
        steps
            .iter()
            .any(|step| step["run"].as_str().is_some_and(|run| run.contains(publish))),
        "publish --skip-existing"
    );
}

/// The registry refuses a release tag containing '/', and the bundle release must only copy attested bytes.
#[test]
fn registry_bundle_release_uses_a_tag_without_a_slash() {
    let document = yaml_file(&workflows().join("publish-mcp.yml"));
    let steps = document["jobs"]["preflight"]["steps"].as_array().expect("steps");
    let verify = steps
        .iter()
        .find(|step| step["id"] == "verify")
        .and_then(|step| step["run"].as_str())
        .expect("verify step");
    assert!(verify.contains("bundle_tag=\"monthly-close-control-plane-v$version\"\n"));
    assert!(verify.contains("/releases/download/$bundle_tag/$BUNDLE"));
    assert!(verify.contains("select(.verification.verified) | .object.sha"));
    assert!(verify.contains("test \"$bundle_commit\" = \"$commit\""));
    let copy = document["jobs"]["bundle"]["steps"][0]["run"]
        .as_str()
        .expect("copy step");
    for needle in [
        "sha256sum --check --strict",
        "gh attestation verify",
        "--source-digest \"$COMMIT\"",
        "--verify-tag --latest=false",
        ".immutable == true",
        "([.assets[] | [.name, .digest]] == [[$name, $digest]])",
    ] {
        assert!(copy.contains(needle), "{needle}");
    }
}
