//! Magic: saying what you want and watching the edit happen.
//!
//! Editroom's Magic asks an AI — Claude, ChatGPT, or the Mac's own model — to make the edit, and
//! the AI drives the editor through the MCP tools (`Magic/MagicAgent.swift`, `Magic/MagicPlan.swift`).
//! This is the same shape without the model: a request is read into a list of [`Edit`]s, and the
//! edits are applied to the project one undoable step at a time.
//!
//! The request reader here is the *Local* option's role — deterministic, offline, no keys. An AI
//! can be put in front of it later by turning its tool calls into the same [`Edit`] list
//! (`docs/spec-engine.md` §7.4), and everything downstream keeps working.

pub mod agent;
pub mod apply;
pub mod auto_edit;
pub mod llm;
pub mod planner;
pub mod show;

pub use apply::{Outcome, apply};
pub use llm::{Config, LlmError};
pub use planner::{Edit, Plan, plan};
pub use show::Show;
