//! Concurrent and interrupted `plenum connect --save` runs, driven through the real binary.

#![allow(
    clippy::as_conversions,
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    clippy::print_stdout,
    clippy::unwrap_used,
    reason = "test code"
)]

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir()
            .join(format!("plenum_config_concurrency_{tag}_{}_{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    fn local_config(&self) -> PathBuf {
        self.0.join(".plenum").join("config.json")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn save_command(project: &Path, name: &str, location: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plenum"));
    command
        .args(["connect", "--engine", "sqlite", "--file", "/tmp/unused.db"])
        .args(["--name", name, "--save", location, "--project-path"])
        .arg(project)
        .current_dir(project)
        .env("HOME", project)
        .env("XDG_CONFIG_HOME", project.join("xdg"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn save(project: &Path, name: &str, location: &str) -> Value {
    let output = save_command(project, name, location).output().unwrap();
    serde_json::from_slice(&output.stdout).unwrap()
}

fn saved_names(project: &Value) -> BTreeSet<String> {
    project["connections"].as_object().unwrap().keys().cloned().collect()
}

fn read_json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("torn config ({e}): {text:?}"))
}

fn save_from_many_processes(project: &Path, location: &str, config: &Path) -> BTreeSet<String> {
    const WRITERS: usize = 8;
    const SAVES_PER_WRITER: usize = 15;
    let finished = AtomicBool::new(false);

    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            while !finished.load(Ordering::Relaxed) {
                if config.exists() {
                    read_json(config);
                }
                std::thread::sleep(Duration::from_micros(200));
            }
        });
        let mut writers = Vec::new();
        for writer in 0..WRITERS {
            writers.push(scope.spawn(move || {
                (0..SAVES_PER_WRITER)
                    .map(|n| {
                        let name = format!("w{writer}-{n}");
                        let envelope = save(project, &name, location);
                        (name, envelope)
                    })
                    .collect::<Vec<_>>()
            }));
        }
        let results: Vec<_> =
            writers.into_iter().map(std::thread::ScopedJoinHandle::join).collect();
        finished.store(true, Ordering::Relaxed);
        reader.join().unwrap();

        results
            .into_iter()
            .flat_map(|writer| writer.unwrap())
            .map(|(name, envelope)| {
                assert_eq!(envelope["ok"], true, "save of {name} failed: {envelope}");
                name
            })
            .collect()
    })
}

#[test]
fn every_acknowledged_local_save_is_kept() {
    let scratch = Scratch::new("local");
    let expected = save_from_many_processes(&scratch.0, "local", &scratch.local_config());
    assert_eq!(saved_names(&read_json(&scratch.local_config())), expected);
}

#[test]
fn every_acknowledged_global_save_is_kept() {
    let scratch = Scratch::new("global");
    let config = scratch.0.join("xdg").join("plenum").join("connections.json");
    let expected = save_from_many_processes(&scratch.0, "global", &config);
    let saved = read_json(&config);
    assert_eq!(saved_names(&saved["projects"][scratch.0.to_str().unwrap()]), expected);
}

#[cfg(unix)]
#[test]
fn saving_leaves_nothing_but_the_config_in_the_versioned_directory() {
    let scratch = Scratch::new("litter");
    save_from_many_processes(&scratch.0, "local", &scratch.local_config());
    let files: Vec<_> = std::fs::read_dir(scratch.0.join(".plenum"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(files, ["config.json"]);
}

#[test]
fn killed_writers_never_damage_the_config_or_block_later_saves() {
    let scratch = Scratch::new("killed");
    assert_eq!(save(&scratch.0, "baseline", "local")["ok"], true);
    let mut acknowledged = BTreeSet::from(["baseline".to_string()]);

    for round in 0..60_u64 {
        let name = format!("k{round}");
        let mut child = save_command(&scratch.0, &name, "local").spawn().unwrap();
        std::thread::sleep(Duration::from_micros(round * 150));
        let _ = child.kill();
        let output = child.wait_with_output().unwrap();
        if output.status.success() {
            acknowledged.insert(name);
        }
        let saved = saved_names(&read_json(&scratch.local_config()));
        assert!(saved.is_superset(&acknowledged), "lost {:?}", acknowledged.difference(&saved));
    }

    assert_eq!(save(&scratch.0, "after", "local")["ok"], true);
    assert!(saved_names(&read_json(&scratch.local_config())).contains("after"));
}

#[test]
fn files_left_by_an_interrupted_write_are_ignored_and_replaced() {
    let scratch = Scratch::new("leftover");
    assert_eq!(save(&scratch.0, "old", "local")["ok"], true);
    let directory = scratch.0.join(".plenum");
    std::fs::write(directory.join("config.json.tmp"), "{\"connections\": {\"ol").unwrap();
    std::fs::write(directory.join("config.json.lock"), "").unwrap();

    let listed = Command::new(env!("CARGO_BIN_EXE_plenum"))
        .args(["connect", "--list"])
        .current_dir(&scratch.0)
        .env("HOME", &scratch.0)
        .env("XDG_CONFIG_HOME", scratch.0.join("xdg"))
        .output()
        .unwrap();
    let listed: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(listed["data"]["connections"][0]["name"], "old", "{listed}");

    assert_eq!(save(&scratch.0, "new", "local")["ok"], true);
    let expected = BTreeSet::from(["new".to_string(), "old".to_string()]);
    assert_eq!(saved_names(&read_json(&scratch.local_config())), expected);
    assert!(!directory.join("config.json.tmp").exists());
}
