use super::*;
use windows_sys::Win32::{
    Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

const CHILD_ROOT: &str = "CCB_TEST_CUT_CAPTURE";

pub(super) fn enabled(dir: &Path) -> bool {
    std::env::var_os(CHILD_ROOT).is_some_and(|p| dir.parent() == Some(Path::new(&p)))
}

// Only the isolated test process pauses between two writes. The real recorder
// never sees a test environment variable or a test input.
pub(super) fn before_write(path: &Path, file: &mut File, bytes: &[u8]) -> Result<()> {
    if path.file_name().is_some_and(|n| n == "seal-000001.json")
        && let Some(dir) = path.parent().filter(|p| enabled(p))
    {
        file.write_all(&bytes[..bytes.len() / 2])?;
        file.sync_all()?;
        File::create_new(dir.join("cut.ready"))?;
        thread::sleep(Duration::from_secs(15));
        return Err("test interruption missed".into());
    }
    Ok(())
}

fn config(root: PathBuf) -> Result<Config> {
    let ffmpeg = PathBuf::from(std::env::var_os("CCB_FFMPEG").ok_or("CCB_FFMPEG")?);
    let config = Config {
        executable_sha256: hash(&ffmpeg)?.0,
        ffmpeg,
        destination: root,
        seconds: 15,
        monitor: Monitor {
            x: 0,
            y: 0,
            width: 320,
            height: 240,
            name: "lavfi".into(),
        },
        camera: None,
    };
    Ok(config)
}
fn worker(root: PathBuf) -> Result<()> {
    record_inner(
        config(root)?,
        Arc::new(AtomicBool::new(false)),
        |_| None,
        Input::Pattern,
        2,
    )?;
    Err("test process should have been interrupted".into())
}

fn snapshot(dir: &Path) -> Result<std::collections::BTreeMap<PathBuf, (String, u64)>> {
    fs::read_dir(dir)?
        .map(|e| {
            let path = e?.path();
            let digest = hash(&path)?;
            Ok((path, digest))
        })
        .collect()
}

#[test]
#[ignore = "needs CCB_FFMPEG pointing to a trusted local executable"]
fn ffmpeg_recorder_interrupted_during_seal() -> Result<()> {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        return worker(root.into());
    }
    let root = std::env::temp_dir().join(format!("ccb-cut-{}-{}", std::process::id(), now()));
    fs::create_dir(&root)?;
    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "interruption::ffmpeg_recorder_interrupted_during_seal",
            "--ignored",
            "--nocapture",
        ])
        .env(CHILD_ROOT, root.canonicalize()?)
        .creation_flags(0x08000000)
        .spawn()?;
    let begin = Instant::now();
    let dir = loop {
        if let Some(code) = child.try_wait()? {
            return Err(format!("worker quit: {code}").into());
        }
        if let Some(d) = fs::read_dir(&root)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.join("cut.ready").exists())
        {
            break d;
        }
        if begin.elapsed() > Duration::from_secs(12) {
            child.kill()?;
            child.wait()?;
            return Err("seal checkpoint timeout".into());
        }
        thread::sleep(Duration::from_millis(20));
    };
    let pid: u32 = load(&dir.join("test-encoder.json"))?;
    // Synchronize only. The parent terminates only its own worker through Child.
    let encoder = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(!encoder.is_null());
    let before = unsafe { WaitForSingleObject(encoder, 0) };
    child.kill()?;
    let status = child.wait()?;
    let after = unsafe { WaitForSingleObject(encoder, 5000) };
    unsafe { CloseHandle(encoder) };
    assert!(!status.success());
    assert_eq!(before, WAIT_TIMEOUT);
    assert_eq!(after, WAIT_OBJECT_0);
    assert!(!dir.join("end.json").exists());
    let original = snapshot(&dir)?;
    let result = audit(&dir);
    let first = reference(&dir, 0, 1_000_000);
    let across = reference(&dir, 1_000_000, 3_000_000);
    assert_eq!(original, snapshot(&dir)?);
    assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
    fs::remove_dir_all(root)?;
    let report = result?;
    println!("{report}");
    assert_eq!(report["segments"], 1);
    assert_eq!(report["end_us"], 2_000_000);
    assert_eq!(report["finalized"], false);
    assert_eq!(report["needs_review"], true);
    assert_eq!(report["invalid_seals"], json!(["seal-000001.json"]));
    assert!(
        report["unsealed"]
            .as_array()
            .unwrap()
            .contains(&json!("segment-000001.mkv"))
    );
    assert_eq!(first?.parts.len(), 1);
    assert!(across.is_err());
    Ok(())
}

#[test]
#[ignore = "needs CCB_FFMPEG pointing to a trusted local executable"]
fn ffmpeg_reporting_failure_persists_review() -> Result<()> {
    let root = std::env::temp_dir().join(format!("ccb-health-{}-{}", std::process::id(), now()));
    fs::create_dir(&root)?;
    let mut failed = false;
    let reason = "录制状态写入失败，已请求停止并封段。";
    let result = record_inner(
        config(root.clone())?,
        Arc::new(AtomicBool::new(false)),
        |s| {
            if s.state == "recording" && s.sealed > 0 && !failed {
                failed = true;
                Some(reason)
            } else {
                None
            }
        },
        Input::Pattern,
        1,
    )?;
    assert!(failed);
    assert_eq!(result.state, "review");
    let report = audit(&result.directory)?;
    assert_eq!(report["needs_review"], true);
    assert_eq!(report["end"]["warnings"], json!([reason]));
    assert_eq!(report["finalized"], true);
    assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
    fs::remove_dir_all(root)?;
    Ok(())
}
