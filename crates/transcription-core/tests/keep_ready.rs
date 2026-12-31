//! Runs itself as the one-recording speech program, without downloading a model.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(tokens) = args.iter().find_map(|arg| arg.strip_prefix("--tokens=")) {
        tests::speech_program(std::path::Path::new(tokens), &args);
        return;
    }
    let names = ["prepared", "fallback", "idle_and_release", "another_engine"];
    if args.iter().any(|arg| arg == "--list") {
        for name in names {
            println!("{name}: test");
        }
        return;
    }
    if args.iter().any(|arg| arg == "--ignored") {
        return;
    }
    let selected = |name: &str| {
        let filters: Vec<_> = args.iter().filter(|arg| !arg.starts_with('-')).collect();
        filters.is_empty() || filters.iter().any(|filter| name.contains(filter.as_str()))
    };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(120), async {
            if selected("prepared") {
                eprintln!("test prepared");
                tests::prepared().await;
            }
            if selected("fallback") {
                eprintln!("test fallback");
                tests::fallback().await;
            }
            if selected("idle_and_release") {
                eprintln!("test idle_and_release");
                tests::idle_and_release().await;
            }
            if selected("another_engine") {
                eprintln!("test another_engine");
                tests::another_engine().await;
            }
        })
        .await
        .expect("keep_ready tests exceeded their deadline");
    });
}

#[cfg(windows)]
mod tests {
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::path::Path;
    use std::time::Duration;

    use kw_transcription_core::local::{Inference, LocalTranscriber};
    use kw_transcription_core::sherpa::{ready::KeepReady, SherpaOffline, TransducerFiles};

