#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! sigmaos-rt — RT scheduling inspector CLI.
//!
//! Usage: sigmaos-rt scan [max-procs] | sigmaos-rt chrt <pid> | sigmaos-rt policy <pid>
//! Env SIGMAOS_PROC overrides /proc.

use rt_scheduler as lib;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: sigmaos-rt <scan|chrt|policy> [args]");
        return ExitCode::from(2);
    }
    let proc_root = PathBuf::from(std::env::var("SIGMAOS_PROC").unwrap_or_else(|_| "/proc".into()));
    match args[1].as_str() {
        "scan" => {
            let max: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(500);
            let procs = lib::scan_procs(&proc_root, max);
            let rt = lib::rt_processes(&procs);
            println!("scanned {} proc(s), {} RT", procs.len(), rt.len());
            for p in rt.iter().take(20) {
                println!(
                    "  pid {:>7} prio {:>3} {} {}",
                    p.pid,
                    p.rt_priority,
                    p.policy.label(),
                    p.comm
                );
            }
            if rt.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        "chrt" => {
            let Some(pid) = args.get(2) else {
                eprintln!("usage: sigmaos-rt chrt <pid>");
                return ExitCode::from(2);
            };
            match std::process::Command::new("chrt")
                .args(["-p", pid])
                .output()
            {
                Ok(o) => {
                    print!("{}", String::from_utf8_lossy(&o.stdout));
                    if let Some((p, pr)) = lib::parse_chrt(&String::from_utf8_lossy(&o.stdout)) {
                        println!("→ {} prio {}", p.label(), pr);
                    }
                    if o.status.success() {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::FAILURE
                    }
                }
                Err(e) => {
                    eprintln!("chrt: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        "policy" => {
            let Some(pid) = args.get(2).and_then(|s| s.parse::<u32>().ok()) else {
                eprintln!("usage: sigmaos-rt policy <pid>");
                return ExitCode::from(2);
            };
            let sched = proc_root.join(pid.to_string()).join("sched");
            match std::fs::read_to_string(&sched) {
                Ok(t) => match lib::parse_sched(&t, pid) {
                    Some(s) => {
                        println!(
                            "pid {} {}: {} rt_prio={}",
                            s.pid,
                            s.comm,
                            s.policy.label(),
                            s.rt_priority
                        );
                        ExitCode::SUCCESS
                    }
                    None => {
                        eprintln!("parse failed");
                        ExitCode::FAILURE
                    }
                },
                Err(e) => {
                    eprintln!("{sched:?}: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("usage: sigmaos-rt <scan|chrt|policy> [args]");
            ExitCode::from(2)
        }
    }
}
