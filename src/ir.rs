pub(crate) mod analysis;
mod inline;
mod load_elim;
mod lower;
mod opt;
mod types;
mod verify;

pub use inline::inline_always;
pub use lower::lower;
pub use opt::{Pass, optimize};
pub use types::*;
pub use verify::verify;
