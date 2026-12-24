//! The file: JSON lines, compressed with zstd as they are written.

use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    path::Path,
    sync::mpsc::{channel, Sender, TryRecvError},
    thread::JoinHandle,
};

use crate::Line;

/// Writes on a thread of its own, so a call only formats its line.
pub(crate) struct Writer {
    lines: Option<Sender<String>>,
    thread: Option<JoinHandle<()>>,
    /// Asked, but no product call has come of it yet.
    waiting: Option<Line>,
}

impl Writer {
    pub(crate) fn create(path: &Path) -> std::io::Result<Self> {
        let mut encoder = zstd::Encoder::new(File::create_new(path)?, 3)?;
        let (lines, written) = channel::<String>();
        let thread = std::thread::Builder::new()
            .name("rusty-recording".to_owned())
            .spawn(move || {
                // Written out whenever nothing waits, so the file reaches as
                // far as a crash.
                loop {
                    let result = match written.try_recv() {
                        Ok(line) => encoder.write_all(line.as_bytes()),
                        Err(TryRecvError::Disconnected) => break,
                        Err(TryRecvError::Empty) => encoder.flush().and_then(|()| {
                            let line = written.recv().unwrap_or_default();
                            encoder.write_all(line.as_bytes())
                        }),
                    };
                    if let Err(error) = result {
                        eprintln!("the recording stopped: {error}");
                        return;
                    }
                }
                if let Err(error) = encoder.finish() {
                    eprintln!("the recording's end is missing: {error}");
                }
            })?;
        Ok(Self {
            lines: Some(lines),
            thread: Some(thread),
            waiting: None,
        })
    }

    pub(crate) fn ask(&mut self, line: Line, lasting: bool) {
        if lasting {
            self.write(&line);
        } else {
            self.waiting = Some(line);
        }
    }

    /// A product call came of what was asked.
    pub(crate) fn asked_now(&mut self) {
        if let Some(line) = self.waiting.take() {
            self.write(&line);
        }
    }

    pub(crate) fn forget(&mut self) {
        self.waiting = None;
    }

    pub(crate) fn write(&mut self, line: &Line) {
        if let (Some(lines), Ok(mut text)) = (&self.lines, serde_json::to_string(line)) {
            text.push('\n');
            // A writer that failed has said so.
            let _ = lines.send(text);
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.lines = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Every whole line. A session that ended without warning has no end to its
/// file: what was flushed is read.
pub(crate) fn read(path: &Path) -> std::io::Result<Vec<Line>> {
    let mut lines = Vec::new();
    for text in BufReader::new(zstd::Decoder::new(File::open(path)?)?).lines() {
        let Ok(text) = text else { break };
        match serde_json::from_str(&text) {
            Ok(line) => lines.push(line),
            Err(_) => break,
        }
    }
    Ok(lines)
}
