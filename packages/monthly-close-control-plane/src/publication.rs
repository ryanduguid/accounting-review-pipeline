// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

pub mod binder;

use crate::{Result, pypath};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

fn enclosing_repository(
    directory: &Path,
    configured_work_tree: Option<&std::ffi::OsStr>,
    identity: &mut impl FnMut(&Path) -> io::Result<(u64, u64)>,
) -> std::io::Result<Option<(PathBuf, String)>> {
    for candidate in directory.ancestors() {
        for marker in [".git", ".hg", ".svn", ".bzr"] {
            match fs::symlink_metadata(candidate.join(marker)) {
                Ok(_) => {
                    return Ok(Some((
                        candidate.to_owned(),
                        format!("which holds {marker}"),
                    )));
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) => {}
                Err(e) => return Err(e),
            }
        }
    }
    // This is the single non-secret Git setting the original output guard reads.
    if let Some(value) = configured_work_tree.filter(|s| !s.is_empty()) {
        let work_tree = pypath::resolve(Path::new(&value), false)
            .map_err(|_| std::io::Error::other("cannot resolve GIT_WORK_TREE"))?;
        for candidate in directory.ancestors() {
            if pypath::same_path(candidate, &work_tree) {
                return Ok(Some((
                    work_tree,
                    "which the GIT_WORK_TREE environment variable names".into(),
                )));
            }
            match (identity(candidate), identity(&work_tree)) {
                (Ok(a), Ok(b)) if a == b => {
                    return Ok(Some((
                        work_tree,
                        "which the GIT_WORK_TREE environment variable names".into(),
                    )));
                }
                (Err(e), _) | (_, Err(e))
                    if !matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    return Err(e);
                }
                _ => {}
            }
        }
    }
    Ok(None)
}
pub fn require_output_outside_repository(output: &Path) -> Result<PathBuf> {
    let inspect = || -> std::io::Result<(PathBuf, Option<(PathBuf, String)>)> {
        let resolved = pypath::resolve(output, false)
            .map_err(|_| std::io::Error::other("cannot resolve output path"))?;
        for candidate in resolved.ancestors() {
            match fs::metadata(candidate) {
                Ok(_) => break,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            }
        }
        let work_tree = std::env::var_os("GIT_WORK_TREE");
        let checkout = enclosing_repository(&resolved, work_tree.as_deref(), &mut pypath::file_id)?;
        Ok((resolved, checkout))
    };
    let (resolved, checkout) = inspect().map_err(|e| format!("{} cannot be examined for an enclosing version-control checkout: {e}. An output this run cannot inspect is refused rather than written to, because a review pack names a client's accounts and balances. Point --output somewhere readable.", pypath::text(output)))?;
    if let Some((repo, reason)) = checkout {
        return Err(format!(
            "{} is inside the version-control checkout at {}, {reason}. A review pack names a client's accounts and balances, so it belongs in an access-controlled directory outside version control. Point --output somewhere outside that checkout.",
            pypath::text(output),
            pypath::text(&repo)
        ));
    }
    Ok(resolved)
}

