use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use cpui::Waker;
use pdfrepwd::core::{self, ActionOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Remove,
    Protect,
}

impl JobKind {
    pub fn title(self) -> &'static str {
        match self {
            JobKind::Remove => "移除限制",
            JobKind::Protect => "设置限制",
        }
    }
}

#[derive(Debug, Clone)]
pub enum FileResult {
    Created(PathBuf),
    Skipped(String),
    Failed(String),
}

#[derive(Debug)]
pub enum JobEvent {
    FilesFound { files: Vec<PathBuf> },
    FileFinished {
        path: PathBuf,
        result: FileResult,
    },
    Finished {
        total: usize,
        created: usize,
        skipped: usize,
        failed: usize,
        cancelled: bool,
        elapsed_ms: u128,
    },
}

fn send(tx: &Sender<JobEvent>, waker: &Waker, event: JobEvent) {
    let _ = tx.send(event);
    waker.wake();
}

/// Processes `paths` on a background thread. Events are delivered over the returned receiver;
/// every event wakes the UI through `waker`.
pub fn spawn(
    kind: JobKind,
    paths: Vec<PathBuf>,
    password: String,
    waker: Waker,
) -> (Receiver<JobEvent>, Arc<AtomicBool>) {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_flag = Arc::clone(&cancel);
    std::thread::spawn(move || {
        let started = Instant::now();
        let files = core::collect_files(&paths);
        send(
            &tx,
            &waker,
            JobEvent::FilesFound {
                files: files.clone(),
            },
        );

        let mut created = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;
        let mut cancelled = false;

        for path in files.iter() {
            if cancel_flag.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let outcome = match kind {
                JobKind::Remove => core::remove_restrictions(path),
                JobKind::Protect => core::apply_restrictions(path, &password),
            };
            let result = match outcome {
                Ok(ActionOutcome::Created(out)) => {
                    created += 1;
                    crate::logging::info(format_args!(
                        "[{}] {}\n    => 已生成 {}",
                        kind.title(),
                        path.display(),
                        out.display()
                    ));
                    FileResult::Created(out)
                }
                Ok(ActionOutcome::Skipped(reason)) => {
                    skipped += 1;
                    crate::logging::info(format_args!(
                        "[{}] {}\n    => 跳过：{}",
                        kind.title(),
                        path.display(),
                        reason
                    ));
                    FileResult::Skipped(reason)
                }
                Err(err) => {
                    failed += 1;
                    crate::logging::error(format_args!(
                        "[{}] {}\n    => 失败：{}",
                        kind.title(),
                        path.display(),
                        err
                    ));
                    FileResult::Failed(err.to_string())
                }
            };
            send(
                &tx,
                &waker,
                JobEvent::FileFinished {
                    path: path.clone(),
                    result,
                },
            );
        }

        let summary = if cancelled {
            format!(
                "[{}] 已取消：共 {} 个文件，生成 {}，跳过 {}，失败 {}",
                kind.title(),
                files.len(),
                created,
                skipped,
                failed
            )
        } else {
            format!(
                "[{}] 完成：共 {} 个文件，生成 {}，跳过 {}，失败 {}，用时 {:.1}s",
                kind.title(),
                files.len(),
                created,
                skipped,
                failed,
                started.elapsed().as_secs_f32()
            )
        };
        if failed > 0 {
            crate::logging::warn(format_args!("{summary}"));
        } else {
            crate::logging::info(format_args!("{summary}"));
        }
        send(
            &tx,
            &waker,
            JobEvent::Finished {
                total: files.len(),
                created,
                skipped,
                failed,
                cancelled,
                elapsed_ms: started.elapsed().as_millis(),
            },
        );
    });
    (rx, cancel)
}
