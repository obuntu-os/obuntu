//! RAII phase timers and Chrome Trace event structures.

use crate::TelemetrySink;
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct TraceEvent {
    pub category: &'static str,
    pub name: &'static str,
    pub start_ns: u64,
    pub duration_ns: u64,
}

pub struct PhaseTimer<'a> {
    sink: &'a TelemetrySink,
    category: &'static str,
    name: &'static str,
    start_ns: u64,
    started: Instant,
}

impl<'a> PhaseTimer<'a> {
    #[inline]
    pub fn new(sink: &'a TelemetrySink, category: &'static str, name: &'static str) -> Self {
        Self {
            sink,
            category,
            name,
            start_ns: sink.elapsed_ns(),
            started: Instant::now(),
        }
    }

    #[inline]
    pub fn elapsed_ns(&self) -> u64 {
        self.started.elapsed().as_nanos() as u64
    }
}

impl Drop for PhaseTimer<'_> {
    fn drop(&mut self) {
        self.sink.record_phase(TraceEvent {
            category: self.category,
            name: self.name,
            start_ns: self.start_ns,
            duration_ns: self.started.elapsed().as_nanos() as u64,
        });
    }
}
