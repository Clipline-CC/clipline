//! Background jobs share one coordinator. Only it may write checkpoints.
//! A change of budget or priority cancels in-flight work and resumes from disk.
use super::*;
use std::collections::VecDeque;
use std::sync::mpsc::{self, RecvTimeoutError};

pub(super) fn groups(blocks: &[u32], workers: usize) -> VecDeque<Vec<u32>> {
    let mut groups = VecDeque::new();
    let mut iter = blocks.iter().copied().peekable();
    while let Some(first) = iter.next() {
        let mut group = vec![first];
        if workers > 1 && iter.peek() == Some(&(first + 1)) {
            group.push(iter.next().unwrap());
        }
        groups.push_back(group);
    }
    groups
}

// None ends this job, zero pauses it. On a budget change, keep completed
// sections and retry only unfinished ones with the new limit.
pub(super) fn fill(
    saved: &mut store::Snapshot<'_>,
    blocks: &[u32],
    mut budget: impl FnMut() -> Option<usize>,
    mut report: impl FnMut(&'static str, usize, usize),
    scan: impl Fn(&[u32], &AtomicBool) -> Result<Vec<Analysis>, String> + Sync,
) -> Result<bool, String> {
    let total = blocks.len();
    let mut remaining: Vec<_> = blocks
        .iter()
        .copied()
        .filter(|&b| saved.get(b).is_none())
        .collect();
    if remaining.is_empty() {
        return Ok(false);
    }
    let mut done = total - remaining.len();
    let mut paused = false;
    while done < total {
        let Some(workers) = budget() else {
            report("idle", 0, 0);
            return Ok(false);
        };
        if workers == 0 {
            if !paused {
                report("paused", done, total);
            }
            paused = true;
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        paused = false;
        report("running", done, total);
        let pending = Mutex::new(groups(&remaining, workers));
        let stop = AtomicBool::new(false);
        let count = workers.min(pending.lock().unwrap().len());
        let mut failure = None;
        std::thread::scope(|scope| {
            let (tx, rx) = mpsc::channel();
            for _ in 0..count {
                let (tx, stop, pending, scan) = (tx.clone(), &stop, &pending, &scan);
                let spawned = std::thread::Builder::new()
                    .name("combo-decode".into())
                    .spawn_scoped(scope, move || {
                        while !stop.load(Ordering::Relaxed) {
                            let Some(group) = pending.lock().unwrap().pop_front() else {
                                break;
                            };
                            let result = scan(&group, stop);
                            let failed = result.is_err();
                            if tx.send((group, result)).is_err() || failed {
                                break;
                            }
                        }
                    });
                if let Err(e) = spawned {
                    failure = Some(e.to_string());
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
            }
            drop(tx);
            loop {
                let message = rx.recv_timeout(Duration::from_millis(75));
                if !stop.load(Ordering::Relaxed) && budget() != Some(workers) {
                    stop.store(true, Ordering::Relaxed);
                }
                let (group, result) = match message {
                    Ok(value) => value,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                if stop.load(Ordering::Relaxed) {
                    continue;
                }
                let saved_group = result.and_then(|results| {
                    if results.len() != group.len() {
                        return Err("Incomplete combo analysis.".into());
                    }
                    for (block, analysis) in group.into_iter().zip(results) {
                        saved.save(block, &analysis)?;
                        done += 1;
                        if done < total {
                            report("running", done, total);
                        }
                    }
                    Ok(())
                });
                if let Err(e) = saved_group {
                    failure = Some(e);
                    stop.store(true, Ordering::Relaxed);
                }
            }
        });
        if let Some(e) = failure {
            return Err(e);
        }
        remaining.retain(|&b| saved.get(b).is_none());
    }
    report("complete", total, total);
    Ok(true)
}
