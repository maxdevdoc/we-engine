//! Rolling frame statistics (p50/p95 over the last N samples).

use std::collections::VecDeque;

#[derive(Debug, Clone)]
pub struct Rolling {
    buf: VecDeque<f32>,
    cap: usize,
}

impl Rolling {
    pub fn new(cap: usize) -> Self {
        Rolling { buf: VecDeque::with_capacity(cap), cap: cap.max(1) }
    }
    pub fn push(&mut self, v: f32) {
        if !v.is_finite() {
            return;
        }
        if self.buf.len() == self.cap {
            self.buf.pop_front();
        }
        self.buf.push_back(v);
    }
    pub fn clear(&mut self) {
        self.buf.clear();
    }
    pub fn len(&self) -> usize {
        self.buf.len()
    }
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
    pub fn is_full(&self) -> bool {
        self.buf.len() == self.cap
    }
    pub fn cap(&self) -> usize {
        self.cap
    }
    pub fn last(&self) -> Option<f32> {
        self.buf.back().copied()
    }
    /// Nearest-rank percentile, `q` in 0..=1. `None` when empty.
    pub fn percentile(&self, q: f32) -> Option<f32> {
        percentile(self.buf.iter().copied(), q)
    }
    pub fn p50(&self) -> Option<f32> {
        self.percentile(0.5)
    }
    pub fn p95(&self) -> Option<f32> {
        self.percentile(0.95)
    }
    pub fn min(&self) -> Option<f32> {
        self.buf.iter().copied().reduce(f32::min)
    }
    pub fn max(&self) -> Option<f32> {
        self.buf.iter().copied().reduce(f32::max)
    }
    pub fn mean(&self) -> Option<f32> {
        (!self.buf.is_empty()).then(|| self.buf.iter().sum::<f32>() / self.buf.len() as f32)
    }
}

pub fn percentile(it: impl Iterator<Item = f32>, q: f32) -> Option<f32> {
    let mut v: Vec<f32> = it.collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f32::total_cmp);
    let i = ((v.len() - 1) as f32 * q.clamp(0.0, 1.0)).round() as usize;
    Some(v[i])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rolling_percentiles() {
        let mut r = Rolling::new(100);
        for i in 1..=200 {
            r.push(i as f32);
        }
        assert_eq!(r.len(), 100);
        assert_eq!(r.p50(), Some(151.0));
        assert_eq!(r.p95(), Some(195.0));
        assert_eq!(r.max(), Some(200.0));
        r.push(f32::NAN);
        assert_eq!(r.len(), 100);
    }
}
