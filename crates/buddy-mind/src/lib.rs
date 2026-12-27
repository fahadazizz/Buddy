//! Buddy's brain (ONE_MIND.md): one AI that hears the person, sees the
//! screen and uses the PC, in one conversation.
#![forbid(unsafe_code)]

mod command;
mod guard;
mod hands;
mod learn;
mod live;
mod mind;
mod read;

pub use hands::Hands;
pub use learn::{Learner, Note, Notes};
pub use mind::{In, LAST_LOOK, Mind, Out, in_words, say};
