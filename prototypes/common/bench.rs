//! Shared, dependency-free benchmark marks for the chat prototypes (Windows only).
//! Each mark records wall time since start, process CPU time (user + kernel),
//! working set, private bytes and peak working set.

#![allow(dead_code)]

use std::fmt::Write as _;
use std::time::Instant;

#[repr(C)]
#[derive(Default)]
struct FileTime {
    low: u32,
    high: u32,
}

#[repr(C)]
#[derive(Default)]
struct MemCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set: usize,
    working_set: usize,
    quota_peak_paged_pool: usize,
    quota_paged_pool: usize,
    quota_peak_non_paged_pool: usize,
    quota_non_paged_pool: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_usage: usize,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> isize;
    fn GetProcessTimes(
        p: isize,
        creation: *mut FileTime,
        exit: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> i32;
    fn K32GetProcessMemoryInfo(p: isize, counters: *mut MemCounters, cb: u32) -> i32;
}

fn ft_ms(f: &FileTime) -> f64 {
    (((f.high as u64) << 32) | f.low as u64) as f64 / 10_000.0
}

#[derive(Debug, Clone)]
pub struct Mark {
    pub name: String,
    pub wall_ms: f64,
    pub cpu_ms: f64,
    pub working_set_mb: f64,
    pub private_mb: f64,
    pub peak_working_set_mb: f64,
}

pub struct Bench {
    start: Instant,
    marks: Vec<Mark>,
}

fn sample() -> (f64, f64, f64, f64) {
    unsafe {
        let p = GetCurrentProcess();
        let (mut c, mut e, mut k, mut u) = (
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
        );
        GetProcessTimes(p, &mut c, &mut e, &mut k, &mut u);
        let mut m = MemCounters {
            cb: std::mem::size_of::<MemCounters>() as u32,
            ..Default::default()
        };
        K32GetProcessMemoryInfo(p, &mut m, m.cb);
        let mb = |b: usize| b as f64 / (1024.0 * 1024.0);
        (
            ft_ms(&k) + ft_ms(&u),
            mb(m.working_set),
            mb(m.private_usage),
            mb(m.peak_working_set),
        )
    }
}

impl Bench {
    /// Call first thing in main().
    pub fn start() -> Self {
        Self {
            start: Instant::now(),
            marks: Vec::new(),
        }
    }

    pub fn elapsed_ms(&self) -> f64 {
        self.start.elapsed().as_secs_f64() * 1000.0
    }

    pub fn mark(&mut self, name: &str) {
        let (cpu, ws, private, peak) = sample();
        self.marks.push(Mark {
            name: name.to_string(),
            wall_ms: self.elapsed_ms(),
            cpu_ms: cpu,
            working_set_mb: ws,
            private_mb: private,
            peak_working_set_mb: peak,
        });
    }

    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    /// Write `{"marks":[...]}` as JSON (no serde needed).
    pub fn write(&self, path: &str) -> std::io::Result<()> {
        let mut s = String::from("{\"marks\":[\n");
        for (i, m) in self.marks.iter().enumerate() {
            let _ = write!(
                s,
                "  {{\"name\":\"{}\",\"wall_ms\":{:.1},\"cpu_ms\":{:.1},\"working_set_mb\":{:.2},\"private_mb\":{:.2},\"peak_working_set_mb\":{:.2}}}{}\n",
                m.name, m.wall_ms, m.cpu_ms, m.working_set_mb, m.private_mb, m.peak_working_set_mb,
                if i + 1 < self.marks.len() { "," } else { "" }
            );
        }
        s.push_str("]}\n");
        std::fs::write(path, s)
    }
}
