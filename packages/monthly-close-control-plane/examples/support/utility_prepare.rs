// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Checkout, manifest and output path validation for `utility_workflows`.

use super::utility_provenance::Ops;
use monthly_close_control_plane::pypath;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn native_wip(project: &Path) -> bool {
    project.join("Cargo.toml").is_file()
}

pub(crate) struct Prepared {
    pub(crate) projects: Vec<(&'static str, PathBuf)>,
    pub(crate) output: PathBuf,
    pub(crate) environment_root: Option<PathBuf>,
}

fn resolve_path(path: &Path) -> Result<PathBuf, String> {
    pypath::resolve(path, false).map_err(|_| format!("Cannot resolve path: {}", pypath::text(path)))
}

fn required_owners(workflow: &str) -> &'static [&'static str] {
    match workflow {
        "all" => &["wip", "grants"],
        "job-cash" => &["wip"],
        "grant-cash" => &["grants"],
        _ => &[],
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "validates workflow checkout and output paths"
)]
pub(crate) fn prepare(
    ops: &dyn Ops,
    component: &Path,
    output: &Path,
    fpa: &Path,
    accounting: Option<&Path>,
    grants: Option<&Path>,
    environment_root: Option<&Path>,
    workflow: &str,
) -> Result<Prepared, String> {
    let component_resolved = resolve_path(component)?;
    let fpa_resolved = resolve_path(fpa)?;
    let mut projects = vec![
        ("close", component_resolved.clone()),
        ("fpa", fpa_resolved.clone()),
    ];
    let mut roots = vec![
        component_resolved
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| component_resolved.clone(), Path::to_path_buf),
        fpa_resolved,
    ];
    if let Some(acc) = accounting {
        let acc_resolved = resolve_path(acc)?;
        projects.push((
            "wip",
            resolve_path(&acc_resolved.join("packages/the-wip-tally"))?,
        ));
        roots.push(acc_resolved);
    }
    if let Some(gr) = grants {
        let gr_resolved = resolve_path(gr)?;
        projects.push(("grants", gr_resolved.clone()));
        roots.push(gr_resolved);
    }
    let required = required_owners(workflow);
    if required
        .iter()
        .any(|req| !projects.iter().any(|(o, _)| o == req))
    {
        return Err("This workflow needs --accounting and/or --grants checkouts".to_owned());
    }
    for (_, project) in &projects {
        roots.push(project.clone());
    }
    check_manifests_and_paths(ops, &projects, &roots, output, environment_root, required)
}

fn check_project_manifests(projects: &[(&'static str, PathBuf)]) -> Result<(), String> {
    for &(owner, ref project) in projects {
        let manifest = if owner == "close" || (owner == "wip" && native_wip(project)) {
            "Cargo.toml"
        } else {
            "pyproject.toml"
        };
        if !project.join(manifest).is_file() {
            return Err(format!(
                "Missing project manifest: {}",
                pypath::text(project)
            ));
        }
    }
    Ok(())
}

fn check_required_tools(
    ops: &dyn Ops,
    projects: &[(&'static str, PathBuf)],
    required: &[&str],
) -> Result<(), String> {
    if !ops.which("uv") {
        return Err("Install uv before running the locked workflow".to_owned());
    }
    if !ops.which("cargo") {
        return Err("Install Rust (cargo) before running the native close workflow".to_owned());
    }
    if required.contains(&"wip") {
        let wip = &projects
            .iter()
            .find(|(o, _)| *o == "wip")
            .expect("checked")
            .1;
        check_wip_entrypoint(wip)?;
    }
    Ok(())
}

fn check_manifests_and_paths(
    ops: &dyn Ops,
    projects: &[(&'static str, PathBuf)],
    roots: &[PathBuf],
    output: &Path,
    environment_root: Option<&Path>,
    required: &[&str],
) -> Result<Prepared, String> {
    check_project_manifests(projects)?;
    let out_resolved = resolve_path(output)?;
    if roots
        .iter()
        .any(|root| pypath::is_within(&out_resolved, root))
    {
        return Err("Output must be outside all source checkouts".to_owned());
    }
    if fs::symlink_metadata(&out_resolved).is_ok() {
        return Err("Choose a new output directory".to_owned());
    }
    let env_resolved = match environment_root {
        Some(env_root) => Some(check_env_root(env_root, &out_resolved, roots)?),
        None => None,
    };
    check_required_tools(ops, projects, required)?;
    Ok(Prepared {
        projects: projects.to_vec(),
        output: out_resolved,
        environment_root: env_resolved,
    })
}

fn check_env_root(
    env_root: &Path,
    out_resolved: &Path,
    roots: &[PathBuf],
) -> Result<PathBuf, String> {
    let resolved = resolve_path(env_root)?;
    if fs::symlink_metadata(&resolved).is_ok()
        || pypath::same_path(&resolved, out_resolved)
        || pypath::is_within(&resolved, out_resolved)
        || pypath::is_within(out_resolved, &resolved)
    {
        return Err("Fresh environment root must be a separate new directory".to_owned());
    }
    if roots.iter().any(|root| pypath::is_within(&resolved, root)) {
        return Err("Fresh environments must be outside source checkouts".to_owned());
    }
    Ok(resolved)
}

fn check_wip_entrypoint(wip: &Path) -> Result<(), String> {
    if native_wip(wip) {
        if !wip.join("examples/job_to_cash.rs").is_file() {
            return Err("The WIP checkout needs examples/job_to_cash.rs".to_owned());
        }
    } else if !wip.join("examples/job_to_cash.py").is_file() {
        return Err(
            "The WIP checkout needs examples/job_to_cash.py from australian-accounting PR #236"
                .to_owned(),
        );
    }
    Ok(())
}
