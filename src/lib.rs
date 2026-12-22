//! coxhup：小鹤音形改进版的单字核心、码表生成与前端。

pub mod core;
pub mod ffi;
pub mod tablegen;
pub mod ui;

pub use core::{
    Backend, Candidate, CharTable, Decoder, DecoderConfig, Entry, LearningRecord,
    LearningSelection, Lexicon, OctagramLm, PrefixTree, ScoringWeights, TableError, UserMemory,
    UserWord,
};
