// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

pub struct ForkStorm {
    stop: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
}

impl ForkStorm {
    pub fn start(dir: &Path) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let workers = (0..4)
            .map(|_| {
                let stop = Arc::clone(&stop);
                let dir = dir.to_path_buf();
                std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let status = std::process::Command::new("/bin/sh")
                            .args(["-c", ":"])
                            .current_dir(&dir)
                            .status()
                            .unwrap();
                        assert!(status.success());
                    }
                })
            })
            .collect();
        Self { stop, workers }
    }

    pub fn finish(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for worker in self.workers.drain(..) {
            worker.join().unwrap();
        }
    }
}

impl Drop for ForkStorm {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}
