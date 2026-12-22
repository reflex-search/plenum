//! Exhaustive model of concurrent config saves.
//!
//! This is a hand-written copy of the protocol in `src/config/store.rs`, not shared code. The
//! compiler does not notice if the order of steps there changes: update `Model::next_state` with
//! it. `tests/config_concurrency.rs` checks the same properties on the real binary.
//!
//! A writer that gives up waiting for the lock is the same as one that crashes before it has it.
//! Removing a leftover temporary file and creating the new one is a single step here.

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

use stateright::{Checker, Model, Property};

const WRITERS: usize = 3;
const ALL_SAVED: u8 = (1 << WRITERS) - 1;
const ACKED_IS_KEPT: &str = "every acknowledged save is in the config";
const NEVER_TORN: &str = "a reader never sees a torn config";
const EXCLUSIVE: &str = "at most one writer is between lock and unlock";
const ALL_SUCCEED: &str = "all writers can succeed";

#[derive(Clone, Copy, PartialEq)]
enum Protocol {
    /// What `src/config/store.rs` does.
    LockAndRename,
    /// The same, but trusting a lock on a lock file that was discarded in the meantime.
    UncheckedLockFile,
    /// What Plenum 2 did: read, then truncate and write in place, without a lock.
    WriteInPlace,
}

/// One bit per writer whose connection the file contains.
type Saved = u8;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Content {
    Torn,
    Whole(Saved),
}

/// Identifies a lock file apart from its path, like an inode.
type LockFile = u8;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Writer {
    Start,
    Opened(LockFile),
    Locked(LockFile),
    Verified(LockFile),
    Loaded(Option<LockFile>, Saved),
    Writing(Option<LockFile>, Saved),
    Synced(LockFile),
    Renamed(LockFile),
    Unlinked(LockFile),
    Acknowledged,
    Dead,
}

impl Writer {
    fn open_file(self) -> Option<LockFile> {
        match self {
            Self::Opened(file)
            | Self::Locked(file)
            | Self::Verified(file)
            | Self::Synced(file)
            | Self::Renamed(file)
            | Self::Unlinked(file) => Some(file),
            Self::Loaded(file, _) | Self::Writing(file, _) => file,
            Self::Start | Self::Acknowledged | Self::Dead => None,
        }
    }

    fn holds(self, wanted: LockFile) -> bool {
        !matches!(self, Self::Opened(_)) && self.open_file() == Some(wanted)
    }

    fn in_critical_section(self) -> bool {
        matches!(
            self,
            Self::Verified(_)
                | Self::Loaded(..)
                | Self::Writing(..)
                | Self::Synced(_)
                | Self::Renamed(_)
        )
    }

