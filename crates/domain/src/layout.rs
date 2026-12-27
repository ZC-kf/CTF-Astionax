//! 本机数据目录布局与数据位置指针（纯 std，不新增依赖）。
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const LOCATION_SCHEMA: &str = "ccb-location/1";
const LOCATION_FILE: &str = "location.json";
const SETTINGS: &str = "settings";

/// 解析后的目录布局。
///
/// `base_root` 是指针生效前由可执行文件位置（或 `CCB_DATA_ROOT`）推导出的根目录，
/// `data_root` 是实际使用的数据根目录，`install_root` 始终由 `base_root` 推导。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    base_root: PathBuf,
    data_root: PathBuf,
    install_root: PathBuf,
    redirected: bool,
}

fn derive_base(exe: &Path) -> PathBuf {
    let exe_dir = exe.parent().unwrap_or_else(|| Path::new(""));
    let exe_dir = if exe_dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        exe_dir
    };
    let is_app = exe_dir
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("app"));
    if is_app {
        exe_dir
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| exe_dir.to_path_buf())
    } else {
        exe_dir.to_path_buf()
    }
}

impl Layout {
    /// 依据可执行文件路径与环境变量 `CCB_DATA_ROOT` 解析布局，不落盘。
    pub fn resolve(exe: &Path) -> Layout {
        let env_root = std::env::var_os("CCB_DATA_ROOT").map(PathBuf::from);
        Layout::resolve_with(exe, env_root.as_deref())
    }

    /// 同 [`Layout::resolve`]，但数据根覆盖值由调用方提供（便于测试，不读取环境变量）。
    pub fn resolve_with(exe: &Path, override_root: Option<&Path>) -> Layout {
        let mut base = derive_base(exe);
        if let Some(root) = override_root
            && !root.as_os_str().is_empty()
            && root.is_absolute()
        {
            base = root.to_path_buf();
        }
        Layout::from_base(&base)
    }

    /// 从已确定的基目录解析布局（读取 `<base>/settings/location.json`）。
    pub fn from_base(base: &Path) -> Layout {
        let base_root = base.to_path_buf();
        let install_root = if base_root
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("02-Control"))
        {
            base_root
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| base_root.clone())
        } else {
            base_root.clone()
        };
        let (data_root, redirected) = match read_pointer(&base_root) {
            Some(target) => (target, true),
            None => (base_root.clone(), false),
        };
        Layout {
            base_root,
            data_root,
            install_root,
            redirected,
        }
    }

    pub fn install_root(&self) -> &Path {
        &self.install_root
    }

    pub fn base_root(&self) -> &Path {
        &self.base_root
    }

    pub fn data_root(&self) -> &Path {
        &self.data_root
    }

    pub fn redirected(&self) -> bool {
        self.redirected
    }

    pub fn settings_dir(&self) -> PathBuf {
        self.data_root.join(SETTINGS)
    }

    pub fn workspace_dir(&self) -> PathBuf {
        self.data_root.join("workspace")
    }

    pub fn default_workspace(&self) -> PathBuf {
        self.workspace_dir().join("default")
    }

    pub fn recordings_dir(&self) -> PathBuf {
        self.data_root.join("recordings")
    }

    pub fn exports_dir(&self) -> PathBuf {
        self.data_root.join("exports")
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.data_root.join("backups")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_root.join("logs")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.data_root.join("cache")
    }
}

fn pointer_path(base: &Path) -> PathBuf {
    base.join(SETTINGS).join(LOCATION_FILE)
}

/// 读取 `<base>/settings/location.json` 中的数据位置指针；不存在、损坏或非绝对路径返回 `None`。
pub fn read_pointer(base: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(pointer_path(base)).ok()?;
    let fields = parse_object(&text)?;
    let schema = fields
        .iter()
        .rev()
        .find(|(k, _)| k == "schema")
        .and_then(|(_, v)| v.as_deref());
    if schema != Some(LOCATION_SCHEMA) {
        return None;
    }
    let value = fields
        .iter()
        .rev()
        .find(|(k, _)| k == "data_root")
        .and_then(|(_, v)| v.as_deref())?;
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

/// 写入 `<base>/settings/location.json`。
pub fn write_pointer(base: &Path, target: &Path) -> io::Result<()> {
    if !target.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "数据位置必须为绝对路径",
        ));
    }
    let dir = base.join(SETTINGS);
    fs::create_dir_all(&dir)?;
    let text = format!(
        "{{\"schema\":\"{LOCATION_SCHEMA}\",\"data_root\":\"{}\"}}",
        json_escape(&target.to_string_lossy())
    );
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    let tmp = dir.join(format!(".location-{}-{stamp}.partial", std::process::id()));
    fs::write(&tmp, text.as_bytes())?;
    if let Err(e) = fs::rename(&tmp, dir.join(LOCATION_FILE)) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// 删除 `<base>/settings/location.json`（不存在视为成功）。
