use super::*;
use ccb_domain::{Segment, VideoReference};

/// Read only the sealed segments touched by a half-open media range.
pub fn reference(dir: &Path, from_us: u64, to_us: u64) -> Result<VideoReference> {
    if from_us >= to_us || to_us > 172_800_000_000 {
        return Err("录像结束位置须晚于开始位置，且在原片范围内".into());
    }
    regular(dir, true)?;
    let dir = dir.canonicalize()?;
    if !matches!(dir.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::VerbatimDisk(_)))
    {
        return Err("请选择本机磁盘上的录像会话".into());
    }
    let session = dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("录像目录名称无效")?
        .to_owned();
    let start = dir.join("start.json");
    let meta: Value = load(&start)?;
    if !matches!(meta["format"].as_u64(), Some(1) | Some(2)) || !meta["start_ms"].is_u64() {
        return Err("无法识别录像会话".into());
    }
    let mut index = VideoReference {
        session,
        start_sha256: hash(&start)?.0,
        from_us,
        to_us,
        parts: vec![],
    };
    for (i, span) in segments::rows(&dir, false)?.iter().enumerate() {
        if span.end <= from_us || span.start >= to_us {
            continue;
        }
        if index.parts.len() >= 32 {
            return Err("请缩短本次关联的时间范围".into());
        }
        let path = dir.join(format!("seal-{i:06}.json"));
        if !path.try_exists()? {
            return Err(format!("{} 尚未封存，暂不能关联", span.name).into());
        }
        let part: Segment = load(&path)?;
        if part.index != i
            || part.file != span.name
            || part.start_us != span.start
            || part.end_us != span.end
        {
            return Err(format!("片段 {i} 与录像清单不符").into());
        }
        index.parts.push(part);
    }
    if !index.valid() {
        return Err("所选区间未完整封存、存在缺口或重叠，或录像会话目录已改名".into());
    }
    for part in &index.parts {
        let (sha, size) = hash(&dir.join(&part.file))?;
        if sha != part.sha256 || size != part.size {
            return Err(format!("{} 与封存摘要不符", part.file).into());
        }
    }
    if hash(&start)?.0 != index.start_sha256 {
        return Err("读取期间录像会话发生变化".into());
    }
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn video_reference_crosses_a_sealed_hour_without_copying_media() -> Result<()> {
        let root =
            std::env::temp_dir().join(format!("ccb-video-ref-{}-{}", std::process::id(), now()));
        let dir = root.join("CCB-recording-1700000000000-a01");
        fs::create_dir(&root)?;
        fs::create_dir(&dir)?;
        create(
            &dir.join("start.json"),
            &json!({"format":1,"start_ms":1700000000000u64}),
        )?;
        fs::write(
            dir.join("segments.csv"),
            "segment-000000.mkv,0,3600\nsegment-000001.mkv,3600,3610\n",
        )?;
        let spans = segments::rows(&dir, true)?;
        for (i, item) in spans.iter().enumerate() {
            fs::write(dir.join(&item.name), format!("test piece {i}"))?;
            segments::seal(&dir, i, item)?;
        }
        let range = || reference(&dir, 3_599_200_000, 3_601_000_000);
        let v = range()?;
        assert_eq!(v.parts.len(), 2);
        assert!(v.valid());
        assert!(v.label().contains("00:59:59.200"));
        assert!(v.label().contains("00:00:01.000"));
        assert_eq!(reference(&dir, 0, 3_600_000_000)?.parts.len(), 1);
        assert_eq!(
            reference(&dir, 3_600_000_000, 3_600_000_001)?.parts[0].index,
            1
        );
        assert!(reference(&dir, 0, 3_610_000_001).is_err());
        assert!(reference(&dir, 100, 100).is_err());
        assert!(!serde_json::to_string(&v)?.contains("ccb-video-ref"));
        fs::write(dir.join(&spans[1].name), "changed")?;
        assert!(range().is_err());
        assert!(reference(&dir, 0, 3_600_000_000).is_ok());
        fs::remove_file(dir.join("seal-000000.json"))?;
        assert!(reference(&dir, 0, 1000).is_err());
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(root)?;
        Ok(())
    }
    #[test]
    fn video_reference_accepts_dual_format_and_uses_screen_segments() -> Result<()> {
        let root =
            std::env::temp_dir().join(format!("ccb-video-ref2-{}-{}", std::process::id(), now()));
        let dir = root.join("CCB-recording-1700000000000-b02");
        fs::create_dir(&root)?;
        fs::create_dir(&dir)?;
        create(
            &dir.join("start.json"),
            &json!({
                "format":2,"view":"screen+camera",
                "camera":{"name":"Camera","width":640,"height":480,"fps":15,"input":"dshow"},
                "start_ms":1700000000000u64
            }),
        )?;
        fs::write(dir.join("segments.csv"), "segment-000000.mkv,0,2\n")?;
        let spans = segments::rows(&dir, true)?;
        fs::write(dir.join(&spans[0].name), b"screen piece")?;
        segments::seal(&dir, 0, &spans[0])?;
        let camera_dir = dir.join("camera");
        fs::create_dir(&camera_dir)?;
        fs::write(camera_dir.join("camera-000000.mkv"), b"camera piece")?;
        let v = reference(&dir, 0, 2_000_000)?;
        assert_eq!(v.parts.len(), 1);
        assert_eq!(v.parts[0].file, "segment-000000.mkv");
        assert!(v.valid());
        fs::write(camera_dir.join("camera-000000.mkv"), b"changed camera")?;
        assert!(reference(&dir, 0, 2_000_000).is_ok());
        fs::remove_file(dir.join("start.json"))?;
        create(
            &dir.join("start.json"),
            &json!({"format":3,"start_ms":1700000000000u64}),
        )?;
        assert!(reference(&dir, 0, 2_000_000).is_err());
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