fn partial(destination: &Path) -> io::Result<PathBuf> {
    loop {
        let mut random = [0u8; 6];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let mut name = destination.file_name().unwrap().to_os_string();
        name.push(format!(".{suffix}.partial"));
        let candidate = destination.with_file_name(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

fn remove_quietly(path: &Path) {
    let _ = fs::remove_file(path);
}

fn rollback(
    replaced: Vec<(&Path, Option<PathBuf>)>,
    replace: &mut impl FnMut(&Path, &Path) -> io::Result<()>,
) -> Vec<String> {
    let mut failures = Vec::new();
    for (destination, parked) in replaced.into_iter().rev() {
        if let Some(parked) = parked {
            if let Err(error) = replace(&parked, destination) {
                failures.push(format!(
                    "Could not restore {} from {} ({error})",
                    destination.display(),
                    parked.display()
                ));
            }
        } else if let Err(error) = fs::remove_file(destination)
            && error.kind() != io::ErrorKind::NotFound
        {
            failures.push(format!(
                "Could not remove the newly installed {} ({error})",
                destination.display()
            ));
        }
    }
    failures
}

#[expect(
    clippy::too_many_lines,
    reason = "stages and publishes the pack files together"
)]
fn publish_with(
    output: &Path,
    rendered: &[Vec<u8>; 4],
    write: &mut impl FnMut(&Path, &[u8]) -> io::Result<()>,
    replace: &mut impl FnMut(&Path, &Path) -> io::Result<()>,
) -> io::Result<[PathBuf; 4]> {
    let destinations = crate::report::PACK_FILE_NAMES.map(|name| output.join(name));
    let mut staged = Vec::new();
    let stage = (|| -> io::Result<()> {
        for (destination, bytes) in destinations.iter().zip(rendered) {
            let path = partial(destination)?;
            staged.push(path.clone());
            write(&path, bytes)?;
        }
        Ok(())
    })();
    if let Err(error) = stage {
        for path in &staged {
            remove_quietly(path);
        }
        return Err(error);
    }
    let mut replaced = Vec::new();
    let swaps = (|| -> io::Result<()> {
        for (staged, destination) in staged.iter().zip(&destinations) {
            let preserve_prior = match fs::symlink_metadata(destination) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                metadata => !metadata?.is_dir(),
            };
            let parked = if preserve_prior {
                let parked = partial(destination)?;
                if let Err(e) = replace(destination, &parked) {
                    remove_quietly(&parked);
                    return Err(e);
                }
                Some(parked)
            } else {
                None
            };
            if let Err(error) = replace(staged, destination) {
                if let Some(parked) = parked {
                    replaced.push((destination.as_path(), Some(parked)));
                }
                return Err(error);
            }
            replaced.push((destination.as_path(), parked));
        }
        Ok(())
    })();
    if let Err(error) = swaps {
        let failures = rollback(replaced, replace);
        for path in &staged {
            remove_quietly(path);
        }
        return if failures.is_empty() {
            Err(error)
        } else {
            Err(io::Error::new(
                error.kind(),
                format!(
                    "Review pack publication failed ({error}). Rollback failed. {}",
                    failures.join(". ")
                ),
            ))
        };
    }
    for (_, parked) in replaced {
        if let Some(path) = parked {
            remove_quietly(&path);
        }
    }
    Ok(destinations)
}

fn recheck_output(output: &Path) -> Result<()> {
    let current = require_output_outside_repository(output)?;
    if !pypath::same_path(output, &current) {
        return Err("The approved output path changed whilst preparing the pack.".into());
    }
    Ok(())
}

pub fn write_review_pack(
    pack: &crate::engine::CloseReviewPack,
    output: &Path,
) -> Result<[PathBuf; 4]> {
    write_review_pack_with(output, || crate::report::rendered(pack))
}
fn write_review_pack_with(
    output: &Path,
    render: impl FnOnce() -> Result<[Vec<u8>; 4]>,
) -> Result<[PathBuf; 4]> {
    let output = require_output_outside_repository(output)?;
    fs::create_dir_all(&output).map_err(|e| e.to_string())?;
    let rendered = render()?;
    recheck_output(&output)?;
    publish_with(
        &output,
        &rendered,
        &mut |path, bytes| fs::File::create(path)?.write_all(bytes),
        &mut |a, b| fs::rename(a, b),
    )
    .map_err(|e| e.to_string())
}

const EXISTING_OUTPUT: &str =
    "Output already exists. Choose a new directory to preserve the previous run.";

/// The resolved `output`, refused when it lies inside a version-control
/// checkout or already exists, a dangling symlink included, so a run never
/// shares its directory with an earlier run's files. Trailing separators are
/// dropped before the link check, which would otherwise follow the link.
pub fn require_new_output(output: &Path) -> Result<PathBuf> {
    let resolved = require_output_outside_repository(output)?;
    if resolved.exists() || fs::symlink_metadata(output.components().as_path()).is_ok() {
        return Err(EXISTING_OUTPUT.into());
    }
    Ok(resolved)
}

