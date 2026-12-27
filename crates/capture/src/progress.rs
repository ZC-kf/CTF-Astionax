//! Process statistics are observations, never proof of a sealed interval.
use super::*;

#[derive(serde::Deserialize)]
struct Sample {
    elapsed_ms: u64,
    utc_ms: u64,
    frames: u64,
    media_us: u64,
    reported_drop: u64,
    #[serde(default)]
    reported_dup: Option<u64>,
}

#[derive(Default, Serialize)]
pub(super) struct Summary {
    samples: u64,
    damaged: bool,
    end_mismatch: bool,
    max_drop: u64,
    max_dup: Option<u64>,
    regressions: u64,
    last_media_us: Option<u64>,
    pub(super) furthest_media_us: Option<u64>,
    last_elapsed_ms: Option<u64>,
    last_frames: Option<u64>,
}

fn parse(input: impl BufRead, modern: bool) -> Result<Summary> {
    let mut input = input.take(32 * 1024 * 1024 + 1);
    let mut result = Summary::default();
    let mut previous: Option<Sample> = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = input.by_ref().take(4097).read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if n > 4096
            || line.last() != Some(&b'\n')
            || result.samples >= 100_000
            || input.limit() == 0
        {
            result.damaged = true;
            break;
        }
        let Ok(row) = serde_json::from_slice::<Sample>(&line) else {
            result.damaged = true;
            break;
        };
        if row.media_us > 172_800_000_000
            || row.elapsed_ms > 172_800_000
            || (modern && row.reported_dup.is_none())
        {
            result.damaged = true;
            break;
        }
        if previous.as_ref().is_some_and(|p| {
            row.elapsed_ms < p.elapsed_ms
                || row.utc_ms < p.utc_ms
                || row.frames < p.frames
                || row.media_us < p.media_us
        }) {
            result.regressions += 1;
        }
        result.samples += 1;
        result.max_drop = result.max_drop.max(row.reported_drop);
        result.max_dup = result.max_dup.max(row.reported_dup);
        result.last_media_us = Some(row.media_us);
        result.furthest_media_us = result.furthest_media_us.max(result.last_media_us);
        result.last_elapsed_ms = Some(row.elapsed_ms);
        result.last_frames = Some(row.frames);
        previous = Some(row);
    }
    result.damaged |= result.samples == 0;
    Ok(result)
}

pub(super) fn inspect(
    dir: &Path,
    start: &Value,
    end: Option<&Value>,
    warnings: &mut Vec<String>,
) -> Result<Option<Summary>> {
    let file = dir.join("progress.jsonl");
    let modern = start.get("progress_format").is_some();
    if modern && start["progress_format"] != 1 {
        warnings.push("录像过程统计版本未知".into());
        return Ok(None);
    }
    match fs::symlink_metadata(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if modern {
                warnings.push("缺少录像过程统计".into());
            }
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
        Ok(_) => regular(&file, false)?,
    }
    let f = File::open(&file)?;
    let before = f.metadata()?;
    let mut summary = parse(BufReader::new(&f), modern)?;
    if let Some(end) = end {
        summary.end_mismatch = summary.last_frames != end["frames"].as_u64()
            || summary.last_elapsed_ms != end["elapsed_ms"].as_u64()
            || summary.last_media_us != end["media_us"].as_u64()
            || (modern && end["progress_samples"].as_u64() != Some(summary.samples));
        if summary.end_mismatch {
            warnings.push("过程统计与结束记录不一致，请核对条数、帧数和时间".into());
        }
    }
    let after = f.metadata()?;
    if before.len() != after.len() || before.modified()? != after.modified()? {
        warnings.push("读取期间过程统计有变化，请在录制结束后重新核验".into());
    }
    if summary.damaged {
        warnings.push("过程统计缺损或超限，仅使用此前完整记录".into());
    }
    if summary.regressions > 0 {
        warnings.push("过程统计存在时间或帧数回退".into());
    }
    if summary.max_drop > 0 {
        warnings.push("过程统计显示编码器报告丢帧".into());
    }
    if summary.max_dup.is_some_and(|n| n > 0) {
        warnings.push("过程统计显示编码器报告重复帧".into());
    }
    Ok(Some(summary))
}
