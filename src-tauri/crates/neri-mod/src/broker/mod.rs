//! 模组提出请求以后，做与不做的规则：权限、次数、用户在不在场

mod allowance;
mod attention;
mod questions;
mod table;

pub(crate) use allowance::{Burst, Quota};
pub(crate) use attention::Attention;
pub use questions::Wish;
pub(crate) use questions::{Consent, Questions};
pub(crate) use table::{rule, Count, Gate, Rule};
