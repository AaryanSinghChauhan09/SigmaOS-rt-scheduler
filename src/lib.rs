#![forbid(unsafe_code)]
//! SigmaOS-rt-scheduler — real-time scheduling policy inspector.
//!
//! Parses /proc/<pid>/sched for policy/rt_priority, maps policy
//! names (SCHED_FIFO/RR/OTHER/BATCH/IDLE/DEADLINE), checks
//! /proc/sys/kernel/sched_rt_runtime_us and reports RT usage.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Policy {
    Other,
    Fifo,
    Rr,
    Batch,
    Idlele,
    Deadline,
    Unknown,
}

impl Policy {
    pub fn parse(name: &str) -> Self {
        match name.trim() {
            "SCHED_OTHER" | "other" => Self::Other,
            "SCHED_FIFO" | "fifo" => Self::Fifo,
            "SCHED_RR" | "rr" => Self::Rr,
            "SCHED_BATCH" | "batch" => Self::Batch,
            "SCHED_IDLE" | "idle" => Self::Idlele,
            "SCHED_DEADLINE" | "deadline" => Self::Deadline,
            _ => Self::Unknown,
        }
    }
    pub fn is_rt(self) -> bool {
        matches!(self, Self::Fifo | Self::Rr | Self::Deadline)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Other => "SCHED_OTHER",
            Self::Fifo => "SCHED_FIFO",
            Self::Rr => "SCHED_RR",
            Self::Batch => "SCHED_BATCH",
            Self::Idlele => "SCHED_IDLE",
            Self::Deadline => "SCHED_DEADLINE",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SchedInfo {
    pub pid: u32,
    pub comm: String,
    pub policy: Policy,
    pub rt_priority: i32,
    pub deadline: Option<(u64, u64, u64)>, // runtime, deadline, period (ns)
}

/// Parse /proc/<pid>/sched key: value lines.
pub fn parse_sched(text: &str, pid: u32) -> Option<SchedInfo> {
    let mut comm = String::new();
    let mut policy = Policy::Unknown;
    let mut rt_prio = 0;
    let mut dl: Option<(u64, u64, u64)> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("comm:") {
            comm = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("policy") {
            // "policy                             : 0"
            if let Some((_, v)) = rest.split_once(':') {
                let n: i32 = v.trim().parse().unwrap_or(-1);
                policy = match n {
                    0 => Policy::Other,
                    1 => Policy::Fifo,
                    2 => Policy::Rr,
                    3 => Policy::Batch,
                    5 => Policy::Idlele,
                    6 => Policy::Deadline,
                    _ => Policy::Unknown,
                };
            }
        } else if let Some(rest) = line.strip_prefix("rt_priority") {
            if let Some((_, v)) = rest.split_once(':') {
                rt_prio = v.trim().parse().unwrap_or(0);
            }
        } else if line.trim_start().starts_with("dl_runtime") {
            // dl_runtime : 1000000 ... (several ns fields follow)
            let nums: Vec<u64> = line
                .split(':')
                .nth(1)
                .unwrap_or("")
                .split_whitespace()
                .filter_map(|t| t.parse().ok())
                .collect();
            // sched shows dl_runtime/dl_deadline/dl_period on separate lines
            if line.contains("dl_runtime") && !nums.is_empty() {
                dl = Some((nums[0], 0, 0));
            }
        }
    }
    Some(SchedInfo {
        pid,
        comm,
        policy,
        rt_priority: rt_prio,
        deadline: dl,
    })
}

/// Parse `chrt -p <pid>` output → policy name + prio.
pub fn parse_chrt(text: &str) -> Option<(Policy, i32)> {
    // "pid 123's current scheduling policy: SCHED_FIFO\nscheduling priority: 50"
    let mut pol = None;
    let mut prio = 0;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("pid") {
            if let Some((_, v)) = rest.rsplit_once(':') {
                let name = v.trim();
                if name.starts_with("SCHED_") || name == "other" {
                    pol = Some(Policy::parse(name));
                }
            }
        } else if line.contains("scheduling priority") {
            if let Some((_, v)) = line.rsplit_once(':') {
                prio = v.trim().parse().unwrap_or(0);
            }
        }
    }
    pol.map(|p| (p, prio))
}

/// Collect sched info for all processes (limited scan).
pub fn scan_procs(proc_root: &Path, max: usize) -> Vec<SchedInfo> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(proc_root) else {
        return out;
    };
    for e in rd.flatten().take(max * 4) {
        let name = e.file_name();
        let Some(n) = name.to_str() else { continue };
        let Ok(pid) = n.parse::<u32>() else { continue };
        let sched = e.path().join("sched");
        if let Ok(t) = std::fs::read_to_string(&sched) {
            if let Some(info) = parse_sched(&t, pid) {
                out.push(info);
            }
        }
        if out.len() >= max {
            break;
        }
    }
    out
}

/// RT processes sorted by priority desc.
pub fn rt_processes(procs: &[SchedInfo]) -> Vec<&SchedInfo> {
    let mut v: Vec<_> = procs.iter().filter(|p| p.policy.is_rt()).collect();
    v.sort_by_key(|p| std::cmp::Reverse(p.rt_priority));
    v
}

/// RT bandwidth check: sched_rt_runtime_us vs period.
pub fn rt_bandwidth_ok(runtime_us: u64, period_us: u64) -> bool {
    // default 950000/1000000 = 95%; flag if runtime > period or 0
    runtime_us <= period_us && runtime_us > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sched_policy() {
        let t = "test (123, #threads: 1)\nse.sum_exec_runtime                          : 100.0\n\
                 se.vruntime                                     : 50.0\n\
                 nr_switches                                     : 10\n\
                 nr_voluntary_switches                           : 5\n\
                 nr_involuntary_switches                         : 5\n\
                 se.load.weight                                 : 1024\n\
                 policy                                          : 1\n\
                 rt_priority                                     : 50\n";
        let s = parse_sched(t, 123).unwrap();
        assert_eq!(s.policy, Policy::Fifo);
        assert_eq!(s.rt_priority, 50);
        assert_eq!(s.pid, 123);
    }

    #[test]
    fn parse_chrt_output() {
        let t = "pid 123's current scheduling policy: SCHED_RR\nscheduling priority: 10\n";
        let (p, pr) = parse_chrt(t).unwrap();
        assert_eq!(p, Policy::Rr);
        assert_eq!(pr, 10);
    }

    #[test]
    fn policy_parse_names() {
        assert_eq!(Policy::parse("SCHED_FIFO"), Policy::Fifo);
        assert_eq!(Policy::parse("SCHED_DEADLINE"), Policy::Deadline);
        assert!(Policy::Fifo.is_rt());
        assert!(!Policy::Other.is_rt());
    }

    #[test]
    fn rt_bandwidth() {
        assert!(rt_bandwidth_ok(950000, 1000000));
        assert!(!rt_bandwidth_ok(0, 1000000));
        assert!(!rt_bandwidth_ok(2000000, 1000000));
    }
}
