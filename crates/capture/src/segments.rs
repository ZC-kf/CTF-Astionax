use super::*;
use ccb_domain::Segment;
use std::collections::BTreeSet;
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Span {
    pub name: String,
    pub start: u64,
    pub end: u64,
}

pub(super) fn rows(dir: &Path, final_read: bool) -> Result<Vec<Span>> {
    rows_for(dir, "segment", final_read)
}
pub(super) fn rows_for(dir: &Path, prefix: &str, final_read: bool) -> Result<Vec<Span>> {
    let path = dir.join("segments.csv");
    if !path.try_exists()? && !final_read {
        return Ok(vec![]);
    }
    regular(&path, false)?;
    if fs::metadata(&path)?.len() > 1024 * 1024 {
        return Err("片段清单过大".into());
    }
    let text = fs::read_to_string(path)?;
    if final_read && !text.ends_with('\n') {
        return Err("片段清单未完整写入".into());
    }
    let mut v = vec![];
    for line in text.split_inclusive('\n').filter(|v| v.ends_with('\n')) {
        let fields: Vec<_> = line.trim_end().split(',').collect();
        if fields.len() != 3 || fields[0] != format!("{prefix}-{:06}.mkv", v.len()) {
            return Err("片段序号或文件名异常".into());
        }
        let parse = |s: &str| -> Result<u64> {
            let t: f64 = s.parse()?;
            if !t.is_finite() || !(0.0..=172800.0).contains(&t) {
                return Err("时间戳异常".into());
            }
            Ok((t * 1_000_000.).round() as u64)
        };
        let start = parse(fields[1])?;
        let end = parse(fields[2])?;
        if end <= start {
            return Err("片段时长无效".into());
        }
        v.push(Span {
            name: fields[0].to_string(),
            start,
            end,
        });
    }
    Ok(v)
}
pub(super) fn seal(dir: &Path, index: usize, span: &Span) -> Result<Segment> {
    let file = dir.join(&span.name);
    let (sha256, size) = hash(&file)?;
    if size == 0 {
        return Err("空片段".into());
    }
    let segment = Segment {
        index,
        file: span.name.clone(),
        start_us: span.start,
        end_us: span.end,
        size,
        sha256,
    };
    create(&dir.join(format!("seal-{index:06}.json")), &segment)?;
    Ok(segment)
}
fn note(list: &mut Vec<String>, message: impl Into<String>) {
    let message = message.into();
    if !list.iter().any(|v| v == &message) {
        list.push(message);
    }
}
fn audit_camera(dir: &Path, start: &Value, end: &Value) -> Result<Value> {
    let mut warnings = Vec::<String>::new();
    let camera_dir = dir.join("camera");
    let empty = |warnings: Vec<String>| json!({"segments":0,"verified":[],"missing_seals":[],"invalid_seals":[],"unsealed":[],"gaps":[],"bytes":0,"end_us":0,"finalized":false,"needs_review":true,"warnings":warnings});
    let present = match fs::symlink_metadata(&camera_dir) {
        Ok(_) => {
            regular(&camera_dir, true)?;
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    if !present {
        warnings.push("缺少摄像头录像目录".into());
        return Ok(empty(warnings));
    }
    let mut manifest_ok = false;
    let manifest = camera_dir.join("camera.json");
    if manifest.try_exists()? {
        regular(&manifest, false)?;
        match load::<Value>(&manifest) {
            Ok(meta) => {
                let camera = &start["camera"];
                if meta["name"] == camera["name"]
                    && meta["width"] == camera["width"]
                    && meta["height"] == camera["height"]
                    && meta["fps"] == camera["fps"]
                    && meta["input"] == camera["input"]
                    && meta["start_ms"] == start["start_ms"]
                    && meta["limit_seconds"] == start["limit_seconds"]
                    && meta["segment_seconds"] == start["segment_seconds"]
                    && meta["encoder_sha256"] == start["encoder_sha256"]
                {
                    manifest_ok = true;
                } else {
                    warnings.push("摄像头清单与开始记录不一致".into());
                }
            }
            Err(_) => warnings.push("摄像头清单无法读取或已损坏".into()),
        }
    } else {
        warnings.push("缺少摄像头清单 camera.json".into());
    }
    let csv = camera_dir.join("segments.csv");
    let (spans, partial) = if csv.try_exists()? {
        match rows_for(&camera_dir, "camera", true) {
            Ok(v) => (v, false),
            Err(_) => (rows_for(&camera_dir, "camera", false)?, true),
        }
    } else {
        warnings.push("缺少摄像头分段清单".into());
        (vec![], true)
    };
    if partial && csv.try_exists()? {
        warnings.push("摄像头分段清单未完整写入".into());
    }
    let frame_us = start["camera"]["fps"]
        .as_u64()
        .filter(|n| (1..=240).contains(n))
        .map(|fps| 1_000_000u64.div_ceil(fps))
        .unwrap_or(0);
    let mut verified = Vec::new();
    let mut missing_seals = Vec::new();
    let mut invalid_seals = Vec::new();
    let mut names = BTreeSet::new();
    let mut gaps = vec![];
    let mut unverified = false;
    let mut bytes = 0u64;
    let mut listed_end = 0u64;
    let mut previous = 0u64;
    for (i, row) in spans.iter().enumerate() {
        if row.start.abs_diff(listed_end) > frame_us {
            gaps.push(json!({"previous_end_us":listed_end,"next_start_us":row.start}));
        }
        listed_end = row.end;
        let media = camera_dir.join(&row.name);
        let absent =
            matches!(fs::symlink_metadata(&media),Err(e) if e.kind()==std::io::ErrorKind::NotFound);
        if !absent {
            regular(&media, false)?;
        }
        let seal = camera_dir.join(format!("seal-{i:06}.json"));
        if !seal.try_exists()? {
            missing_seals.push(row.name.clone());
            unverified = true;
            note(
                &mut warnings,
                if absent {
                    format!("摄像头片段缺失：{}", row.name)
                } else {
                    format!("摄像头缺少封存记录：{}", row.name)
                },
            );
            continue;
        }
        let seg: Segment = match load(&seal) {
            Ok(value) => value,
            Err(e) if e.is::<serde_json::Error>() => {
                invalid_seals.push(format!("seal-{i:06}.json"));
                unverified = true;
                note(
                    &mut warnings,
                    format!("摄像头封存记录损坏：seal-{i:06}.json"),
                );
                continue;
            }
            Err(e) => return Err(e),
        };
        if seg.index != i
            || seg.file != row.name
            || seg.start_us != row.start
            || seg.end_us != row.end
            || seg.size == 0
            || (!absent && hash(&media)? != (seg.sha256, seg.size))
        {
            return Err(format!("摄像头片段 {i} 与封存不符").into());
        }
        if absent {
            unverified = true;
            note(&mut warnings, format!("摄像头片段缺失：{}", row.name));
            continue;
        }
        bytes = bytes.checked_add(seg.size).ok_or("大小溢出")?;
        verified
            .push(json!({"file":row.name,"start_us":row.start,"end_us":row.end,"bytes":seg.size}));
        names.insert(&row.name);
        previous = previous.max(row.end);
    }
    let mut unsealed = vec![];
    let mut extra_seals = vec![];
    for file in fs::read_dir(&camera_dir)? {
        let name = file?.file_name().to_string_lossy().to_string();
        if name.starts_with("seal-")
            && name.ends_with(".json")
            && !name[5..name.len() - 5]
                .parse::<usize>()
                .is_ok_and(|i| i < spans.len() && name == format!("seal-{i:06}.json"))
        {
            extra_seals.push(name.clone());
        }
        if name.to_ascii_lowercase().ends_with(".mkv") && !names.contains(&name) {
            unsealed.push(name);
        }
    }
    if !extra_seals.is_empty() {
        warnings.push("摄像头存在清单外封存记录".into());
    }
    if !unsealed.is_empty() {
        warnings.push("摄像头存在未核验原片".into());
    }
    if !gaps.is_empty() {
        warnings.push("摄像头片段时间存在缺口或重叠".into());
    }
    let camera_end = &end["camera"];
    let mut end_ok = false;
    let mut end_state_ok = false;
    let mut end_encoder_ok = false;
    let mut end_sealed_ok = false;
    let mut end_frames_ok = false;
    if end.is_object() && camera_end.is_object() {
        if let (Some(recorded), Some(frames), Some(media)) = (
            serde_json::from_value::<Vec<String>>(camera_end["warnings"].clone()).ok(),
            camera_end["frames"].as_u64(),
            camera_end["media_us"].as_u64(),
        ) {
            if camera_end["state"].is_string()
                && camera_end["encoder_ok"].is_boolean()
                && camera_end["sealed"].is_u64()
            {
                end_ok = true;
                end_state_ok = camera_end["state"] == "stopped";
                end_encoder_ok = camera_end["encoder_ok"] == true;
                end_sealed_ok = camera_end["sealed"].as_u64() == Some(spans.len() as u64);
                end_frames_ok = frames > 0;
                if !end_state_ok {
                    warnings.push(if camera_end["state"] == "failed" {
                        "摄像头录制失败，原片需人工复核".into()
                    } else {
                        "摄像头录制未正常结束".into()
                    });
                }
                if !end_encoder_ok {
                    warnings.push("摄像头编码器未正常结束".into());
                }
                if !end_sealed_ok {
                    warnings.push("摄像头封存数量与分段清单不符".into());
                }
                if !end_frames_ok {
                    warnings.push("摄像头未记录到画面".into());
                }
                for warning in recorded {
                    if !warning.is_empty() {
                        note(&mut warnings, warning);
                    }
                }
                if media.abs_diff(previous) > 133_334 {
                    warnings.push("摄像头编码时长与最后核验位置不一致".into());
                }
                if start["limit_seconds"]
                    .as_u64()
                    .is_none_or(|n| media > n.saturating_mul(1_000_000).saturating_add(133_334))
                {
                    warnings.push("无法确认摄像头录像时长在登记范围内".into());
                }
            } else {
                warnings.push("摄像头结束记录字段不完整，需复核".into());
            }
        } else {
            warnings.push("摄像头结束记录字段不完整，需复核".into());
        }
    } else {
        warnings.push("缺少摄像头结束记录".into());
    }
    let finalized = manifest_ok
        && !partial
        && !verified.is_empty()
        && missing_seals.is_empty()
        && invalid_seals.is_empty()
        && extra_seals.is_empty()
        && !unverified
        && end_ok
        && end_state_ok
        && end_encoder_ok
        && end_sealed_ok
        && end_frames_ok;
    let needs_review =
        !finalized || !gaps.is_empty() || !unsealed.is_empty() || !warnings.is_empty();
    Ok(
        json!({"segments":verified.len(),"verified":verified,"missing_seals":missing_seals,"invalid_seals":invalid_seals,"unsealed":unsealed,"gaps":gaps,"bytes":bytes,"end_us":previous,"finalized":finalized,"needs_review":needs_review,"warnings":warnings}),
    )
}
pub fn audit(dir: &Path) -> Result<Value> {
    if !dir.is_absolute()
        || !matches!(dir.components().next(),
        Some(std::path::Component::Prefix(p)) if matches!(p.kind(),
            std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err("请提供本机录像会话的完整路径".into());
    }
    regular(dir, true)?;
    let canonical = dir.canonicalize()?;
    if !matches!(canonical.components().next(),Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::VerbatimDisk(_)))
    {
        return Err("请使用本机磁盘上的录像会话".into());
    }
    let dir = canonical.as_path();
    let start: Value = load(&dir.join("start.json"))?;
    if !matches!(start["format"].as_u64(), Some(1) | Some(2)) || !start["start_ms"].is_u64() {
        return Err("无法识别录像会话".into());
    }
    let dual = start["format"] == 2;
    if dual {
        let camera = &start["camera"];
        if start["view"] != "screen+camera"
            || !(camera["name"].as_str().is_some_and(|v| !v.is_empty())
                && camera["width"].as_u64().is_some_and(|v| v >= 2)
                && camera["height"].as_u64().is_some_and(|v| v >= 2)
                && camera["fps"]
                    .as_u64()
                    .is_some_and(|v| (1..=240).contains(&v))
                && camera["input"] == "dshow")
        {
            return Err("无法识别录像会话".into());
        }
    }
    let (spans, partial) = match rows(dir, true) {
        Ok(v) => (v, false),
        Err(_) => (rows(dir, false)?, true),
    };
    let mut verified = Vec::new();
    let mut missing_seals = Vec::new();
    let mut invalid_seals = Vec::new();
    let mut names = BTreeSet::new();
    let mut gaps = vec![];
    let mut unverified_ranges = vec![];
    let frame_us = start["fps"]
        .as_u64()
        .filter(|n| (1..=240).contains(n))
        .map(|fps| 1_000_000u64.div_ceil(fps))
        .unwrap_or(0);
    let mut listed_end = 0u64;
    let mut previous = 0u64;
    let mut continuous = 0u64;
    let mut bytes = 0u64;
    for (i, row) in spans.iter().enumerate() {
        // A listed but unverified interval is distinct from a timestamp jump.
        if row.start.abs_diff(listed_end) > frame_us {
            gaps.push(json!({"previous_end_us":listed_end,"next_start_us":row.start}));
        }
        listed_end = row.end;
        let uncertain = |reason: &str| json!({"file":row.name,"start_us":row.start,"end_us":row.end,"reason":reason});
        let media = dir.join(&row.name);
        let absent =
            matches!(fs::symlink_metadata(&media),Err(e) if e.kind()==std::io::ErrorKind::NotFound);
        if !absent {
            regular(&media, false)?;
        }
        let seal = dir.join(format!("seal-{i:06}.json"));
        if !seal.try_exists()? {
            missing_seals.push(row.name.clone());
            unverified_ranges.push(uncertain(if absent {
                "missing_media"
            } else {
                "missing_seal"
            }));
            continue;
        }
        // Interrupted metadata writes are recoverable for inspection only.
        // Keep filesystem failures and media digest mismatches as hard errors.
        let seg: Segment = match load(&seal) {
            Ok(value) => value,
            Err(e) if e.is::<serde_json::Error>() => {
                invalid_seals.push(format!("seal-{i:06}.json"));
                unverified_ranges.push(uncertain(if absent {
                    "missing_media"
                } else {
                    "invalid_seal"
                }));
                continue;
            }
            Err(e) => return Err(e),
        };
        if seg.index != i
            || seg.file != row.name
            || seg.start_us != row.start
            || seg.end_us != row.end
            || seg.size == 0
            || (!absent && hash(&media)? != (seg.sha256, seg.size))
        {
            return Err(format!("片段 {i} 与封存不符").into());
        }
        if absent {
            unverified_ranges.push(uncertain("missing_media"));
            continue;
        }
        // Once a seal is absent or the timeline jumps, later good segments
        // still count as verified but cannot extend the continuous prefix.
        if gaps.is_empty() && verified.len() == i {
            continuous = row.end;
        }
        bytes = bytes.checked_add(seg.size).ok_or("大小溢出")?;
        verified
            .push(json!({"file":row.name,"start_us":row.start,"end_us":row.end,"bytes":seg.size}));
        names.insert(&row.name);
        previous = previous.max(row.end);
    }
    let mut unsealed = vec![];
    let mut extra_seals = vec![];
    for file in fs::read_dir(dir)? {
        let name = file?.file_name().to_string_lossy().to_string();
        if name.starts_with("seal-")
            && name.ends_with(".json")
            && !name[5..name.len() - 5]
                .parse::<usize>()
                .is_ok_and(|i| i < spans.len() && name == format!("seal-{i:06}.json"))
        {
            extra_seals.push(name.clone());
        }
        if name.to_ascii_lowercase().ends_with(".mkv") && !names.contains(&name) {
            unsealed.push(name)
        }
    }
    let end = dir.join("end.json");
    let mut warnings = Vec::<String>::new();
    let result = if end.try_exists()? {
        match load::<Value>(&end) {
            Ok(data) => data,
            Err(_) => {
                warnings.push("结束记录无法读取，保留已核验的片段，请检查原目录".into());
                Value::Null
            }
        }
    } else {
        Value::Null
    };
    let mut valid_end = false;
    if !result.is_null() {
        if let (Some(end_ms), Some(elapsed), Some(media), Some(frames), Ok(recorded)) = (
            result["end_ms"].as_u64(),
            result["elapsed_ms"].as_u64(),
            result["media_us"].as_u64(),
            result["frames"].as_u64(),
            serde_json::from_value::<Vec<String>>(result["warnings"].clone()),
        ) {
            valid_end = true;
            warnings.extend(recorded);
            if end_ms
                .checked_sub(start["start_ms"].as_u64().ok_or("录像时间字段异常")?)
                .is_none_or(|wall| wall.abs_diff(elapsed) > 5000)
            {
                warnings.push("开始与结束时间不一致，请核对本机时钟".into());
            }
            if media.abs_diff(previous) > 133_334 {
                warnings.push("编码时长与最后核验位置不一致".into());
            }
            if elapsed.abs_diff(media / 1000) > 1500 {
                warnings.push("运行时间与视频时长不符，请核对首尾画面".into());
            }
            if let Some(fps) = start["fps"].as_u64().filter(|n| (1..=240).contains(n)) {
                let target = u128::from(media) * u128::from(fps) / 1_000_000;
                if target.abs_diff(u128::from(frames)) > 2 {
                    warnings.push("记录帧数与视频时长不符，请核对画面连续性".into());
                }
            } else {
                warnings.push("录像帧率未知".into());
            }
            if start["limit_seconds"]
                .as_u64()
                .is_none_or(|n| media > n.saturating_mul(1_000_000).saturating_add(133_334))
            {
                warnings.push("无法确认视频时长在登记的录制范围内".into());
            }
        } else {
            warnings.push("结束记录字段不完整，需复核".into());
        }
    }
    let progress = progress::inspect(dir, &start, valid_end.then_some(&result), &mut warnings)?;
    let observed = progress.as_ref().and_then(|p| p.furthest_media_us).max(
        result["media_us"]
            .as_u64()
            .filter(|n| valid_end && *n <= 172_800_000_000),
    );
    let last_listed = spans.iter().map(|s| s.end).max().unwrap_or(0);
    let tail = observed
        .filter(|end| *end > last_listed + frame_us)
        .map(|end| json!({"start_us":last_listed,"observed_us":end}));
    let normal = valid_end
        && unverified_ranges.is_empty()
        && !partial
        && !verified.is_empty()
        && missing_seals.is_empty()
        && invalid_seals.is_empty()
        && extra_seals.is_empty()
        && result["encoder_ok"] == true
        && result["sealed"] == spans.len()
        && result["frames"].as_u64().is_some_and(|f| f > 0);
    let mut camera_report = Value::Null;
    let mut camera_finalized = true;
    let mut camera_needs_review = false;
    if dual {
        let report = audit_camera(dir, &start, &result)?;
        if let Some(list) = report["warnings"].as_array() {
            for warning in list.iter().filter_map(Value::as_str) {
                if !warnings.iter().any(|v| v == warning) {
                    warnings.push(warning.to_string());
                }
            }
        }
        camera_finalized = report["finalized"] == true;
        camera_needs_review = report["needs_review"] == true;
        camera_report = report;
    }
    let finalized = normal && camera_finalized;
    let needs_review = !normal
        || tail.is_some()
        || !unsealed.is_empty()
        || !gaps.is_empty()
        || !warnings.is_empty()
        || !finalized
        || camera_needs_review;
    let mut output = json!({"segments":verified.len(),"verified":verified,"partial":partial,"missing_seals":missing_seals,
        "progress":progress,"unverified_ranges":unverified_ranges,"tail":tail,
        "extra_seals":extra_seals,"invalid_seals":invalid_seals,"warnings":warnings,"started_ms":start["start_ms"],"bytes":bytes,"end_us":previous,"continuous_us":continuous,"gaps":gaps,"unsealed":unsealed,
        "finalized":finalized,"needs_review":needs_review,"end":result,
        "view":if dual {"screen+camera"} else {"screen"},
        "parts":if dual {json!(["screen","camera"])} else {json!(["screen"])}});
    if dual {
        output["camera"] = camera_report;
    }
    Ok(output)
}