    fn wav() -> Vec<u8> {
        let pcm: Vec<u8> = (0..=250).cycle().take(200_000).collect();
        kw_audio_core::wav::wrap_pcm(&pcm, 16_000, 1)
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Run {
        pid: u32,
        threads: u32,
        pipe: bool,
    }

    pub fn speech_program(tokens: &Path, args: &[String]) {
        let folder = tokens.parent().unwrap();
        let pid = std::process::id();
        // Windows releases this exclusive handle even when the child is killed.
        // The parent can open it only once the program has stopped holding it.
        let _alive = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(folder.join(format!("{pid}.alive")))
            .unwrap();
        let input = args.last().unwrap();
        let run = Run {
            pid,
            threads: args
                .iter()
                .find_map(|arg| arg.strip_prefix("--num-threads="))
                .unwrap_or("2")
                .parse()
                .unwrap(),
            pipe: input.starts_with(r"\\.\pipe\"),
        };
        writeln!(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(folder.join("starts"))
                .unwrap(),
            "{}",
            serde_json::to_string(&run).unwrap()
        )
        .unwrap();
        if folder.join("fail-start").exists() {
            std::process::exit(1);
        }

        // More than either output buffer, before reading: both must be drained.
        std::io::stdout().write_all(&vec![b' '; 150_000]).unwrap();
        std::io::stdout().flush().unwrap();
        std::io::stderr().write_all(&vec![b'x'; 150_000]).unwrap();
        std::fs::write(folder.join(format!("{pid}.waiting")), b"").unwrap();
        drop(File::open(input).unwrap());
        let mut reader = File::open(input).unwrap();
        let mut header = [0; 44];
        reader.read_exact(&mut header).unwrap();
        let length = u32::from_le_bytes(header.get(40..44).unwrap().try_into().unwrap());
        let mut data = vec![0; usize::try_from(length).unwrap()];
        reader.read_exact(&mut data).unwrap();
        if run.pipe && folder.join("fail-pipe").exists() {
            std::process::exit(1);
        }
        if folder.join("no-words").exists() {
            println!("{{\"text\":\"\"}}");
        } else {
            println!("{}", serde_json::json!({"text": answer(pid, &data)}));
        }
    }

    fn answer(pid: u32, data: &[u8]) -> String {
        let sum: u64 = data.iter().map(|byte| u64::from(*byte)).sum();
        format!("run {pid} bytes {} sum {sum}", data.len())
    }

    async fn until(mut condition: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(30), async {
            while !condition() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("condition did not become true before the deadline");
    }

    struct Fixture {
        dir: tempfile::TempDir,
        ready: KeepReady,
    }

    impl Fixture {
        fn new(idle: Duration) -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
                ready: KeepReady::new(idle),
            }
        }

        fn engine(&self, threads: u32) -> SherpaOffline {
            let file = |name| self.dir.path().join(name);
            SherpaOffline::new(
                std::env::current_exe().unwrap(),
                TransducerFiles {
                    encoder: file("encoder.onnx"),
                    decoder: file("decoder.onnx"),
                    joiner: file("joiner.onnx"),
                    tokens: file("tokens.txt"),
                },
                None,
                file("scratch"),
                Some(threads),
            )
        }

        fn runs(&self) -> Vec<Run> {
            std::fs::read_to_string(self.dir.path().join("starts"))
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect()
        }

        async fn waiting(&self, count: usize) -> Run {
            until(|| {
                self.runs().get(count - 1).is_some_and(|run| {
                    self.dir
                        .path()
                        .join(format!("{}.waiting", run.pid))
                        .exists()
                })
            })
            .await;
            self.runs().into_iter().nth(count - 1).unwrap()
        }

        async fn stopped(&self, run: &Run) {
            until(|| File::open(self.dir.path().join(format!("{}.alive", run.pid))).is_ok()).await;
        }

        async fn release(&self) {
            self.ready.release();
            for run in self.runs() {
                self.stopped(&run).await;
            }
        }

        async fn transcribe(&self, engine: SherpaOffline, run: &Run) {
            let result = engine
                .keep_ready(self.ready.clone())
                .transcribe(wav(), None, None)
                .await
                .unwrap();
            assert_eq!(
                result,
                Inference::Text(answer(run.pid, wav().get(44..).unwrap()))
            );
        }
    }

    pub async fn prepared() {
        let f = Fixture::new(Duration::from_secs(120));
        let engine = f.engine(1);
        f.ready.prepare(&engine);
        let first = f.waiting(1).await;
        f.ready.prepare(&engine);
        f.transcribe(engine.clone(), &first).await;
        let second = f.waiting(2).await;
        assert_ne!(first.pid, second.pid);
        assert!(f.runs().iter().all(|run| run.pipe));
        assert!(
            !f.dir.path().join("scratch").exists(),
            "ready runs must never stage audio"
        );

        // No words still replenishes; a subsequent error must not.
        std::fs::write(f.dir.path().join("no-words"), b"").unwrap();
        assert_eq!(
            engine
                .clone()
                .keep_ready(f.ready.clone())
                .transcribe(wav(), None, None)
                .await
                .unwrap(),
            Inference::Empty
        );
        f.waiting(3).await;
        std::fs::remove_file(f.dir.path().join("no-words")).unwrap();
        std::fs::write(f.dir.path().join("fail-start"), b"").unwrap();
        std::fs::write(f.dir.path().join("fail-pipe"), b"").unwrap();
        assert!(matches!(
            engine
                .keep_ready(f.ready.clone())
                .transcribe(wav(), None, None)
                .await
                .unwrap(),
            Inference::Rejected { .. }
        ));
        f.release().await;
        assert_eq!(
            f.runs().len(),
            4,
            "errors must not start another waiting program"
        );
    }

    pub async fn fallback() {
        let f = Fixture::new(Duration::from_secs(120));
        let engine = f.engine(1);
        f.ready.prepare(&engine);
        f.waiting(1).await;
        std::fs::write(f.dir.path().join("fail-pipe"), b"").unwrap();
        let result = engine
            .keep_ready(f.ready.clone())
            .transcribe(wav(), None, None)
            .await
            .unwrap();
        let fresh = f.runs().into_iter().nth(1).unwrap();
        assert!(!fresh.pipe);
        assert_eq!(
            result,
            Inference::Text(answer(fresh.pid, wav().get(44..).unwrap()))
        );
        f.waiting(3).await;
        assert_eq!(
            std::fs::read_dir(f.dir.path().join("scratch"))
                .unwrap()
                .count(),
            0
        );
        f.release().await;
    }

    pub async fn idle_and_release() {
        let f = Fixture::new(Duration::from_millis(100));
        let engine = f.engine(1);
        f.ready.prepare(&engine);
        tokio::time::sleep(Duration::from_secs(1)).await;
        let result = engine
            .keep_ready(f.ready.clone())
            .transcribe(wav(), None, None)
            .await
            .unwrap();
        let fresh = f.runs().into_iter().find(|run| !run.pipe).unwrap();
        assert_eq!(
            result,
            Inference::Text(answer(fresh.pid, wav().get(44..).unwrap()))
        );
        f.release().await;
    }

    pub async fn another_engine() {
        let f = Fixture::new(Duration::from_secs(120));
        f.ready.prepare(&f.engine(1));
        let first = f.waiting(1).await;
        let engine = f.engine(3);
        f.ready.prepare(&engine);
        let second = f.waiting(2).await;
        f.stopped(&first).await;
        assert_eq!(second.threads, 3);
        f.transcribe(engine, &second).await;
        f.waiting(3).await;
        assert!(!f.dir.path().join("scratch").exists());
        f.release().await;
    }
}
