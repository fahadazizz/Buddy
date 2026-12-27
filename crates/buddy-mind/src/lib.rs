//! Buddy's brain (ONE_MIND.md): one AI that hears the person, sees the
//! screen and uses the PC, in one conversation.
#![forbid(unsafe_code)]

mod guard;
mod hands;
mod live;
mod mind;

pub use hands::Hands;
pub use mind::{In, Mind, Out, in_words, say};