    fn is_finished(self) -> bool {
        matches!(self, Self::Acknowledged | Self::Dead)
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct State {
    config: Content,
    temp: Option<Content>,
    lock_path: Option<LockFile>,
    writers: [Writer; WRITERS],
    reader_saw: Option<Content>,
}

impl State {
    fn unused_lock_file(&self) -> LockFile {
        let in_use = |file| {
            self.lock_path == Some(file) || self.writers.iter().any(|w| w.open_file() == Some(file))
        };
        (0..=LockFile::MAX).find(|file| !in_use(*file)).unwrap()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Step(usize),
    Crash(usize),
    Read,
}

impl Model for Protocol {
    type State = State;
    type Action = Action;

    fn init_states(&self) -> Vec<State> {
        vec![State {
            config: Content::Whole(0),
            temp: None,
            lock_path: None,
            writers: [Writer::Start; WRITERS],
            reader_saw: None,
        }]
    }

    fn actions(&self, state: &State, actions: &mut Vec<Action>) {
        for (id, writer) in state.writers.iter().enumerate() {
            if !writer.is_finished() {
                actions.extend([Action::Step(id), Action::Crash(id)]);
            }
        }
        actions.push(Action::Read);
    }

    fn next_state(&self, last: &State, action: Action) -> Option<State> {
        let mut state = last.clone();
        let id = match action {
            Action::Read => {
                state.reader_saw = Some(last.config);
                return Some(state);
            }
            Action::Crash(id) => {
                state.writers[id] = Writer::Dead;
                return Some(state);
            }
            Action::Step(id) => id,
        };

        state.writers[id] = match last.writers[id] {
            Writer::Start if *self == Self::WriteInPlace => load(last, None),
            Writer::Start => {
                let file = last.lock_path.unwrap_or_else(|| last.unused_lock_file());
                state.lock_path = Some(file);
                Writer::Opened(file)
            }
            Writer::Opened(file) if last.writers.iter().any(|w| w.holds(file)) => Writer::Start,
            Writer::Opened(file) => Writer::Locked(file),
            Writer::Locked(file)
                if *self == Self::LockAndRename && last.lock_path != Some(file) =>
            {
                Writer::Start
            }
            Writer::Locked(file) => Writer::Verified(file),
            Writer::Verified(file) => load(last, Some(file)),
            Writer::Loaded(lock, saved) => {
                match lock {
                    Some(_) => state.temp = Some(Content::Torn),
                    None => state.config = Content::Torn,
                }
                Writer::Writing(lock, saved)
            }
            Writer::Writing(Some(file), saved) => {
                state.temp = Some(Content::Whole(saved | 1 << id));
                Writer::Synced(file)
            }
            Writer::Writing(None, saved) => {
                state.config = Content::Whole(saved | 1 << id);
                Writer::Acknowledged
            }
            Writer::Synced(file) => match state.temp.take() {
                Some(content) => {
                    state.config = content;
                    Writer::Renamed(file)
                }
                None => Writer::Dead,
            },
            Writer::Renamed(file) => {
                state.lock_path = None;
                Writer::Unlinked(file)
            }
            Writer::Unlinked(_) => Writer::Acknowledged,
            Writer::Acknowledged | Writer::Dead => return None,
        };
        Some(state)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always(ACKED_IS_KEPT, |_, state: &State| match state.config {
                Content::Torn => true,
                Content::Whole(saved) => state
                    .writers
                    .iter()
                    .enumerate()
                    .all(|(id, w)| *w != Writer::Acknowledged || saved & (1 << id) != 0),
            }),
            Property::always(NEVER_TORN, |_, state: &State| {
                state.reader_saw != Some(Content::Torn)
            }),
            Property::always(EXCLUSIVE, |_, state: &State| {
                state.writers.iter().filter(|w| w.in_critical_section()).count() <= 1
            }),
            Property::sometimes(ALL_SUCCEED, |_, state: &State| {
                state.writers == [Writer::Acknowledged; WRITERS]
                    && state.config == Content::Whole(ALL_SAVED)
            }),
        ]
    }
}

/// A config that does not parse makes the writer report an error and stop.
fn load(state: &State, lock: Option<LockFile>) -> Writer {
    match state.config {
        Content::Whole(saved) => Writer::Loaded(lock, saved),
        Content::Torn => Writer::Dead,
    }
}

fn explore(protocol: Protocol) -> impl Checker<Protocol> {
    let checker = protocol.checker().threads(2).spawn_bfs().join();
    println!("{} unique states, depth {}", checker.unique_state_count(), checker.max_depth());
    checker
}

#[test]
fn locked_atomic_saves_are_never_lost_or_torn() {
    let checker = explore(Protocol::LockAndRename);
    assert!(checker.is_done());
    checker.assert_properties();
}

#[test]
fn the_model_finds_the_lost_updates_and_torn_reads_of_writing_in_place() {
    let checker = explore(Protocol::WriteInPlace);
    checker.assert_any_discovery(ACKED_IS_KEPT);
    checker.assert_any_discovery(NEVER_TORN);
}

#[test]
fn a_lock_on_a_discarded_lock_file_breaks_mutual_exclusion() {
    let checker = explore(Protocol::UncheckedLockFile);
    checker.assert_any_discovery(EXCLUSIVE);
}
