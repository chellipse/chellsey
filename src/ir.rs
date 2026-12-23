pub(crate) mod analysis;
mod inline;
mod load_elim;
mod lower;
mod object_size;
mod opt;
mod types;
mod verify;

pub use inline::inline_always;
pub use lower::lower;
pub use object_size::{fold_checked_calls, resolve_object_sizes};
pub use opt::{Pass, optimize, sccp};
pub use types::*;
pub use verify::verify;