pub fn remove_pointer(base: &Path) -> io::Result<()> {
    match fs::remove_file(pointer_path(base)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

// 极简 JSON 顶层对象解析：domain 不依赖 serde_json，只需要读取两个字符串字段，
// 其余未知字段安全跳过。
fn parse_object(text: &str) -> Option<Vec<(String, Option<String>)>> {
    let mut p = Parser {
        b: text.as_bytes(),
        i: 0,
    };
    p.ws();
    p.eat(b'{')?;
    let mut out = Vec::new();
    p.ws();
    if p.eat(b'}').is_some() {
        return Some(out);
    }
    loop {
        p.ws();
        let key = p.string()?;
        p.ws();
        p.eat(b':')?;
        p.ws();
        let value = if p.peek() == Some(b'"') {
            Some(p.string()?)
        } else {
            p.skip_value()?;
            None
        };
        out.push((key, value));
        p.ws();
        if p.eat(b'}').is_some() {
            return Some(out);
        }
        p.ws();
        p.eat(b',')?;
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> Option<()> {
        self.ws();
        if self.b.get(self.i) == Some(&c) {
            self.i += 1;
            Some(())
        } else {
            None
        }
    }
    fn expect(&mut self, lit: &[u8]) -> Option<()> {
        if self.b.get(self.i..self.i + lit.len()) == Some(lit) {
            self.i += lit.len();
            Some(())
        } else {
            None
        }
    }
    fn hex4(&mut self) -> Option<u16> {
        let slice = self.b.get(self.i..self.i + 4)?;
        let s = std::str::from_utf8(slice).ok()?;
        let v = u16::from_str_radix(s, 16).ok()?;
        self.i += 4;
        Some(v)
    }
    fn string(&mut self) -> Option<String> {
        self.ws();
        if self.peek() != Some(b'"') {
            return None;
        }
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = *self.b.get(self.i)?;
            self.i += 1;
            match c {
                b'"' => {
                    return String::from_utf8(out).ok();
                }
                b'\\' => {
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    match e {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..=0xDBFF).contains(&hi) {
                                if self.b.get(self.i) != Some(&b'\\')
                                    || self.b.get(self.i + 1) != Some(&b'u')
                                {
                                    return None;
                                }
                                self.i += 2;
                                let lo = self.hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&lo) {
                                    return None;
                                }
                                0x10000 + (((hi as u32) - 0xD800) << 10) + ((lo as u32) - 0xDC00)
                            } else {
                                hi as u32
                            };
                            let ch = char::from_u32(code)?;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return None,
                    }
                }
                _ => out.push(c),
            }
        }
    }
    fn skip_value(&mut self) -> Option<()> {
        self.ws();
        match self.peek()? {
            b'"' => {
                self.string()?;
                Some(())
            }
            b'{' => {
                self.i += 1;
                self.ws();
                if self.eat(b'}').is_some() {
                    return Some(());
                }
                loop {
                    self.string()?;
                    self.eat(b':')?;
                    self.skip_value()?;
                    self.ws();
                    if self.eat(b'}').is_some() {
                        return Some(());
                    }
                    self.eat(b',')?;
                }
            }
            b'[' => {
                self.i += 1;
                self.ws();
                if self.eat(b']').is_some() {
                    return Some(());
                }
                loop {
                    self.skip_value()?;
                    self.ws();
                    if self.eat(b']').is_some() {
                        return Some(());
                    }
                    self.eat(b',')?;
                }
            }
            b't' => self.expect(b"true"),
            b'f' => self.expect(b"false"),
            b'n' => self.expect(b"null"),
            b'-' | b'0'..=b'9' => {
                while let Some(c) = self.peek() {
                    if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E') {
                        self.i += 1;
                    } else {
                        break;
                    }
                }
                Some(())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "ccb-layout-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            if self.0.parent() == Some(std::env::temp_dir().as_path())
                && self
                    .0
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("ccb-layout-")
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn resolves_app_dir_under_02_control() {
        let t = Temp::new();
        let control = t.path().join("02-Control");
        fs::create_dir_all(control.join("app")).unwrap();
        let exe = control.join("app").join("ccb-desktop.exe");
        let l = Layout::resolve_with(&exe, None);
        assert_eq!(l.base_root(), control.as_path());
        assert_eq!(l.data_root(), control.as_path());
        assert_eq!(l.install_root(), t.path());
        assert!(!l.redirected());
        assert_eq!(l.settings_dir(), control.join("settings"));
        assert_eq!(l.workspace_dir(), control.join("workspace"));
        assert_eq!(
            l.default_workspace(),
            control.join("workspace").join("default")
        );
        assert_eq!(l.recordings_dir(), control.join("recordings"));
        assert_eq!(l.exports_dir(), control.join("exports"));
        assert_eq!(l.backups_dir(), control.join("backups"));
        assert_eq!(l.logs_dir(), control.join("logs"));
        assert_eq!(l.cache_dir(), control.join("cache"));
    }

    #[test]
    fn resolves_portable_package_without_app_dir() {
        let t = Temp::new();
        let pkg = t.path().join("CCB-green");
        fs::create_dir_all(&pkg).unwrap();
        let exe = pkg.join("ccb-desktop.exe");
        let l = Layout::resolve_with(&exe, None);
        assert_eq!(l.base_root(), pkg.as_path());
        assert_eq!(l.data_root(), pkg.as_path());
        assert_eq!(l.install_root(), pkg.as_path());
        assert!(!l.redirected());
    }

    #[test]
    fn adopts_only_absolute_override() {
        let t = Temp::new();
        let pkg = t.path().join("CCB");
        fs::create_dir_all(pkg.join("app")).unwrap();
        let exe = pkg.join("app").join("ccb-desktop.exe");
        let data = t.path().join("数据 根");
        let l = Layout::resolve_with(&exe, Some(&data));
        assert_eq!(l.base_root(), data.as_path());
        assert_eq!(l.data_root(), data.as_path());
        assert_eq!(l.install_root(), data.as_path());
        assert!(!l.redirected());
        let rel = Path::new("relative-root");
        let l2 = Layout::resolve_with(&exe, Some(rel));
        assert_eq!(l2.base_root(), pkg.as_path());
        assert_eq!(l2.data_root(), pkg.as_path());
        let empty = Path::new("");
        let l3 = Layout::resolve_with(&exe, Some(empty));
        assert_eq!(l3.base_root(), pkg.as_path());
    }

    #[test]
    fn pointer_redirects_data_root_but_not_install_root() {
        let t = Temp::new();
        let base = t.path().join("02-Control");
        fs::create_dir_all(base.join("app")).unwrap();
        let exe = base.join("app").join("ccb-desktop.exe");
        let data = t.path().join("数据 目录");
        fs::create_dir_all(&data).unwrap();
        write_pointer(&base, &data).unwrap();
        assert_eq!(read_pointer(&base), Some(data.clone()));
        let l = Layout::resolve_with(&exe, None);
        assert_eq!(l.base_root(), base.as_path());
        assert_eq!(l.install_root(), t.path());
        assert_eq!(l.data_root(), data.as_path());
        assert!(l.redirected());
        assert_eq!(
            l.default_workspace(),
            data.join("workspace").join("default")
        );
        remove_pointer(&base).unwrap();
        assert_eq!(read_pointer(&base), None);
        let l2 = Layout::resolve_with(&exe, None);
        assert_eq!(l2.data_root(), base.as_path());
        assert!(!l2.redirected());
        // 重复删除不存在指针视为成功
        remove_pointer(&base).unwrap();
    }

    #[test]
    fn rejects_invalid_pointer_files() {
        let t = Temp::new();
        let base = t.path().join("base");
        fs::create_dir_all(base.join("settings")).unwrap();
        let p = base.join("settings").join("location.json");
        for bad in [
            "{\"schema\":\"other/1\",\"data_root\":\"C:\\\\data\"}",
            "{\"schema\":\"ccb-location/1\",\"data_root\":\"relative\"}",
            "{\"schema\":\"ccb-location/1\",\"data_root\":\"\"}",
            "{\"schema\":\"ccb-location/1\"}",
            "not json",
            "[]",
        ] {
            fs::write(&p, bad).unwrap();
            assert_eq!(read_pointer(&base), None, "应忽略无效指针: {bad}");
        }
        // 未知字段与空白、转义字符应能正确跳过与解码
        let target = t.path().join("a b");
        fs::write(
            &p,
            format!(
                "{{ \"note\": {{\"data_root\":\"wrong\"}}, \"schema\": \"ccb-location/1\", \"data_root\": \"{}\" }}",
                json_escape(&target.to_string_lossy())
            ),
        )
        .unwrap();
        assert_eq!(read_pointer(&base), Some(target));
    }

    #[test]
    fn write_pointer_rejects_relative_target() {
        let t = Temp::new();
        let base = t.path().join("base");
        assert!(write_pointer(&base, Path::new("relative")).is_err());
    }
}
