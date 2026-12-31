//! 各条线路的先后。先按短时限各试一遍；只是没等够就换掉的，别的都不行了再回来：
//! 没有回应的和不认 Range 的按平常的时限再试一次，太慢的留到最后，从估计最早下完的开始

use std::collections::VecDeque;
use std::time::Duration;

use super::Route;
use crate::error::UpdateError;

/// 要尝试的一条线路
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Leg {
    pub route: Route,
    /// 刚走通过，迟迟没有回应时多等一会儿。只说明它连得上，下大文件快不快还得看
    pub proven: bool,
    /// 换别的也不行，或者上次就是这样才走通的：按平常的时限等，也接受它从头给整个文件
    pub patient: bool,
    /// 没有别的线路可换了，再慢也等它
    pub last: bool,
}

/// 依次给出下一条要试的线路，每条最多三次
pub(crate) struct Legs {
    waiting: VecDeque<Leg>,
    /// 太慢的，和照当时的速度还要多久
    slow: Vec<(Duration, Leg)>,
}

impl Legs {
    pub fn new(legs: impl IntoIterator<Item = Leg>) -> Self {
        Self {
            waiting: legs.into_iter().collect(),
            slow: Vec::new(),
        }
    }

    /// 这条线路没走通；只是没等够的排到后面再来
    pub fn come_back(&mut self, leg: &Leg, error: &UpdateError) {
        let UpdateError::TooSlow { needs, .. } = error else {
            return;
        };
        let leg = leg.clone();
        match *needs {
            Some(needs) => self.slow.push((needs, leg)),
            None if leg.patient || leg.last => {}
            None => self.waiting.push_back(Leg {
                patient: true,
                ..leg
            }),
        }
    }
}

impl Iterator for Legs {
    type Item = Leg;

    fn next(&mut self) -> Option<Leg> {
        if let Some(leg) = self.waiting.pop_front() {
            let last = self.waiting.is_empty() && self.slow.is_empty();
            return Some(Leg { last, ..leg });
        }
        let fastest = (0..self.slow.len()).min_by_key(|&index| self.slow[index].0)?;
        let (_, leg) = self.slow.remove(fastest);
        Some(Leg { last: true, ..leg })
    }
}
