//! What the tests share.

use std::path::PathBuf;

use laravel::Application;

use crate::app::configure_in;

/// The application with an empty database and its files in a new folder of its own.
pub fn app() -> Application {
    configure_in(&data_dir()).create()
}

/// A new folder. The system clears its temporary files, so the tests don't.
pub fn data_dir() -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);

    let started = std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |time| time.as_nanos());
    let name = format!(
        "nexus-test-{}-{started}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let directory = std::env::temp_dir().join(name);
    std::fs::create_dir_all(&directory).expect("the temporary folder is writable");

    directory
}
