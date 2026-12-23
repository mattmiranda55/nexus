//! A project's Laravel log: finding it, following it and reading it back.

mod entry;
mod file;
mod follow;
mod parse;

pub use entry::{Entry, Frame, Level, TimeWindow};
pub use file::{LogFile, Mark, clear, enable_daily_file, files, read_recent};
pub use follow::{Update, follow};
pub use parse::{Accumulator, frame, parse};