fn write_new_with(
    output: &Path,
    render: impl FnOnce() -> Result<Vec<(String, Vec<u8>)>>,
    write: &mut impl FnMut(&mut fs::File, &[u8]) -> io::Result<()>,
) -> Result<PathBuf> {
    let output = require_new_output(output)?;
    let files = render()?;
    recheck_output(&output)?;
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::create_dir(&output).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            EXISTING_OUTPUT.into()
        } else {
            error.to_string()
        }
    })?;
    let mut created = Vec::new();
    let result = (|| -> io::Result<()> {
        for (name, bytes) in files {
            // Each file is written under a temporary name, then its final
            // name is reserved (refusing any file already there) and the
            // written file renamed over the reservation, so an interrupted
            // run never leaves a partly written file under its final name.
            // A run killed between reserving and renaming leaves it empty.
            let path = output.join(name);
            let staged = partial(&path)?;
            created.push(staged.clone());
            let mut file = fs::OpenOptions::new().write(true).open(&staged)?;
            write(&mut file, &bytes)?;
            drop(file);
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            created.push(path.clone());
            fs::rename(&staged, &path)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut cleanup = Ok(());
        for path in created.iter().rev() {
            if let Err(error) = fs::remove_file(path)
                && error.kind() != io::ErrorKind::NotFound
            {
                cleanup = cleanup.and(Err(error));
            }
        }
        return Err(match cleanup.and(fs::remove_dir(&output)) {
            Ok(()) => error.to_string(),
            Err(cleanup_error) => format!(
                "Output write failed ({error}) and its incomplete output could not be removed ({cleanup_error})."
            ),
        });
    }
    Ok(output)
}
pub fn write_new_files(
    output: &Path,
    render: impl FnOnce() -> Result<Vec<(String, Vec<u8>)>>,
) -> Result<PathBuf> {
    write_new_with(output, render, &mut |file, bytes| file.write_all(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    fn data(label: &str) -> [Vec<u8>; 4] {
        std::array::from_fn(|i| format!("{label}-{i}").into_bytes())
    }
    fn inventory(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
    fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
        fs::write(path, bytes)
    }
    fn replace(a: &Path, b: &Path) -> io::Result<()> {
        fs::rename(a, b)
    }
    #[test]
    fn configured_work_tree_checks_identity_and_refuses_incomplete_inspection() {
        let temp = TempDir::new();
        let tree = temp.join("client-files");
        fs::create_dir(&tree).unwrap();
        let output = tree.join("packs/july");
        let found = enclosing_repository(&output, Some(tree.as_os_str()), &mut pypath::file_id)
            .unwrap()
            .unwrap();
        assert!(found.1.contains("GIT_WORK_TREE"));
        assert!(
            enclosing_repository(
                &temp.join("outside/july"),
                Some(tree.as_os_str()),
                &mut pypath::file_id
            )
            .unwrap()
            .is_none()
        );
        let error = enclosing_repository(
            &temp.join("outside/july"),
            Some(tree.as_os_str()),
            &mut |_| {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected identity refusal",
                ))
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let alias = temp.join("CLIENT-FILES");
        if cfg!(windows) {
            assert!(
                enclosing_repository(
                    &alias.join("packs/july"),
                    Some(tree.as_os_str()),
                    &mut pypath::file_id
                )
                .unwrap()
                .is_some()
            );
        }
        let aliased = enclosing_repository(
            &temp.join("alias/packs/july"),
            Some(tree.as_os_str()),
            &mut |_| Ok((1, 2)),
        )
        .unwrap()
        .unwrap();
        assert!(aliased.1.contains("GIT_WORK_TREE"));
    }
    #[test]
    fn an_unresolvable_work_tree_or_output_is_refused() {
        let temp = TempDir::new();
        let error = enclosing_repository(
            &temp.join("outside/july"),
            Some(std::ffi::OsStr::new("client\0files")),
            &mut pypath::file_id,
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "cannot resolve GIT_WORK_TREE");
        let error = require_output_outside_repository(Path::new("pack\0july")).unwrap_err();
        assert!(error.contains("cannot resolve output path"), "{error}");
    }
    #[test]
    fn a_directory_at_a_pack_file_name_fails_publication() {
        let temp = TempDir::new();
        let output = temp.join("pack");
        let blocker = output.join(crate::report::PACK_FILE_NAMES[0]);
        fs::create_dir_all(blocker.join("kept")).unwrap();
        assert!(write_review_pack_with(&output, || Ok(data("new"))).is_err());
        assert!(blocker.join("kept").is_dir());
    }
    #[test]
    fn refusing_only_the_work_trees_identity_leaves_the_inspection_incomplete() {
        let temp = TempDir::new();
        let tree = temp.join("client-files");
        fs::create_dir(&tree).unwrap();
        let error = enclosing_repository(
            &temp.join("outside/july"),
            Some(tree.as_os_str()),
            &mut |path| {
                if path.ends_with("client-files") {
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "injected work-tree refusal",
                    ))
                } else {
                    Ok((1, 2))
                }
            },
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "injected work-tree refusal");
    }
    #[test]
    fn redirecting_the_supplied_symlink_after_validation_keeps_writes_at_the_approved_directory() {
        let temp = TempDir::new();
        let safe = temp.join("safe");
        let checkout = temp.join("checkout");
        let link = temp.join("link");
        fs::create_dir(&safe).unwrap();
        fs::create_dir(&checkout).unwrap();
        // The runner's temporary directory can sit behind a short-name or linked
        // prefix (RUNNER~1 on GitHub's Windows images); write_review_pack_with
        // works with the canonicalised approved directory, so compare against
        // the same resolution it applies rather than the aliased spelling.
        let safe = crate::pypath::resolve(&safe, true).unwrap();
        fs::write(checkout.join(".git"), b"marker").unwrap();
        let approved = pypath::resolve(&safe, true).unwrap();
        #[cfg(unix)]
        let symlink = std::os::unix::fs::symlink;
        #[cfg(windows)]
        let symlink = std::os::windows::fs::symlink_dir;
        symlink(&safe, &link).unwrap();
        let paths = write_review_pack_with(&link, || {
            #[cfg(unix)]
            fs::remove_file(&link).unwrap();
            #[cfg(windows)]
            fs::remove_dir(&link).unwrap();
            symlink(&checkout, &link).unwrap();
            Ok(data("new"))
        })
        .unwrap();
        for (index, path) in paths.iter().enumerate() {
            assert_eq!(path.parent(), Some(approved.as_path()));
            assert_eq!(fs::read(path).unwrap(), data("new")[index]);
        }
        assert_eq!(inventory(&checkout), vec![".git"]);
    }
    #[test]
    fn a_looping_output_link_is_refused_before_source_reads() {
        let temp = TempDir::new();
        let link = temp.join("loop");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&link, &link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&link, &link).unwrap();
        let output = link.join("pack");
        assert!(
            require_output_outside_repository(&output)
                .unwrap_err()
                .contains("cannot be examined")
        );
        let (code, _, error) = crate::stdio::capture(|| {
            crate::cli::main(vec![
                "review".into(),
                "--current=missing-current".into(),
                "--prior=missing-prior".into(),
                "--output".into(),
                output.into_os_string(),
            ])
        });
        assert_eq!(code, 1);
        assert!(error.contains("cannot be examined"));
        assert!(!error.contains("does not exist"));
    }
    #[cfg(unix)]
    #[test]
    fn unreadable_marker_parent_refuses_incomplete_repository_inspection() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDir::new();
        let directory = temp.join("private");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join(".git"), b"marker").unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o0)).unwrap();
        let result = enclosing_repository(&directory, None, &mut pypath::file_id);
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }
    #[test]
    fn replaces_all_members_and_preserves_unowned_files() {
        let temp = TempDir::new();
        fs::write(temp.0.join("unowned.partial"), b"unowned").unwrap();
        let paths = publish_with(&temp.0, &data("old"), &mut write, &mut replace).unwrap();
        publish_with(&temp.0, &data("new"), &mut write, &mut replace).unwrap();
        for (i, path) in paths.iter().enumerate() {
            assert_eq!(fs::read(path).unwrap(), data("new")[i]);
        }
        assert_eq!(inventory(&temp.0).len(), 5);
        assert_eq!(
            fs::read(temp.0.join("unowned.partial")).unwrap(),
            b"unowned"
        );
    }
    #[test]
    fn staging_failures_clean_partial_content_without_changing_previous_pack() {
        for failed in 0..4 {
            let temp = TempDir::new();
            let paths = publish_with(&temp.0, &data("old"), &mut write, &mut replace).unwrap();
            let mut count = 0;
            let error = publish_with(
                &temp.0,
                &data("new"),
                &mut |path, bytes| {
                    let current = count;
                    count += 1;
                    if current == failed {
                        fs::write(path, b"truncated")?;
                        return Err(io::Error::other("injected write failure"));
                    }
                    write(path, bytes)
                },
                &mut replace,
            )
            .unwrap_err();
            assert!(error.to_string().contains("injected"));
            for (i, path) in paths.iter().enumerate() {
                assert_eq!(fs::read(path).unwrap(), data("old")[i]);
            }
            assert_eq!(inventory(&temp.0).len(), 4);
        }
    }
    #[test]
    fn each_failed_park_or_swap_restores_previous_members_in_reverse_order() {
        for failed in 0..8 {
            let temp = TempDir::new();
            let paths = publish_with(&temp.0, &data("old"), &mut write, &mut replace).unwrap();
            let mut count = 0;
            let mut restored = Vec::new();
            publish_with(&temp.0, &data("new"), &mut write, &mut |a, b| {
                let current = count;
                count += 1;
                if current == failed {
                    return Err(io::Error::other("injected replacement failure"));
                }
                if current > failed && b.extension().is_some_and(|s| s != "partial") {
                    restored.push(b.to_owned());
                }
                replace(a, b)
            })
            .unwrap_err();
            for (i, path) in paths.iter().enumerate() {
                assert_eq!(fs::read(path).unwrap(), data("old")[i]);
            }
            assert_eq!(inventory(&temp.0).len(), 4);
            let mut indices: Vec<_> = restored
                .iter()
                .map(|path| paths.iter().position(|p| p == path).unwrap())
                .collect();
            let observed = indices.clone();
            indices.sort_by(|a, b| b.cmp(a));
            assert_eq!(observed, indices);
        }
    }

    #[test]
    fn failed_restorations_report_recovery_paths_and_preserve_parked_members() {
        let temp = TempDir::new();
        let old = data("old");
        let new = data("new");
        let paths = publish_with(&temp.0, &old, &mut write, &mut replace).unwrap();
        let failed_paths = [paths[2].as_path(), paths[1].as_path()];
        let install_error = "injected installation failure";
        let restore_error = "injected restoration failure";
        let mut installation_failed = false;
        let mut retained = Vec::new();
        let error = publish_with(&temp.0, &new, &mut write, &mut |source, destination| {
            if !installation_failed && destination == failed_paths[0] {
                installation_failed = true;
                return Err(io::Error::new(io::ErrorKind::Interrupted, install_error));
            }
            if installation_failed && failed_paths.contains(&destination) {
                retained.push((source.to_owned(), destination.to_owned()));
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    restore_error,
                ));
            }
            replace(source, destination)
        })
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(retained.len(), 2);
        let message = error.to_string();
        assert!(message.contains(install_error), "{message}");
        assert_eq!(message.matches(restore_error).count(), 2, "{message}");
        for ((parked, destination), index) in retained.iter().zip([2, 1]) {
            assert_eq!(destination, &paths[index]);
            for path in [parked, destination] {
                assert!(
                    message.contains(path.to_string_lossy().as_ref()),
                    "{message}"
                );
            }
            assert_eq!(fs::read(parked).unwrap(), old[index]);
        }
        assert_eq!(fs::read(&paths[0]).unwrap(), old[0]);
        assert_eq!(fs::read(&paths[1]).unwrap(), new[1]);
        assert!(!paths[2].exists());
        assert_eq!(fs::read(&paths[3]).unwrap(), old[3]);
        assert_eq!(inventory(&temp.0).len(), 5);
    }
    #[test]
    fn failed_new_pack_removes_only_members_it_installed() {
        let temp = TempDir::new();
        let mut count = 0;
        publish_with(&temp.0, &data("new"), &mut write, &mut |a, b| {
            count += 1;
            if count == 3 {
                Err(io::Error::other("injected"))
            } else {
                replace(a, b)
            }
        })
        .unwrap_err();
        assert!(inventory(&temp.0).is_empty());
    }

    #[test]
    fn rollback_reports_a_new_member_it_cannot_remove() {
        let temp = TempDir::new();
        let names = crate::report::PACK_FILE_NAMES;
        let paths = names.map(|name| temp.0.join(name));
        let keep = paths[0].join("keep");
        let error = publish_with(
            &temp.0,
            &data("new"),
            &mut write,
            &mut |source, destination| {
                if destination == paths[1].as_path() {
                    fs::remove_file(&paths[0])?;
                    fs::create_dir(&paths[0])?;
                    fs::write(&keep, b"keep")?;
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "injected installation failure",
                    ));
                }
                replace(source, destination)
            },
        )
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        let message = error.to_string();
        assert!(
            message.contains("injected installation failure"),
            "{message}"
        );
        assert!(
            message.contains("Could not remove the newly installed"),
            "{message}"
        );
        assert!(message.contains(&*paths[0].to_string_lossy()), "{message}");
        assert_eq!(fs::read(keep).unwrap(), b"keep");
        assert_eq!(inventory(&temp.0), [names[0]]);
    }

    #[test]
    fn failed_pack_install_restores_a_dangling_member_link() {
        let temp = TempDir::new();
        let names = crate::report::PACK_FILE_NAMES;
        let [first, second, ..] = names.map(|name| temp.0.join(name));
        let missing = Path::new("unavailable-evidence.csv");
        #[cfg(unix)]
        std::os::unix::fs::symlink(missing, &first).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(missing, &first).unwrap();

        let error = publish_with(
            &temp.0,
            &data("new"),
            &mut write,
            &mut |source, destination| {
                if destination == second.as_path() {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "injected installation failure",
                    ));
                }
                replace(source, destination)
            },
        )
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        let restored = fs::read_link(&first).expect("the previous link must survive rollback");
        assert_eq!(restored, missing);
        assert_eq!(inventory(&temp.0), [names[0]]);
    }

    #[test]
    fn destination_directory_is_preserved_and_prior_pack_rolled_back() {
        let temp = TempDir::new();
        let paths = publish_with(&temp.0, &data("old"), &mut write, &mut replace).unwrap();
        fs::remove_file(&paths[2]).unwrap();
        fs::create_dir(&paths[2]).unwrap();
        fs::write(paths[2].join("owned-by-someone-else"), b"keep").unwrap();
        assert!(publish_with(&temp.0, &data("new"), &mut write, &mut replace).is_err());
        assert_eq!(fs::read(&paths[0]).unwrap(), data("old")[0]);
        assert_eq!(fs::read(&paths[1]).unwrap(), data("old")[1]);
        assert_eq!(fs::read(&paths[3]).unwrap(), data("old")[3]);
        assert_eq!(
            fs::read(paths[2].join("owned-by-someone-else")).unwrap(),
            b"keep"
        );
        assert_eq!(inventory(&temp.0).len(), 4);
    }
    #[test]
    fn checkout_pointer_markers_are_refused_without_creating_output() {
        for marker in [".git", ".hg", ".svn", ".bzr"] {
            let temp = TempDir::new();
            fs::write(temp.0.join(marker), b"pointer").unwrap();
            let output = temp.0.join("nested/output");
            assert!(
                require_output_outside_repository(&output)
                    .unwrap_err()
                    .contains(&format!("which holds {marker}"))
            );
            assert!(!output.exists());
        }
    }
    #[test]
    fn new_directory_exports_encode_before_creation_and_refuse_existing_runs() {
        let temp = TempDir::new();
        let output = temp.0.join("not-created/pack");
        assert!(write_new_files(&output, || Err("injected encoding failure".into())).is_err());
        assert!(!temp.0.join("not-created").exists());
        let output = temp.0.join("pack");
        fs::create_dir(&output).unwrap();
        fs::write(output.join("keep"), b"previous").unwrap();
        let rendered = std::cell::Cell::new(false);
        let render = || {
            rendered.set(true);
            Ok(vec![("report.txt".into(), b"new".to_vec())])
        };
        assert!(
            write_new_files(&output, render)
                .unwrap_err()
                .starts_with("Output already exists.")
        );
        assert!(!rendered.get());
        assert_eq!(fs::read(output.join("keep")).unwrap(), b"previous");

        let written = write_new_files(&temp.0.join("fresh/pack"), render).unwrap();
        assert!(rendered.get());
        assert_eq!(fs::read(written.join("report.txt")).unwrap(), b"new");
    }

    #[test]
    fn review_pack_rechecks_the_repository_boundary_after_rendering() {
        let temp = TempDir::new();
        let output = temp.join("pack");
        let before = write_review_pack_with(&output, || Ok(data("old"))).unwrap();

        let result = write_review_pack_with(&output, || {
            fs::write(temp.join(".git"), b"checkout marker").unwrap();
            Ok(data("new"))
        });

        assert!(
            result
                .unwrap_err()
                .contains("is inside the version-control checkout")
        );
        for (i, path) in before.iter().enumerate() {
            assert_eq!(fs::read(path).unwrap(), data("old")[i]);
        }
        assert_eq!(inventory(&output).len(), before.len());
    }

    #[test]
    fn recheck_refuses_a_different_canonical_output_location() {
        let temp = TempDir::new();
        let base = pypath::resolve(&temp.0, true).unwrap();
        let destination = base.join("destination");
        let nested = base.join("nested");
        let alias = nested.join("..").join("destination");
        fs::create_dir(&destination).unwrap();
        fs::create_dir(&nested).unwrap();

        let approved = require_output_outside_repository(&destination).unwrap();
        recheck_output(&approved).unwrap();
        assert_eq!(
            recheck_output(&alias).unwrap_err(),
            "The approved output path changed whilst preparing the pack."
        );
        assert!(inventory(&destination).is_empty());
    }

    #[test]
    fn new_directory_rechecks_the_repository_boundary_after_rendering() {
        let temp = TempDir::new();
        let output = temp.join("pack");

        let result = write_new_files(&output, || {
            fs::write(temp.join(".git"), b"checkout marker").unwrap();
            Ok(vec![("report.txt".into(), b"new report".to_vec())])
        });

        assert!(
            result
                .unwrap_err()
                .contains("is inside the version-control checkout")
        );
        assert!(!output.exists());
        assert_eq!(inventory(&temp.0), [".git"]);
    }

    #[test]
    fn new_directory_exports_keep_a_pack_published_during_rendering() {
        let temp = TempDir::new();
        let output = temp.0.join("pack");
        let existing = output.join("report.txt");
        let error = write_new_files(&output, || {
            fs::create_dir(&output).unwrap();
            fs::write(&existing, b"first run").unwrap();
            Ok(vec![("report.txt".into(), b"second run".to_vec())])
        })
        .unwrap_err();

        assert_eq!(
            error,
            "Output already exists. Choose a new directory to preserve the previous run."
        );
        assert_eq!(fs::read(&existing).unwrap(), b"first run");
        assert_eq!(inventory(&output), ["report.txt"]);
    }
    #[test]
    fn new_directory_members_are_written_under_a_temporary_name() {
        let temp = TempDir::new();
        let output = temp.0.join("pack");
        write_new_with(
            &output,
            || Ok(vec![("first".into(), b"first".to_vec())]),
            &mut |file, bytes| {
                let names = inventory(&output);
                assert!(!output.join("first").exists());
                assert_eq!(names.len(), 1, "{names:?}");
                assert!(
                    names[0].starts_with("first.") && names[0].ends_with(".partial"),
                    "{names:?}"
                );
                file.write_all(bytes)
            },
        )
        .unwrap();
        assert_eq!(inventory(&output), ["first"]);
        assert_eq!(fs::read(output.join("first")).unwrap(), b"first");
    }

    #[test]
    fn new_directory_write_failure_removes_only_created_members() {
        let temp = TempDir::new();
        let output = temp.0.join("pack");
        let mut writes = 0;
        let result = write_new_with(
            &output,
            || {
                Ok(vec![
                    ("first".into(), b"first".to_vec()),
                    ("second".into(), b"second".to_vec()),
                ])
            },
            &mut |file, bytes| {
                writes += 1;
                file.write_all(bytes)?;
                if writes == 2 {
                    Err(io::Error::other("injected write failure"))
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.unwrap_err().contains("injected write failure"));
        assert!(!output.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_new_directory_the_parent_refuses_is_reported_without_writing() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDir::new();
        let sealed = temp.0.join("sealed");
        fs::create_dir(&sealed).unwrap();
        fs::set_permissions(&sealed, fs::Permissions::from_mode(0o500)).unwrap();
        // A privileged user creates directories anywhere, so nothing is refused.
        let privileged = fs::create_dir(sealed.join("probe")).is_ok();
        let mut write = <fs::File as Write>::write_all;
        let result = write_new_with(
            &sealed.join("pack"),
            || Ok(vec![("report.txt".into(), b"report".to_vec())]),
            &mut write,
        );
        fs::set_permissions(&sealed, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            privileged
                || (result
                    .as_ref()
                    .is_err_and(|e| e.contains("Permission denied"))
                    && !sealed.join("pack").exists()),
            "{result:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_new_directory_at_the_root_of_a_missing_drive_is_refused() {
        let root = (b'A'..=b'Z')
            .map(|letter| PathBuf::from(format!("{}:\\", letter as char)))
            .find(|root| !root.exists())
            .expect("a drive letter with no volume");
        let mut write = <fs::File as Write>::write_all;
        let result = write_new_with(
            &root,
            || Ok(vec![("report.txt".into(), b"report".to_vec())]),
            &mut write,
        );
        assert!(
            result.as_ref().is_err_and(|e| e.contains("(os error 3)")),
            "{result:?}"
        );
        assert!(!root.exists());
    }

    #[test]
    fn new_directory_collision_preserves_the_other_file_and_both_errors() {
        let temp = TempDir::new();
        let output = temp.0.join("pack-with-unowned-file");
        let result = write_new_with(
            &output,
            || {
                Ok(vec![
                    ("first".into(), b"first".to_vec()),
                    ("second".into(), b"second".to_vec()),
                ])
            },
            &mut |file, bytes| {
                file.write_all(bytes)?;
                fs::write(output.join("second"), b"unowned")?;
                Ok(())
            },
        );
        assert!(!output.join("first").exists());
        assert_eq!(fs::read(output.join("second")).unwrap(), b"unowned");
        let collision = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output.join("second"))
            .unwrap_err();
        let cleanup = fs::remove_dir(&output).unwrap_err();
        assert_eq!(
            result.unwrap_err(),
            format!(
                "Output write failed ({collision}) and its incomplete output could not be removed ({cleanup})."
            )
        );
    }
    #[test]
    fn partial_reservation_reports_a_missing_parent_without_creating_it() {
        let temp = TempDir::new();
        let missing = temp.0.join("not-created");
        let error = partial(&missing.join("report.md")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!missing.exists());
    }

    #[test]
    fn new_directory_write_failure_rolls_back_if_an_output_was_removed() {
        let temp = TempDir::new();
        let output = temp.0.join("pack");
        let result = write_new_with(
            &output,
            || {
                Ok(vec![
                    ("first".into(), b"first".to_vec()),
                    ("second".into(), b"second".to_vec()),
                ])
            },
            &mut |file, bytes| {
                if bytes == b"second" {
                    fs::remove_file(output.join("first"))?;
                    return Err(io::Error::other("injected write failure"));
                }
                file.write_all(bytes)
            },
        );
        assert_eq!(result.unwrap_err(), "injected write failure");
        assert!(!output.exists());
    }

    #[test]
    fn new_directory_cleanup_reports_member_removal_failure_and_continues() {
        let temp = TempDir::new();
        let output = temp.0.join("pack");
        let replaced = output.join("second");
        let marker = replaced.join("unowned");
        let result = write_new_with(
            &output,
            || {
                Ok(vec![
                    ("first".into(), b"first".to_vec()),
                    ("second".into(), b"second".to_vec()),
                    ("third".into(), b"third".to_vec()),
                ])
            },
            &mut |file, bytes| {
                file.write_all(bytes)?;
                if bytes == b"third" {
                    fs::remove_file(&replaced)?;
                    fs::create_dir(&replaced)?;
                    fs::write(&marker, b"preserve")?;
                    return Err(io::Error::other("injected write failure"));
                }
                Ok(())
            },
        );
        assert!(!output.join("first").exists());
        assert!(!output.join("third").exists());
        assert_eq!(fs::read(&marker).unwrap(), b"preserve");
        let cleanup = fs::remove_file(&replaced).unwrap_err();
        assert_eq!(
            result.unwrap_err(),
            format!(
                "Output write failed (injected write failure) and its incomplete output could not be removed ({cleanup})."
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn dangling_checkout_markers_and_symlinked_outputs_are_refused() {
        let temp = TempDir::new();
        fs::create_dir(temp.0.join("checkout")).unwrap();
        std::os::unix::fs::symlink("missing", temp.0.join("checkout/.git")).unwrap();
        std::os::unix::fs::symlink(temp.0.join("checkout"), temp.0.join("link")).unwrap();
        assert!(
            require_output_outside_repository(&temp.0.join("link/output"))
                .unwrap_err()
                .contains("which holds .git")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_with_a_trailing_separator_is_refused() {
        let temp = TempDir::new();
        let link = temp.0.join("link");
        std::os::unix::fs::symlink(temp.0.join("missing"), &link).unwrap();
        assert_eq!(
            require_new_output(&link.join("")).unwrap_err(),
            EXISTING_OUTPUT
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_dangling_link_with_a_trailing_backslash_is_refused() {
        let temp = TempDir::new();
        let link = temp.0.join("link");
        std::os::windows::fs::symlink_dir(temp.0.join("missing"), &link).unwrap();
        let mut trailing = link.into_os_string();
        trailing.push("\\");
        assert_eq!(
            require_new_output(Path::new(&trailing)).unwrap_err(),
            EXISTING_OUTPUT
        );
    }
}
