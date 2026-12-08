//! 게임 위키(wiki-game) 도구.
use regex::Regex;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

type R<T> = Result<T, Box<dyn std::error::Error>>;

const ACTIVE: bool = true;
const DOC: &str = include_str!("doc.txt");

const REVIEW_EVERY: usize = 30;
const TYPES: [&str; 9] = ["decision", "design", "genre", "hub", "lesson", "meta", "project", "source", "tech"];
const STATUSES: [&str; 5] = ["active", "done", "draft", "refuted", "superseded"];
const PAGE_DIRS: [&str; 8] = ["decisions", "design", "genres", "hubs", "lessons", "projects", "sources", "tech"];
const SKIP_DIRS: [&str; 21] = [
    ".git", ".claude", "node_modules", "Library", "Temp", "Logs", "obj", "Build", "Builds", "build", "dist", "target",
    ".godot", ".import", "__pycache__", ".venv", "venv", ".next", ".cache", ".idea", ".vscode",
];
const SKIP_FILES: [&str; 2] = [".DS_Store", "Thumbs.db"];

fn is_dead(s: &str) -> bool {
    s == "superseded" || s == "refuted"
}
fn skip_dir(n: &str) -> bool {
    SKIP_DIRS.contains(&n)
}
fn type_dir(t: &str) -> &'static str {
    match t {
        "hub" | "meta" => "hubs",
        "genre" => "genres",
        "project" => "projects",
        "design" => "design",
        "tech" => "tech",
        "decision" => "decisions",
        "lesson" => "lessons",
        _ => "sources",
    }
}

macro_rules! lazy_re {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static RE: OnceLock<Regex> = OnceLock::new();
            RE.get_or_init(|| Regex::new($pat).unwrap())
        }
    };
}
lazy_re!(link_re, r"\[\[([^\]|#]+)(?:#[^\]|]*)?(?:\|[^\]]*)?\]\]");
lazy_re!(comment_re, r"(?s)<!--.*?(?:-->|\z)");
lazy_re!(inline_re, r"`[^`\n]*`");
// 바이너리(wiki-game) 직접 실행을 알아본다.
// log/ack 는 `W=…; $W log` 처럼 변수로 부른 것도 인정한다(성공 출력 확인은 따로 한다). runcmd 에는 넣지 않는다
lazy_re!(
    logcmd_re,
    r#"(?:^|[;&|\n])\s*(?:\w+=\S+\s+)*(?:['"]?(?:\S*/)?wiki-game['"]?|['"]?\$\{?\w+\}?['"]?)\s+(log|ack)\b"#
);
lazy_re!(
    runcmd_re,
    r#"(?:^|[;&|\n])\s*(?:\w+=\S+\s+)*(?:['"]?(?:\S*/)?wiki-game['"]?)\s+([\w-]+)"#
);
lazy_re!(
    readcmd_re,
    r"(?:^|[;&|\n])\s*(?:cat|head|tail|sed|grep|rg|less|awk)\b[^;&|\n]*(docs/wiki-game|skills/wiki-game/[^/]+\.md)"
);
lazy_re!(
    handoff_re,
    r"다음 ?세션|새 ?세션|세션을? ?(바꾸|넘기|종료|끝)|이어서? ?(하자|할게|갈)|나중에 ?(이어|하자)|멈추고|그만하고|여기까지|중단하고|인계|마무리"
);
lazy_re!(tok_re, r#"[\s,./:;!?()\[\]{}"'`~|<>]+"#);
lazy_re!(resume_re, r"(?m)^0\.\s*(.+)$");
lazy_re!(goal_item_re, r"^[-*]\s*\[([ xX])\]\s*(.*)$"); // 들여쓴 하위 항목은 세지 않는다

/// «## 목표» 절의 체크 항목을 센다: (끝난 수, 전체 수). 템플릿 자리 줄((목표 항목…))은 빼고, 절이 없거나 항목이 없으면 None.
fn goal_count(body: &str) -> Option<(usize, usize)> {
    let mut in_sec = false;
    let (mut done, mut total) = (0, 0);
    for l in body.lines() {
        if l.starts_with("## ") {
            in_sec = l.trim_end() == "## 목표";
            continue;
        }
        if !in_sec {
            continue;
        }
        if let Some(c) = goal_item_re().captures(l) {
            if c[2].trim().is_empty() || c[2].trim_start().starts_with("(목표 항목") {
                continue;
            }
            total += 1;
            if &c[1] != " " {
                done += 1;
            }
        }
    }
    if total == 0 { None } else { Some((done, total)) }
}
lazy_re!(updated_re, r"(?m)^updated: .*$");

// ---------------------------------------------------------------- 문자열·시간 도우미
fn split_lines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let b = s.as_bytes();
    let mut iter = s.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        let is_break = matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if is_break {
            out.push(&s[start..i]);
            let mut next = i + c.len_utf8();
            if c == '\r' && next < b.len() && b[next] == b'\n' {
                iter.next();
                next += 1;
            }
            start = next;
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

fn read_text(p: &Path) -> std::io::Result<String> {
    let b = gread(p)?;
    Ok(String::from_utf8_lossy(&b).replace("\r\n", "\n").replace('\r', "\n"))
}

// ---- 경로 보호: 위키·상태·설정 파일을 읽고 쓰는 공통 길목 ----
// 대상 자체가 심볼릭 링크이거나, 대상(없으면 가장 가까운 상위 폴더)의 실제 경로가 허용 루트 밖이면 거부한다.
// 검사(guard)와 사용 사이에 링크를 바꾸는 경쟁은 unix 에서 마지막 경로 요소에 한해 O_NOFOLLOW 로 막는다.
// 중간 폴더를 검사 뒤에 링크로 바꾸는 경쟁(CWE-367)은 막지 못한다(문서의 알려진 한계).
static ALLOWED_ROOTS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
// 오류 메시지에 경로를 보일 때 기준이 되는 루트(입력 그대로와 실제 경로 둘 다)
static DISPLAY_ROOTS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

// 자원 상한(CWE-400)
const MAX_PAGE_BYTES: u64 = 4 * 1024 * 1024; // 위키 페이지 하나
const MAX_READ_BYTES: u64 = 64 * 1024 * 1024; // 그 밖에 이 도구가 읽는 파일(log·상태·설정)
const MAX_PAGES: usize = 20_000;
const MAX_WALK_DEPTH: usize = 16;
const MAX_WALK_ENTRIES: usize = 100_000;
const LOCK_WAIT_SECS: u64 = 30;

fn allow_root(p: &Path) {
    if let Ok(c) = p.canonicalize() {
        if let Ok(mut v) = ALLOWED_ROOTS.lock() {
            if !v.contains(&c) {
                v.push(c.clone());
            }
        }
        if let Ok(mut v) = DISPLAY_ROOTS.lock() {
            for x in [p.to_path_buf(), c] {
                if !v.contains(&x) {
                    v.push(x);
                }
            }
        }
    }
}

/// 오류·안내 문구용 경로: 위키 루트 기준 상대 경로, 루트 밖이면 파일 이름만(CWE-209).
fn rel_disp(p: &Path) -> String {
    if let Ok(v) = DISPLAY_ROOTS.lock() {
        for r in v.iter() {
            if let Ok(rest) = p.strip_prefix(r) {
                return if rest.as_os_str().is_empty() { ".".to_string() } else { rest.display().to_string() };
            }
        }
    }
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "(경로 숨김)".to_string())
}

fn guard(p: &Path) -> std::io::Result<()> {
    let deny = |why: &str| Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{why}: {}", rel_disp(p))));
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return deny("상위 경로(..) 를 포함해 거부");
    }
    if fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
        return deny("심볼릭 링크라 거부");
    }
    let mut cur = p;
    let real = loop {
        match cur.canonicalize() {
            Ok(c) => break c,
            Err(_) => match cur.parent() {
                Some(par) if !par.as_os_str().is_empty() => cur = par,
                _ => return deny("실제 경로를 확인할 수 없어 거부"),
            },
        }
    };
    let ok = ALLOWED_ROOTS.lock().map(|v| v.iter().any(|r| real.starts_with(r))).unwrap_or(false);
    if ok { Ok(()) } else { deny("루트 밖 경로라 거부") }
}

// O_NOFOLLOW 값은 운영체제·구조마다 다르다(libc 크레이트 없이 std 의 custom_flags 로 넘긴다).
// 값을 모르는 대상은 0(적용 안 함)이고 guard 의 링크 검사만 남는다.
#[cfg(target_os = "macos")]
const O_NOFOLLOW: i32 = 0x0100;
#[cfg(all(target_os = "linux", any(target_arch = "x86", target_arch = "x86_64", target_arch = "riscv64")))]
const O_NOFOLLOW: i32 = 0o400000;
#[cfg(all(target_os = "linux", any(target_arch = "arm", target_arch = "aarch64")))]
const O_NOFOLLOW: i32 = 0o100000;
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "linux", any(target_arch = "x86", target_arch = "x86_64", target_arch = "riscv64", target_arch = "arm", target_arch = "aarch64"))
)))]
const O_NOFOLLOW: i32 = 0;

#[derive(Clone, Copy, PartialEq)]
enum Perm {
    /// 기존 권한 유지(위키 페이지·log.md·설정): 새 파일은 umask 가 정한다
    Normal,
    /// 도구 상태·사용 기록·잠금·ack: unix 에서 새 파일 0600
    Private,
}

fn open_opts(perm: Perm) -> fs::OpenOptions {
    let mut o = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(O_NOFOLLOW);
        if perm == Perm::Private {
            o.mode(0o600);
        }
    }
    let _ = perm;
    o
}

/// 이미 있던 비공개 파일(예전 버전이 0644 로 만든 것)도 0600 으로 좁힌다.
fn tighten(f: &fs::File, perm: Perm) {
    #[cfg(unix)]
    if perm == Perm::Private {
        use std::os::unix::fs::PermissionsExt;
        if f.metadata().is_ok_and(|m| m.permissions().mode() & 0o777 != 0o600) {
            let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
        }
    }
    let _ = (f, perm);
}

fn too_big(p: &Path, max: u64) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, format!("크기 상한({max}바이트) 초과: {}", rel_disp(p)))
}

fn gread_max(p: impl AsRef<Path>, max: u64) -> std::io::Result<Vec<u8>> {
    let p = p.as_ref();
    guard(p)?;
    let f = open_opts(Perm::Normal).read(true).open(p)?;
    if f.metadata().is_ok_and(|m| m.len() > max) {
        return Err(too_big(p, max));
    }
    let mut buf = Vec::new();
    f.take(max + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Err(too_big(p, max));
    }
    Ok(buf)
}

fn gread(p: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
    gread_max(p, MAX_READ_BYTES)
}

fn gread_to_string(p: impl AsRef<Path>) -> std::io::Result<String> {
    String::from_utf8(gread(p)?).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

fn gwrite_p(p: &Path, data: &[u8], perm: Perm) -> std::io::Result<()> {
    guard(p)?;
    let mut f = open_opts(perm).write(true).create(true).truncate(true).open(p)?;
    tighten(&f, perm);
    f.write_all(data)
}

/// 새 파일만 만든다(이미 있거나 링크면 실패). 원자적 쓰기의 임시 파일용.
fn gwrite_new(p: &Path, data: &[u8], perm: Perm) -> std::io::Result<()> {
    guard(p)?;
    let mut f = open_opts(perm).write(true).create_new(true).open(p)?;
    f.write_all(data)
}

fn grename(a: impl AsRef<Path>, b: impl AsRef<Path>) -> std::io::Result<()> {
    guard(a.as_ref())?;
    guard(b.as_ref())?;
    fs::rename(a, b)
}

fn gcreate_dir_all(p: impl AsRef<Path>) -> std::io::Result<()> {
    guard(p.as_ref())?;
    fs::create_dir_all(p)
}

/// 상태 폴더: 없으면 unix 에서 0700 으로 만든다(상위 폴더는 기본 권한).
fn gcreate_private_dir(p: &Path) -> std::io::Result<()> {
    guard(p)?;
    if p.is_dir() {
        return Ok(());
    }
    if let Some(par) = p.parent() {
        gcreate_dir_all(par)?;
    }
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    match b.create(p) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

fn gopen_append_p(p: &Path, perm: Perm) -> std::io::Result<fs::File> {
    guard(p)?;
    let f = open_opts(perm).append(true).create(true).open(p)?;
    tighten(&f, perm);
    Ok(f)
}

fn gopen_append(p: impl AsRef<Path>) -> std::io::Result<fs::File> {
    gopen_append_p(p.as_ref(), Perm::Normal)
}

/// 복사 원본(설치된 씨앗)은 믿는 경로라 검사하지 않고 도착 경로만 검사한다.
fn gcopy(src: impl AsRef<Path>, dst: impl AsRef<Path>) -> std::io::Result<u64> {
    guard(dst.as_ref())?;
    let mut s = fs::File::open(src)?.take(MAX_READ_BYTES);
    let mut d = open_opts(Perm::Normal).write(true).create(true).truncate(true).open(dst)?;
    std::io::copy(&mut s, &mut d)
}

/// flock(LOCK_EX|LOCK_NB)을 재시도해 최대 LOCK_WAIT_SECS 초 기다린다(CWE-400).
fn lock_exclusive(f: &fs::File) -> bool {
    use std::os::unix::io::AsRawFd;
    let end = std::time::Instant::now() + std::time::Duration::from_secs(LOCK_WAIT_SECS);
    loop {
        if unsafe { flock(f.as_raw_fd(), 2 | 4) } == 0 {
            return true;
        }
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn chars_prefix(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

// 훅 출력(모델 맥락에 들어감)용: 제어 문자를 공백으로 바꾸고 n 글자로 자른다.
fn clean_prefix(s: &str, n: usize) -> String {
    s.chars().map(|c| if c.is_control() || c == '\u{2028}' || c == '\u{2029}' { ' ' } else { c }).take(n).collect()
}

// 한 줄 값 검사: 줄바꿈·제어 문자·`<!--` 가 있으면 머리말·절 구조를 깨뜨린다.
fn bad_line(s: &str) -> bool {
    s.contains("<!--") || s.chars().any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
}

// 임시 파일(create_new)에 쓴 뒤 rename 한다. 쓰다 끊겨도 원래 파일이 잘리지 않는다.
fn write_atomic_p(path: &Path, data: &[u8], perm: Perm) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let _ = fs::remove_file(&tmp); // 남은 임시 파일·미리 심어 둔 링크는 지우고(링크는 따라가지 않는다) 새로 만든다
    gwrite_new(&tmp, data, perm)?;
    grename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

fn write_atomic(path: &Path, data: impl AsRef<[u8]>) -> std::io::Result<()> {
    write_atomic_p(path, data.as_ref(), Perm::Normal)
}

fn write_atomic_priv(path: &Path, data: impl AsRef<[u8]>) -> std::io::Result<()> {
    write_atomic_p(path, data.as_ref(), Perm::Private)
}

// 줄 시작에서만 찾는다(`### 하위` 같은 줄 중간 일치 제외).
fn find_line(text: &str, line: &str) -> Option<usize> {
    if text.starts_with(line) { Some(0) } else { text.find(&format!("\n{line}")).map(|i| i + 1) }
}

fn quote_trim(s: &str) -> &str {
    s.trim_matches(|c| c == '\'' || c == '"')
}

#[repr(C)]
struct Tm {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
    tm_gmtoff: i64,
    tm_zone: *const u8,
}
extern "C" {
    fn localtime_r(t: *const i64, tm: *mut Tm) -> *mut Tm;
    fn flock(fd: i32, op: i32) -> i32;
}

#[derive(Clone, Copy)]
struct Now {
    y: i64,
    mo: i64,
    d: i64,
    h: i64,
    mi: i64,
    s: i64,
    us: i64,
}

fn now_local() -> Now {
    let dur = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let t = dur.as_secs() as i64;
    let mut tm = Tm { tm_sec: 0, tm_min: 0, tm_hour: 0, tm_mday: 0, tm_mon: 0, tm_year: 0, tm_wday: 0, tm_yday: 0, tm_isdst: 0, tm_gmtoff: 0, tm_zone: std::ptr::null() };
    unsafe {
        localtime_r(&t, &mut tm);
    }
    Now {
        y: tm.tm_year as i64 + 1900,
        mo: tm.tm_mon as i64 + 1,
        d: tm.tm_mday as i64,
        h: tm.tm_hour as i64,
        mi: tm.tm_min as i64,
        s: tm.tm_sec as i64,
        us: dur.subsec_micros() as i64,
    }
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn iso_full(n: &Now) -> String {
    let mut s = format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", n.y, n.mo, n.d, n.h, n.mi, n.s);
    if n.us != 0 {
        s.push_str(&format!(".{:06}", n.us));
    }
    s
}
fn iso_secs(n: &Now) -> String {
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", n.y, n.mo, n.d, n.h, n.mi, n.s)
}

fn parse_iso_date(s: &str) -> Option<i64> {
    if !s.is_ascii() {
        return None; // 바이트로 자르기 전에 막는다(글자 경계 panic)
    }
    let b = s.as_bytes();
    let (y, m, d) = if b.len() == 10 && b[4] == b'-' && b[7] == b'-' {
        (&s[0..4], &s[5..7], &s[8..10])
    } else if b.len() == 8 {
        (&s[0..4], &s[4..6], &s[6..8])
    } else {
        return None;
    };
    if !(y.bytes().all(|c| c.is_ascii_digit()) && m.bytes().all(|c| c.is_ascii_digit()) && d.bytes().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    if y < 1 || !(1..=12).contains(&m) || d < 1 {
        return None;
    }
    let dim = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
    };
    if d > dim {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

fn resolve(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut cur = PathBuf::from("/");
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                cur.pop();
            }
            Component::Normal(s) => {
                cur.push(s);
                if let Ok(md) = fs::symlink_metadata(&cur) {
                    if md.file_type().is_symlink() {
                        if let Ok(r) = fs::canonicalize(&cur) {
                            cur = r;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    cur
}

/// 폴더를 재귀로 훑는다. 깊이(MAX_WALK_DEPTH)·항목 수(MAX_WALK_ENTRIES) 상한을 넘는 부분은 건너뛰고 경고한다.
// 상한 때문에 건너뛴 것(한 번만 출력, lint 가 경고로 모은다)
static SKIP_WARNS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn skip_warn(msg: String) {
    if let Ok(mut v) = SKIP_WARNS.lock() {
        if !v.contains(&msg) {
            eprintln!("경고: {msg}");
            v.push(msg);
        }
    }
}

fn skip_warns() -> Vec<String> {
    SKIP_WARNS.lock().map(|v| v.clone()).unwrap_or_default()
}

fn rglob(dir: &Path) -> Vec<(Vec<String>, PathBuf)> {
    fn walk(dir: &Path, prefix: &mut Vec<String>, out: &mut Vec<(Vec<String>, PathBuf)>) {
        if prefix.len() >= MAX_WALK_DEPTH {
            skip_warn(format!("폴더 깊이 상한({MAX_WALK_DEPTH}) 초과로 건너뜀: {}", rel_disp(dir)));
            return;
        }
        let rd = match fs::read_dir(dir) {
            Ok(r) => r,
            Err(_) => return,
        };
        for e in rd.flatten() {
            if out.len() >= MAX_WALK_ENTRIES {
                skip_warn(format!("항목 수 상한({MAX_WALK_ENTRIES}) 초과로 나머지를 건너뜀: {}", rel_disp(dir)));
                return;
            }
            let name = e.file_name().to_string_lossy().to_string();
            prefix.push(name);
            out.push((prefix.clone(), e.path()));
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                walk(&e.path(), prefix, out);
            }
            prefix.pop();
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut Vec::new(), &mut out);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn suffix_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => &name[i..],
        _ => "",
    }
}

// ---------------------------------------------------------------- JSON 
fn jstr(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '\x08' => o.push_str("\\b"),
            '\x0c' => o.push_str("\\f"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn dumps(v: &Value, sort: bool) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => if *b { "true" } else { "false" }.into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => jstr(s),
        Value::Array(a) => format!("[{}]", a.iter().map(|x| dumps(x, sort)).collect::<Vec<_>>().join(", ")),
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            if sort {
                keys.sort();
            }
            format!("{{{}}}", keys.iter().map(|k| format!("{}: {}", jstr(k), dumps(&m[*k], sort))).collect::<Vec<_>>().join(", "))
        }
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(m)) => !m.is_empty(),
    }
}

/// `m.get(k) or ""` 를 문자열로 (문자열이 아니면 빈 문자열)
fn vstr<'a>(m: &'a Map<String, Value>, k: &str) -> &'a str {
    m.get(k).and_then(|v| v.as_str()).unwrap_or("")
}

fn st_list(st: &Map<String, Value>, k: &str) -> Vec<String> {
    st.get(k).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}
fn to_arr(v: Vec<String>) -> Value {
    Value::Array(v.into_iter().map(Value::String).collect())
}

// ---------------------------------------------------------------- 환경
struct Ctx {
    root: PathBuf,
    wiki: PathBuf,
    state: PathBuf,
    skill: PathBuf,
    script: String,
    seed: PathBuf,
    today: String,
    today_days: i64,
    env_root: bool,
}

#[derive(Default)]
struct Io {
    out: String,
    err: String,
}
impl Io {
    fn p(&mut self, s: &str) {
        self.out.push_str(s);
        self.out.push('\n');
    }
}

impl Ctx {
    fn new() -> Ctx {
        let exe = fs::canonicalize(std::env::current_exe().unwrap_or_default()).unwrap_or_default();
        let env = std::env::var("WIKI_GAME_ROOT").unwrap_or_default();
        let root = if !env.is_empty() {
            resolve(Path::new(&env))
        } else {
            // bin/wiki-game → bin → hooks → .claude → 루트
            exe.ancestors().nth(4).map(|p| p.to_path_buf()).unwrap_or_default()
        };
        allow_root(&root);
        let n = now_local();
        Ctx {
            wiki: root.join(".claude/docs/wiki-game"),
            state: root.join(".claude/state"),
            skill: root.join(".claude/skills/wiki-game/SKILL.md"),
            script: exe.to_string_lossy().to_string(),
            seed: exe.parent().and_then(|p| p.parent()).map(|p| p.join("wiki-seed")).unwrap_or_default(),
            today: format!("{:04}-{:02}-{:02}", n.y, n.mo, n.d),
            today_days: days_from_civil(n.y, n.mo, n.d),
            env_root: !env.is_empty(),
            root,
        }
    }
    fn held(&self) -> bool {
        !ACTIVE && !self.env_root
    }
}

fn strip_fences(text: &str) -> String {
    let b = text.as_bytes();
    let n = b.len();
    let mut out = String::with_capacity(n);
    let mut copied = 0;
    let mut ls = 0;
    let skip_ws = |mut i: usize| {
        while i < n && (b[i] == b' ' || b[i] == b'\t') {
            i += 1;
        }
        i
    };
    loop {
        if ls > n {
            break;
        }
        let i = skip_ws(ls);
        let marker = if text[i..].starts_with("```") {
            Some("```")
        } else if text[i..].starts_with("~~~") {
            Some("~~~")
        } else {
            None
        };
        if let Some(m) = marker {
            let mut end = n;
            let mut ls2 = text[i + 3..].find('\n').map(|x| i + 3 + x + 1);
            while let Some(s2) = ls2 {
                if s2 > n {
                    break;
                }
                let j = skip_ws(s2);
                if text[j..].starts_with(m) {
                    end = text[j..].find('\n').map(|x| j + x).unwrap_or(n);
                    break;
                }
                ls2 = text[s2..].find('\n').map(|x| s2 + x + 1);
            }
            out.push_str(&text[copied..ls]);
            copied = end;
            if end >= n {
                break;
            }
            ls = end + 1;
            continue;
        }
        match text[ls..].find('\n') {
            Some(x) => ls += x + 1,
            None => break,
        }
    }
    out.push_str(&text[copied..]);
    out
}

fn strip_code(text: &str) -> String {
    let a = strip_fences(text);
    let b = comment_re().replace_all(&a, "");
    inline_re().replace_all(&b, "").into_owned()
}

// ---------------------------------------------------------------- 페이지 읽기
#[derive(Clone)]
struct Page {
    path: PathBuf,
    rel: String,
    stem: String,
    meta: HashMap<String, String>,
    body: String,
    links: Vec<String>,
}

fn parse_front(text: &str) -> (HashMap<String, String>, String) {
    let mut meta = HashMap::new();
    if !text.starts_with("---\n") {
        return (meta, text.to_string());
    }
    let end = match text[4..].find("\n---") {
        Some(i) => i + 4,
        None => return (meta, text.to_string()),
    };
    for line in split_lines(&text[4..end]) {
        if line.contains(':') && !line.starts_with([' ', '-', '#']) {
            let (k, v) = line.split_once(':').unwrap();
            let vs = v.trim();
            let val = if vs.starts_with('[') { vs } else { quote_trim(vs) };
            meta.insert(k.trim().to_string(), val.to_string());
        }
    }
    (meta, text[end + 4..].trim_start_matches('\n').to_string())
}

impl Page {
    fn new(path: PathBuf, rel: String, stem: String) -> std::io::Result<Page> {
        let text = String::from_utf8_lossy(&gread_max(&path, MAX_PAGE_BYTES)?).replace("\r\n", "\n").replace('\r', "\n");
        let (meta, body) = parse_front(&text);
        let links = link_re().captures_iter(&strip_code(&body)).map(|c| c[1].trim().to_string()).collect();
        Ok(Page { path, rel, stem, meta, body, links })
    }
    fn get(&self, k: &str) -> &str {
        self.meta.get(k).map(|s| s.as_str()).unwrap_or("")
    }
    fn up(&self) -> Option<String> {
        link_re().captures(self.get("up")).map(|c| c[1].trim().to_string())
    }
    fn listval(&self, k: &str) -> Vec<String> {
        let mut v = self.get(k).trim();
        if v.starts_with('[') && v.ends_with(']') && v.len() >= 2 {
            v = &v[1..v.len() - 1];
        }
        v.split(',').filter(|x| !x.trim().is_empty()).map(|x| quote_trim(x.trim()).to_string()).collect()
    }
}

#[derive(Default)]
struct Pages {
    order: Vec<String>,
    map: HashMap<String, Page>,
}
impl Pages {
    fn contains(&self, s: &str) -> bool {
        self.map.contains_key(s)
    }
    fn get(&self, s: &str) -> Option<&Page> {
        self.map.get(s)
    }
    fn iter(&self) -> impl Iterator<Item = (&String, &Page)> {
        self.order.iter().map(move |s| (s, &self.map[s]))
    }
    fn len(&self) -> usize {
        self.order.len()
    }
}

fn load_pages(wiki: &Path) -> R<(Pages, Vec<String>)> {
    let mut pages = Pages::default();
    let mut errs = Vec::new();
    for (parts, path) in rglob(wiki) {
        let name = parts.last().unwrap().as_str();
        if !path.is_file() || SKIP_FILES.contains(&name) || name.starts_with("._") || (name.starts_with('.') && name.ends_with(".tmp")) {
            continue;
        }
        // 옵시디언 저장소 설정 폴더는 페이지가 아니다
        if parts[0] == "raw" || parts[0] == ".obsidian" {
            continue;
        }
        let rel = parts.join("/");
        let suf = suffix_of(name);
        if suf != ".md" {
            errs.push(format!("[파일] 위키에 .md 가 아닌 파일: {rel} (원본은 raw/ 에, 백업·임시 파일은 두지 않는다)"));
            continue;
        }
        if !(parts.len() == 1 || (parts.len() == 3 && parts[0] == "pages" && PAGE_DIRS.contains(&parts[1].as_str()))) {
            errs.push(format!("[위치] {rel}: .md 는 루트 또는 pages/<{}>/ 에만 둔다", PAGE_DIRS.join("|")));
        }
        let stem = name[..name.len() - suf.len()].to_string();
        if pages.len() >= MAX_PAGES {
            skip_warn(format!("페이지 수 상한({MAX_PAGES}) 초과로 나머지를 건너뜀"));
            break;
        }
        let p = match Page::new(path.clone(), rel.clone(), stem.clone()) {
            Ok(p) => p,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                skip_warn(format!("{rel}: 4MB 넘는 페이지라 건너뜀 ({e})"));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        if let Some(old) = pages.map.get(&stem) {
            errs.push(format!("[중복] 같은 이름의 페이지 둘: {}, {}", old.rel, p.rel));
            continue;
        }
        pages.order.push(stem.clone());
        pages.map.insert(stem, p);
    }
    Ok((pages, errs))
}

// ---------------------------------------------------------------- 상태 (위키 밖: .claude/state)
fn read_state(ctx: &Ctx) -> Map<String, Value> {
    gread_to_string(ctx.state.join("wiki-game.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| if let Value::Object(m) = v { Some(m) } else { None })
        .unwrap_or_default()
}

fn write_state(ctx: &Ctx, kw: Vec<(&str, Value)>) -> R<()> {
    let mut st = read_state(ctx);
    for (k, v) in kw {
        st.insert(k.to_string(), v);
    }
    gcreate_private_dir(&ctx.state)?;
    write_atomic_priv(&ctx.state.join("wiki-game.json"), dumps(&Value::Object(st), false))?;
    Ok(())
}

fn sha_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{:02x}", b)).collect()
}

fn seal_log(ctx: &Ctx) -> R<()> {
    let logf = ctx.wiki.join("log.md");
    if logf.exists() {
        let data = gread(&logf)?;
        write_state(ctx, vec![("log_len", Value::from(data.len() as u64)), ("log_sha", Value::String(sha_hex(&data)))])?;
    }
    Ok(())
}

fn sess_id(data: &Map<String, Value>) -> String {
    let raw = match data.get("session_id") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) if truthy(Some(&Value::Number(n.clone()))) => n.to_string(),
        Some(Value::Bool(true)) => "True".into(),
        _ => String::new(),
    };
    raw.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' { c } else { '_' }).take(80).collect()
}

fn sess_read(ctx: &Ctx, sid: &str) -> Map<String, Value> {
    if sid.is_empty() {
        return Map::new();
    }
    gread_to_string(ctx.state.join(format!("wiki-game-{sid}.json")))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| if let Value::Object(m) = v { Some(m) } else { None })
        .unwrap_or_default()
}

/// 위키 쓰기 명령(new·log·reseal·archive·hist)을 한 번에 하나씩 돌게 한다. 반환한 파일을 놓으면 풀린다.
fn wiki_lock(ctx: &Ctx) -> R<fs::File> {
    gcreate_private_dir(&ctx.state)?;
    let lk = gopen_append_p(&ctx.state.join("wiki-write.lock"), Perm::Private)?;
    if !lock_exclusive(&lk) {
        return Err(format!("위키 쓰기 잠금을 {LOCK_WAIT_SECS}초 안에 얻지 못했다: {}", rel_disp(&ctx.state.join("wiki-write.lock"))).into());
    }
    Ok(lk)
}

/// 세션 state 를 잠그고 읽어 f 에 준다. 바뀐 경우에만 저장한다(sid 가 없으면 아무것도 쓰지 않는다).
fn with_sess<T>(ctx: &Ctx, sid: &str, f: impl FnOnce(&mut Map<String, Value>) -> T) -> R<T> {
    if sid.is_empty() {
        return Ok(f(&mut Map::new()));
    }
    gcreate_private_dir(&ctx.state)?;
    let lk = gopen_append_p(&ctx.state.join("wiki-game.lock"), Perm::Private)?;
    if !lock_exclusive(&lk) {
        return Err(format!("세션 state 잠금을 {LOCK_WAIT_SECS}초 안에 얻지 못했다: {}", rel_disp(&ctx.state.join("wiki-game.lock"))).into());
    }
    let mut st = sess_read(ctx, sid);
    let before = dumps(&Value::Object(st.clone()), true);
    let r = f(&mut st);
    if dumps(&Value::Object(st.clone()), true) != before {
        let fpath = ctx.state.join(format!("wiki-game-{sid}.json"));
        write_atomic_priv(&fpath, dumps(&Value::Object(st), false))?;
    }
    Ok(r)
}

fn sess_reflected(ctx: &Ctx, sid: &str, ack: bool) -> R<()> {
    with_sess(ctx, sid, |st| {
        st.insert("edited".into(), Value::Array(vec![]));
        if ack {
            st.insert("acked".into(), Value::Bool(true));
        }
    })
}

// ---------------------------------------------------------------- 토큰 사용 기록
fn est_tokens(text: &str) -> i64 {
    let a = text.chars().filter(|c| (*c as u32) < 128).count() as f64;
    let n = text.chars().count() as f64;
    (a / 4.0 + (n - a) * 0.8).round_ties_even() as i64
}

fn usage_rec(ctx: &Ctx, sid: &str, src: &str, text: &str, why: &str) {
    if text.is_empty() {
        return;
    }
    let _ = (|| -> R<()> {
        gcreate_private_dir(&ctx.state)?;
        let sid8 = if sid.is_empty() { "-".to_string() } else { chars_prefix(sid, 8) };
        let line = format!(
            "{{\"ts\": {}, \"sid\": {}, \"src\": {}, \"chars\": {}, \"tok\": {}, \"why\": {}}}\n",
            jstr(&iso_secs(&now_local())),
            jstr(&sid8),
            jstr(src),
            text.chars().count(),
            est_tokens(text),
            jstr(&chars_prefix(why, 120))
        );
        let mut f = gopen_append_p(&ctx.state.join("wiki-usage.jsonl"), Perm::Private)?;
        f.write_all(line.as_bytes())?;
        Ok(())
    })();
}

fn resp_text(r: Option<&Value>) -> String {
    match r {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(m)) => {
            if m.contains_key("stdout") || m.contains_key("stderr") {
                return format!("{}{}", vstr(m, "stdout"), vstr(m, "stderr"));
            }
            if let Some(Value::Object(f)) = m.get("file") {
                if let Some(Value::String(c)) = f.get("content") {
                    return c.clone();
                }
            }
            if let Some(Value::String(c)) = m.get("content") {
                return c.clone();
            }
            if m.is_empty() {
                String::new()
            } else {
                dumps(r.unwrap(), false)
            }
        }
        Some(v) if truthy(Some(v)) => dumps(v, false),
        _ => String::new(),
    }
}

fn cmd_usage(ctx: &Ctx, args: &[String], io: &mut Io) -> R<i32> {
    let days: i64 = match args.iter().position(|a| a == "--days") {
        None => 7,
        Some(i) => match args.get(i + 1).and_then(|s| s.trim().parse::<i64>().ok()) {
            Some(d) => d,
            None => {
                io.p("사용법: usage [--days N]");
                return Ok(2);
            }
        },
    };
    let n = now_local();
    let (y, m, d) = civil_from_days(days_from_civil(n.y, n.mo, n.d) - days);
    let since = iso_full(&Now { y, mo: m, d, ..n });
    let upath = ctx.state.join("wiki-usage.jsonl");
    let mut recs: Vec<Map<String, Value>> = Vec::new();
    if upath.exists() {
        let text = String::from_utf8_lossy(&gread(&upath)?).replace("\r\n", "\n").replace('\r', "\n");
        for l in split_lines(&text) {
            if let Ok(Value::Object(r)) = serde_json::from_str::<Value>(l) {
                if vstr(&r, "ts") >= since.as_str() {
                    recs.push(r);
                }
            }
        }
    }
    if recs.is_empty() {
        io.p(&format!("최근 {days}일 기록 없음 ({})", rel_disp(&upath)));
        return Ok(0);
    }
    let tok = |r: &Map<String, Value>| r.get("tok").and_then(|v| v.as_i64()).unwrap_or(0);
    let total: i64 = recs.iter().map(tok).sum();
    let mut groups: Vec<(String, (i64, i64))> = Vec::new();
    for r in &recs {
        let k = vstr(r, "src").to_string();
        match groups.iter_mut().find(|g| g.0 == k) {
            Some(g) => {
                g.1 .0 += 1;
                g.1 .1 += tok(r);
            }
            None => groups.push((k, (1, tok(r)))),
        }
    }
    let sids: HashSet<&str> = recs.iter().map(|r| vstr(r, "sid")).collect();
    io.p(&format!("최근 {days}일 · 세션 {} · 기록 {} · 추정 토큰 {total}", sids.len(), recs.len()));
    io.p("출처                횟수   토큰   비중   평균");
    groups.sort_by_key(|g| -g.1 .1);
    for (k, (n, t)) in &groups {
        io.p(&format!("{:<18}{:>6}{:>7}{:>6}%{:>7}", k, n, t, t * 100 / total.max(1), t / n));
    }
    io.p("가장 큰 항목:");
    let mut sorted: Vec<&Map<String, Value>> = recs.iter().collect();
    sorted.sort_by_key(|r| -tok(r));
    for r in sorted.iter().take(5) {
        io.p(&format!("  {:>6}  {}  {}", tok(r), vstr(r, "src"), vstr(r, "why")));
    }
    Ok(0)
}

// ---------------------------------------------------------------- 검색
fn tokens(q: &str) -> Vec<String> {
    tok_re().split(&q.to_lowercase()).filter(|t| t.chars().count() >= 2).map(String::from).collect()
}

fn name_hit(n: &str, ql: &str) -> bool {
    if n.is_ascii() {
        let nb = n.as_bytes();
        let qb = ql.as_bytes();
        let word = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
        if nb.is_empty() {
            return true;
        }
        if qb.len() < nb.len() {
            return false;
        }
        for i in 0..=(qb.len() - nb.len()) {
            if &qb[i..i + nb.len()] == nb && (i == 0 || !word(qb[i - 1])) && (i + nb.len() == qb.len() || !word(qb[i + nb.len()])) {
                return true;
            }
        }
        false
    } else {
        ql.contains(n)
    }
}

fn score(p: &Page, ql: &str, toks: &[String], body: bool, names_only: bool) -> i64 {
    let mut names = vec![p.get("title").to_string(), p.stem.clone()];
    names.extend(p.listval("aliases"));
    names.extend(p.listval("tags"));
    let names: Vec<String> = names.into_iter().filter(|n| n.chars().count() >= 2).map(|n| n.to_lowercase()).collect();
    let mut s: i64 = names.iter().filter(|n| name_hit(n, ql)).count() as i64 * 6;
    if names_only {
        return s;
    }
    let summary = p.get("summary").to_lowercase();
    let bodyl = if body { p.body.to_lowercase() } else { String::new() };
    for t in toks {
        s += names.iter().filter(|n| n.contains(t.as_str())).count() as i64 * 4;
        s += 2 * summary.matches(t.as_str()).count() as i64;
        if body {
            s += (bodyl.matches(t.as_str()).count() as i64).min(3);
        }
    }
    if is_dead(p.get("status")) || is_history(p) {
        s /= 3;
    }
    s
}

fn search(ctx: &Ctx, q: &str, limit: usize, body: bool, min_score: i64, skip_types: &[&str], skip_stems: &HashSet<String>, names_only: bool) -> R<Vec<(i64, Page)>> {
    let (pages, _) = load_pages(&ctx.wiki)?;
    let toks = tokens(q);
    let ql = q.to_lowercase();
    let mut hits: Vec<(i64, Page)> = pages
        .iter()
        .filter(|(s, p)| s.as_str() != "index" && s.as_str() != "log" && !skip_stems.contains(s.as_str()) && !skip_types.contains(&p.get("type")))
        .filter_map(|(_, p)| {
            let sc = score(p, &ql, &toks, body, names_only);
            (sc >= min_score).then(|| (sc, p.clone()))
        })
        .collect();
    hits.sort_by(|a, b| b.1.get("updated").cmp(a.1.get("updated")));
    hits.sort_by(|a, b| b.0.cmp(&a.0));
    hits.truncate(limit);
    Ok(hits)
}

fn fmt_hit(p: &Page) -> String {
    let mut st = p.get("status").to_string();
    if is_dead(&st) {
        let sbv = if !p.get("superseded_by").is_empty() { p.get("superseded_by") } else { p.get("refuted_by") };
        if let Some(c) = link_re().captures(sbv) {
            st.push_str(&format!("→{}", &c[1]));
        }
    }
    if is_history(p) {
        st.push_str("(옛 이력)");
    }
    format!("{} | {} | {} | {} | {}", p.rel, p.get("title"), st, p.get("updated"), p.get("summary"))
}

// «-500 → -550», «×1.3 → ×1.5», «0.9 → 0.75» 처럼 값이 값으로 바뀐 줄만.
fn value_change_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    // 숫자 뒤에는 단위만 허용한다(«1차 → 2차», «3번째 → 4번째» 같은 줄은 값 변경이 아님).
    R.get_or_init(|| Regex::new(r"(?:^|[\s(«:=])[-+×x±]?\d+(?:\.\d+)?(?:ms|px|s|초|%|개|배|칸|프레임|f)?\s*→\s*[-+×x±]?\d").unwrap())
}

// 코드 폴더 상태 한 마디. 숨김·SKIP_DIRS 폴더와 링크는 들어가지 않고, 루트 밖이면 보지 않으며, 200개에서 센다.
fn code_state(root: &Path, path: &str) -> String {
    let dir = root.join(path);
    // 위 폴더 권한이 없을 때도 «폴더 없음» 이 되지 않게 오류 종류를 가른다.
    match fs::metadata(&dir) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return "폴더 아님".into(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return "폴더 없음".into(),
        Err(_) => return "읽기 실패".into(),
    }
    match (dir.canonicalize(), root.canonicalize()) {
        (Ok(d), Ok(r)) if d.starts_with(&r) => {}
        _ => return "루트 밖이라 보지 않음".into(),
    }
    const CAP: usize = 200;
    fn walk(d: &Path, n: &mut usize, failed: &mut bool) {
        let rd = match fs::read_dir(d) {
            Ok(r) => r,
            Err(_) => {
                *failed = true;
                return;
            }
        };
        for e in rd.flatten() {
            if *n >= CAP {
                return;
            }
            let name = e.file_name().to_string_lossy().to_string();
            let ft = match e.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            if name.starts_with('.') || ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if !skip_dir(&name) {
                    walk(&e.path(), n, failed);
                }
            } else if ft.is_file() {
                *n += 1;
            }
        }
    }
    let (mut n, mut failed) = (0usize, false);
    walk(&dir, &mut n, &mut failed);
    let mut top: Vec<String> = fs::read_dir(&dir)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|x| !x.starts_with('.') && !skip_dir(x)).collect())
        .unwrap_or_default();
    top.sort();
    let more = if top.len() > 4 { " …" } else { "" };
    top.truncate(4);
    // 이름이 길면 앞 30자만.
    for t in top.iter_mut() {
        if t.chars().count() > 30 {
            *t = format!("{}…", t.chars().take(30).collect::<String>());
        }
    }
    let cnt = if n >= CAP { format!("{CAP}개 이상") } else { format!("{n}개") };
    match (failed, n) {
        (true, 0) => "읽기 실패".into(),
        (false, 0) => "파일 없음".into(),
        _ => format!("파일 {cnt}{} (맨 위: {}{more})", if failed { ", 일부 읽기 실패" } else { "" }, top.join(", ")),
    }
}

// 원본(raw/)을 낱말로 훑는다. 페이지 결과가 없으면(no_hits) 작업 기록(log.md)도 훑고, 아무것도 없으면 «결과 없음» 한 줄.
// 질문 낱말의 절반 이상이 든 파일만, 가장 많이 든 줄 하나를 보여 준다(최대 5개).
fn search_fallback(ctx: &Ctx, q: &str, no_hits: bool) -> Vec<String> {
    let toks: Vec<String> = {
        let mut t = tokens(q);
        t.sort();
        t.dedup();
        t
    };
    let mut skipped = false;
    if toks.is_empty() {
        return if no_hits { vec!["결과 없음 (두 글자 이상 낱말이 없어 원본·기록은 찾지 못함, 낱말을 바꿔 다시 찾는다)".to_string()] } else { Vec::new() };
    }
    let need = toks.len().div_ceil(2);
    // 숨김(. 시작) 파일·폴더와 SKIP_FILES 는 뺀다.
    let mut files: Vec<PathBuf> = rglob(&ctx.wiki.join("raw"))
        .into_iter()
        .filter(|(parts, _)| parts.iter().all(|c| !c.starts_with('.')) && !SKIP_FILES.contains(&parts.last().map(|x| x.as_str()).unwrap_or("")))
        .map(|(_, p)| p)
        .collect();
    files.sort();
    if no_hits {
        files.push(ctx.wiki.join("log.md"));
    }
    let mut found: Vec<(usize, String)> = Vec::new();
    let log = ctx.wiki.join("log.md");
    for f in files {
        match fs::metadata(&f) {
            Ok(m) if m.len() > 4_000_000 => {
                skipped = true;
                continue;
            }
            Ok(_) => {}
            Err(_) => continue,
        }
        let Ok(text) = gread_to_string(&f) else { continue };
        let low = text.to_lowercase();
        let n = toks.iter().filter(|t| low.contains(t.as_str())).count();
        if n < need {
            continue;
        }
        let best = text
            .lines()
            .map(|l| {
                let ll = l.to_lowercase();
                (toks.iter().filter(|t| ll.contains(t.as_str())).count(), l)
            })
            .filter(|(c, _)| *c > 0)
            .max_by_key(|(c, _)| *c)
            .map(|(_, l)| l.trim())
            .unwrap_or("");
        let best = if best.chars().count() > 100 { format!("{}…", best.chars().take(100).collect::<String>()) } else { best.to_string() };
        let rel = f.strip_prefix(&ctx.wiki).unwrap_or(&f).display().to_string();
        let label = if f == log { "기록" } else { "원본" };
        found.push((n, format!("  {label}  {rel} ({n}/{} 낱말) | {best}", toks.len())));
    }
    if found.is_empty() {
        let none = format!("결과 없음 (페이지·원본(raw)·작업 기록(log) 모두 찾음{})", if skipped { ", 4MB 넘는 파일은 건너뜀" } else { "" });
        return if no_hits { vec![none] } else { Vec::new() };
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    let head = if no_hits { "페이지에는 없음. 원본·작업 기록에서 찾은 파일" } else { "원본(raw)에도 있음" };
    let mut out = vec![format!("{head} (확인 뒤 쓸 만하면 페이지로 남긴다):")];
    out.extend(found.into_iter().take(5).map(|(_, l)| l));
    out
}

// search 상위 결과 밑에 붙이는 줄: 값이 바뀐 이력(→ 가 있는 날짜 줄, 옛 이력 페이지 포함)과 코드 폴더 상태.
// 옛 이력 페이지를 찾아 열거나 없는 코드 폴더를 뒤지느라 턴을 쓰지 않게 한다.
fn hit_extras(ctx: &Ctx, pages: &Pages, p: &Page) -> Vec<String> {
    let mut out = Vec::new();
    if is_history(p) {
        return out;
    }
    let mut ch: Vec<String> = Vec::new();
    let hp = pages.get(&format!("{}-history", p.stem)).filter(|h| is_history(h));
    for src in hp.into_iter().chain(std::iter::once(p)) {
        if let Some((_, h, _)) = split_hist(&src.body) {
            for l in split_lines(&h) {
                // 버그 기록은 «값이 바뀐 줄» 이 아니므로 뺀다. 줄이 길면 앞 90자만.
                if hist_date(l).is_some() && value_change_re().is_match(&l[12..]) && !l.contains("버그:") && !l.contains("[[") {
                    let t = l[2..].trim();
                    ch.push(if t.chars().count() > 90 { format!("{}…", t.chars().take(90).collect::<String>()) } else { t.to_string() });
                }
            }
        }
    }
    ch.sort();
    ch.dedup();
    if !ch.is_empty() {
        let n = ch.len();
        let tail = if n > 4 { &ch[n - 4..] } else { &ch[..] };
        let head = if n > 4 { format!("바뀐 값(최근 4/{n})") } else { "바뀐 값".to_string() };
        out.push(format!("      {head}: {}", tail.join(" / ")));
    }
    let proj = if p.get("type") == "project" { Some(p) } else if p.get("type") != "decision" { None } else { p.up().and_then(|u| pages.get(&u)).filter(|q| q.get("type") == "project") };
    if let Some(q) = proj {
        let path = q.get("path").trim_matches('/');
        if !path.is_empty() && !path.split('/').any(|c| c == ".." || c.starts_with('.')) {
            out.push(format!("      코드: {path}/ {}", code_state(&ctx.root, path)));
        }
    }
    out
}

// ---------------------------------------------------------------- 크기·이력
const SIZE_BODY: usize = 6000; // «이력» 절을 뺀 본문 글자 수
const SIZE_HIST: usize = 40; // «이력» 절 항목 줄 수
const ARCHIVE_KEEP: usize = 10;

fn is_history(p: &Page) -> bool {
    !p.get("history_of").is_empty()
}

// 본문을 (이력 앞, 이력 절 본문, 이력 뒤) 로 나눈다. 이력 절이 없으면 None.
fn split_hist(body: &str) -> Option<(String, String, String)> {
    let i = if body.starts_with("## 이력\n") { 0 } else { body.find("\n## 이력\n")? + 1 };
    let start = i + "## 이력\n".len();
    // start-1 은 `## 이력` 줄의 줄바꿈이라, 바로 다음 줄이 `## ` 인 빈 이력 절도 잡는다.
    let end = body[start - 1..].find("\n## ").map(|x| start + x).unwrap_or(body.len());
    Some((body[..i].to_string(), body[start..end].to_string(), body[end..].to_string()))
}

// 이력 절을 항목으로 나눈다: 날짜 줄이 항목을 열고, `- ` 로 시작하지 않는 이어지는 줄은 그 항목에 붙는다.
// 날짜 없는 `- ` 줄과 첫 날짜 앞의 줄은 other 로 남긴다.
fn hist_entries(hist: &str) -> (Vec<(String, String)>, Vec<String>) {
    let mut dated: Vec<(String, String)> = Vec::new();
    let mut other: Vec<String> = Vec::new();
    let mut in_dated = false;
    for l in split_lines(hist) {
        if let Some(d) = hist_date(&l) {
            dated.push((d.to_string(), l.to_string()));
            in_dated = true;
        } else if l.starts_with("- ") || l.trim().is_empty() {
            in_dated = false;
            if !l.trim().is_empty() {
                other.push(l.to_string());
            }
        } else if in_dated {
            let e = dated.last_mut().unwrap();
            e.1.push('\n');
            e.1.push_str(&l);
        } else {
            other.push(l.to_string());
        }
    }
    (dated, other)
}

fn size_warn(p: &Page) -> Option<String> {
    if p.stem == "index" || p.stem == "log" || is_history(p) || ["hub", "genre", "lesson", "meta"].contains(&p.get("type")) {
        return None;
    }
    // 날짜 이력 항목은 줄 수로, 나머지(날짜 없는 이력 줄 포함)는 본문 글자 수로 센다. archive 가 옮기는 것과 같은 기준.
    let (n_body, n_hist) = match split_hist(&p.body) {
        Some((a, h, b)) => {
            let (dated, other) = hist_entries(&h);
            ((a + &b).chars().count() + other.iter().map(|l| l.chars().count() + 1).sum::<usize>(), dated.len())
        }
        None => (p.body.chars().count(), 0),
    };
    let mut why = Vec::new();
    if n_body > SIZE_BODY {
        why.push(format!("이력 항목 뺀 본문 {n_body}자(기준 {SIZE_BODY}) — 하위 페이지로 나눌지 검토"));
    }
    if n_hist > SIZE_HIST {
        why.push(format!("날짜 이력 {n_hist}항목(기준 {SIZE_HIST}) — `wiki-game archive {}` 로 옛 이력을 옮긴다", p.stem));
    }
    if why.is_empty() { None } else { Some(format!("[크기] {}: {}", p.rel, why.join(" / "))) }
}

fn hist_date(l: &str) -> Option<&str> {
    let d = l.strip_prefix("- ")?.get(..10)?;
    if parse_iso_date(d).is_some() { Some(d) } else { None }
}

fn set_fm(text: &str, key: &str, val: &str) -> String {
    let re = Regex::new(&format!(r"(?m)^{key}: .*$")).unwrap();
    re.replacen(text, 1, regex::NoExpand(&format!("{key}: {val}"))).into_owned()
}

fn cmd_hist(ctx: &Ctx, args: &[String], io: &mut Io) -> R<i32> {
    let usage = "hist <페이지> \"<내용>\" [--summary S]  «이력» 끝에 `- 오늘 내용` 추가, updated 갱신";
    let mut pos: Vec<&String> = Vec::new();
    let mut summary: Option<&String> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--summary" {
            match args.get(i + 1) {
                Some(v) if !v.starts_with("--") && !v.trim().is_empty() => summary = Some(v),
                _ => {
                    io.p("--summary 뒤에 요약 문장이 없다");
                    return Ok(2);
                }
            }
            i += 2;
        } else {
            pos.push(&args[i]);
            i += 1;
        }
    }
    if pos.len() != 2 || pos[1].trim().is_empty() {
        io.p(usage);
        io.p("페이지 이름과 비어 있지 않은 내용 하나를 준다 (내용에 공백이 있으면 따옴표로 묶는다)");
        return Ok(2);
    }
    let content = pos[1].trim();
    if bad_line(content) || summary.is_some_and(|s| bad_line(s)) {
        io.p("내용·요약은 줄바꿈·제어 문자·`<!--` 없이 한 줄로 쓴다 (절·이력 구조를 깨뜨린다). 여러 일은 hist 를 여러 번 부른다");
        return Ok(2);
    }
    let (pages, _) = load_pages(&ctx.wiki)?;
    let Some(p) = pages.get(pos[0].as_str()) else {
        io.p(&format!("페이지 없음: {}", pos[0]));
        return Ok(1);
    };
    if is_history(p) {
        io.p(&format!("{}: 옛 이력 페이지에는 쓰지 않는다. 원래 페이지에 쓴다", p.rel));
        return Ok(1);
    }
    let missing: Vec<String> = link_re().captures_iter(&strip_code(content)).map(|c| c[1].trim().to_string()).filter(|l| !pages.contains(l.as_str())).collect();
    if !missing.is_empty() {
        io.p(&format!("없는 페이지 링크: {} (먼저 `new` 로 만들거나 링크를 뺀다)", missing.join(", ")));
        return Ok(1);
    }
    let Some((pre, h, post)) = split_hist(&p.body) else {
        io.p(&format!("{}: «## 이력» 절이 없다", p.rel));
        return Ok(1);
    };
    let text = read_text(&p.path)?;
    if !text.ends_with(p.body.as_str()) {
        io.p(&format!("{}: 읽는 사이 페이지가 바뀌었다. 다시 실행한다", p.rel));
        return Ok(1);
    }
    let fm_end = text.len() - p.body.len();
    let mut nh = h.trim_end_matches('\n').to_string();
    if !nh.is_empty() {
        nh.push('\n');
    }
    nh.push_str(&format!("- {} {}\n", ctx.today, content));
    let newbody = format!("{pre}## 이력\n{nh}{}{post}", if post.is_empty() { "" } else { "\n" });
    let fm = &text[..fm_end];
    let has = |k: &str| fm.lines().any(|l| l.starts_with(&format!("{k}: ")));
    if !has("updated") || (summary.is_some() && !has("summary")) {
        io.p(&format!("{}: 머리말에 updated{} 키가 없다. 페이지 형식부터 고친다(lint)", p.rel, if summary.is_some() { "·summary" } else { "" }));
        return Ok(1);
    }
    let mut nfm = set_fm(fm, "updated", &ctx.today);
    if let Some(sm) = summary {
        nfm = set_fm(&nfm, "summary", &format!("\"{}\"", sm.trim().replace('"', "'")));
    }
    write_atomic(&p.path, format!("{nfm}{newbody}"))?;
    hist_mark(ctx, &p.stem, &format!("- {} {}", ctx.today, content));
    io.p(&format!("{}: 이력 추가, updated {}", p.rel, ctx.today));
    Ok(0)
}

// hist 가 쓴 오늘 줄을 남긴다(셸로 넣은 이력 줄과 구별하려고). 오늘 것만 유지, 실패해도 hist 는 성공.
fn hist_mark(ctx: &Ctx, stem: &str, line: &str) {
    let f = ctx.state.join("hist-lines.txt");
    let tag = format!("\t- {} ", ctx.today);
    let mut keep: Vec<String> = gread_to_string(&f).unwrap_or_default().lines().filter(|l| l.contains(&tag)).map(String::from).collect();
    keep.push(format!("{stem}\t{}", line.trim_end()));
    if gcreate_private_dir(&ctx.state).is_ok() {
        let _ = write_atomic_priv(&f, keep.join("\n") + "\n"); // 읽는 쪽이 빈 파일을 보지 않게 원자적으로
    }
}

// 모든 페이지의 오늘 날짜 이력 줄("페이지\t줄"). 이력 페이지·index·log 와 생성 줄은 뺀다.
fn today_hist_lines(ctx: &Ctx) -> Vec<String> {
    let Ok((pages, _)) = load_pages(&ctx.wiki) else { return vec![] };
    let tp = format!("- {} ", ctx.today);
    let mut out = Vec::new();
    for (stem, q) in pages.iter() {
        if is_history(q) || stem == "index" || stem == "log" {
            continue;
        }
        if let Some((_, h, _)) = split_hist(&q.body) {
            out.extend(h.lines().map(str::trim_end).filter(|l| l.starts_with(&tp) && !l.ends_with(" 생성")).map(|l| format!("{stem}\t{l}")));
        }
    }
    out
}

// 셸 명령 뒤: 기준 시각 뒤 바뀐 위키 페이지에서 hist 가 쓰지 않았고 세션 시작 때도 없던 오늘 이력 줄을 찾는다.
fn shell_hist_pages(ctx: &Ctx, sid: &str, since: u64) -> R<Vec<String>> {
    use std::os::unix::fs::MetadataExt;
    let mut changed: Vec<PathBuf> = Vec::new();
    let mut stack = vec![ctx.wiki.join("pages")];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(md) = e.metadata() else { continue };
            if md.is_dir() {
                stack.push(e.path());
            } else if e.path().extension().map(|x| x == "md").unwrap_or(false) && (md.mtime() as i128) * 1_000_000_000 + md.mtime_nsec() as i128 > since as i128 {
                changed.push(e.path());
            }
        }
    }
    if changed.is_empty() {
        return Ok(vec![]);
    }
    let mut marked: HashSet<String> = gread_to_string(ctx.state.join("hist-lines.txt")).unwrap_or_default().lines().map(String::from).collect();
    marked.extend(sess_read(ctx, sid).get("hbase").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|x| x.as_str().map(String::from)));
    let tp = format!("- {} ", ctx.today);
    let mut out = Vec::new();
    for path in changed {
        let stem = path.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
        let rel = path.strip_prefix(&ctx.wiki).map(|r| r.to_string_lossy().to_string()).unwrap_or_default();
        let Ok(q) = Page::new(path.clone(), rel, stem.clone()) else { continue };
        if is_history(&q) {
            continue;
        }
        let Some((_, h, _)) = split_hist(&q.body) else { continue };
        if h.lines().map(str::trim_end).any(|l| l.starts_with(&tp) && !l.ends_with(" 생성") && !marked.contains(&format!("{stem}\t{l}"))) {
            out.push(stem);
        }
    }
    out.sort();
    Ok(out)
}

fn cmd_archive(ctx: &Ctx, args: &[String], io: &mut Io) -> R<i32> {
    let Some(stem) = args.first() else {
        io.p("archive <페이지> [--keep N]  옛 이력을 <페이지>-history 로 옮긴다 (최근 N항목은 남김, 기본 10)");
        return Ok(2);
    };
    let keep = match args.iter().position(|a| a == "--keep") {
        None => ARCHIVE_KEEP,
        Some(i) => match args.get(i + 1).and_then(|v| v.parse::<usize>().ok()) {
            Some(k) => k,
            None => {
                io.p("--keep 뒤에는 0 이상의 정수를 준다");
                return Ok(2);
            }
        },
    };
    let (pages, _) = load_pages(&ctx.wiki)?;
    let Some(p) = pages.get(stem) else {
        io.p(&format!("페이지 없음: {stem}"));
        return Ok(1);
    };
    if is_history(p) || p.stem == "index" || p.stem == "log" || ["hub", "genre", "lesson", "meta"].contains(&p.get("type")) {
        io.p("이력 페이지·index·log·hub·genre·lesson·meta 는 옮기지 않는다 (교훈은 한 페이지에 모아 둔다)");
        return Ok(1);
    }
    let Some((pre, hist, post)) = split_hist(&p.body) else {
        io.p(&format!("{}: «## 이력» 절이 없다", p.rel));
        return Ok(1);
    };
    let hstem = format!("{stem}-history");
    let link = format!("- 이전 이력: [[{hstem}]]");
    let (mut dated, other) = hist_entries(&hist);
    let other: Vec<String> = other.into_iter().filter(|l| l.trim() != link).collect();
    dated.sort_by(|a, b| a.0.cmp(&b.0)); // 같은 날짜는 원래 순서 유지
    if dated.len() <= keep {
        io.p(&format!("옮길 것 없음: 날짜 이력 {}항목 ≤ 남길 {keep}항목", dated.len()));
        return Ok(0);
    }
    let moved: Vec<(String, String)> = dated.drain(..dated.len() - keep).collect();
    let hp = pages.get(&hstem);
    if let Some(h) = hp {
        if link_re().captures(h.get("history_of")).map(|c| c[1].trim().to_string()).as_deref() != Some(stem.as_str()) {
            io.p(&format!("{} 이 이미 있지만 이 페이지의 이력 페이지가 아니다", h.rel));
            return Ok(1);
        }
    }
    if let Some(h) = hp {
        if split_hist(&h.body).is_none() {
            io.p(&format!("{}: «## 이력» 절이 없다 — 손으로 절을 되살린 뒤 다시 실행", h.rel));
            return Ok(1);
        }
    }
    // 이력 페이지: 있으면 이력 절의 날짜 항목만 합치고 나머지(frontmatter·다른 줄·다른 절)는 그대로 둔다. 같은 항목은 한 번만.
    let (h_pre, h_other, h_post, mut all) = match hp.and_then(|h| split_hist(&h.body).map(|x| (h, x))) {
        Some((_, (a, hh, b))) => {
            let (d, o) = hist_entries(&hh);
            (a, o, b, d)
        }
        None => (format!("> 옛 기록이다. 지금 값은 [[{stem}]] 을 본다. 날짜 순(오래된 것 위).\n\n"), vec![], String::new(), vec![]),
    };
    // 이미 이력 페이지에 있던 항목만 중복으로 본다(재실행 대비). 옮기는 항목끼리는 같아도 모두 남긴다.
    let before: HashSet<String> = all.iter().map(|x| x.1.clone()).collect();
    for m in &moved {
        if !before.contains(&m.1) {
            all.push(m.clone());
        }
    }
    all.sort_by(|a, b| a.0.cmp(&b.0));
    let (d0, d1) = (all.first().unwrap().0.clone(), all.last().unwrap().0.clone());
    let title = format!("{} 이력", p.get("title")).replace('"', "'");
    let summary = format!("{} 의 옛 이력 {}~{} ({}항목). 지금 값은 [[{stem}]] 에 있다", p.get("title"), d0, d1, all.len()).replace('"', "'");
    let mut hsec = String::new();
    for l in &h_other {
        hsec.push_str(&format!("{l}\n"));
    }
    for x in &all {
        hsec.push_str(&format!("{}\n", x.1));
    }
    let hbody = format!("{h_pre}## 이력\n{hsec}{}{h_post}", if h_post.is_empty() { "" } else { "\n" });
    let (hpath, htext) = match hp {
        Some(h) => {
            let t = read_text(&h.path)?;
            let fm = &t[..t.len() - h.body.len()];
            let fm = set_fm(&set_fm(fm, "summary", &format!("\"{summary}\"")), "updated", &ctx.today);
            (h.path.clone(), format!("{fm}{hbody}"))
        }
        None => (
            p.path.with_file_name(format!("{hstem}.md")),
            format!(
                "---\ntitle: \"{title}\"\ntype: {}\nstatus: done\nup: \"[[{stem}]]\"\nhistory_of: \"[[{stem}]]\"\nupdated: {}\nsummary: \"{summary}\"\n---\n{hbody}",
                p.get("type"),
                ctx.today
            ),
        ),
    };
    // 이력 페이지를 먼저 쓰고 원래 페이지를 고친다. 중간에 끊겨도 옮긴 줄은 이력 페이지에 남고, 다시 돌리면 같은 항목은 합쳐진다.
    write_atomic(&hpath, htext)?;
    let mut nh = format!("{link}\n");
    for l in &other {
        nh.push_str(&format!("{l}\n"));
    }
    for x in &dated {
        nh.push_str(&format!("{}\n", x.1));
    }
    let text = read_text(&p.path)?;
    let fm_end = text.len() - p.body.len();
    let newbody = format!("{pre}## 이력\n{nh}{}{post}", if post.is_empty() { "" } else { "\n" });
    let newtext = set_fm(&format!("{}{}", &text[..fm_end], newbody), "updated", &ctx.today);
    write_atomic(&p.path, newtext)?;
    append_log(ctx, "archive", &format!("{stem} 옛 이력 {}항목 → [[{hstem}]]", moved.len()), &[])?;
    io.p(&format!("옮김: {}항목 → {} (남김 {}항목, 날짜 순으로 정리). log.md 에 추가", moved.len(), hpath.strip_prefix(&ctx.wiki).map(|p| p.display().to_string()).unwrap_or_else(|_| rel_disp(&hpath)), dated.len()));
    Ok(0)
}

// ---------------------------------------------------------------- 검사
fn game_folders(root: &Path) -> Vec<String> {
    let dirs = |d: &Path| -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(d)
            .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        v.sort();
        v.into_iter().filter(|n| !n.starts_with('.') && !skip_dir(n)).collect()
    };
    let mut out = Vec::new();
    for g in dirs(root) {
        out.push(g.clone());
        for p in dirs(&root.join(&g)) {
            out.push(format!("{g}/{p}"));
        }
    }
    out
}

// ---------------------------------------------------------------- 게임 폴더 훅
// 상위 폴더의 .claude/settings.json 훅은 하위 폴더에서 연 세션에 적용되지 않는다.
// 그래서 장르·프로젝트 폴더마다 같은 훅을 넣는다. 다른 설정·훅은 그대로 둔다.
// PreToolUse(셸 직전 시각)와 PostToolUseFailure(실패한 셸 뒤)는 셸 수정 추적 구간을 명령 실행 시간으로 좁힌다.
const HOOK_EVENTS: [(&str, &str, u64); 6] = [("SessionStart", "hook-session", 10), ("UserPromptSubmit", "hook-prompt", 10), ("PreToolUse", "hook-pre", 10), ("PostToolUse", "hook-post", 10), ("PostToolUseFailure", "hook-post", 10), ("Stop", "hook-stop", 30)];
const POST_MATCHER: &str = "Write|Edit|MultiEdit|NotebookEdit|Bash|Read|Grep|Skill";

fn hook_matcher(ev: &str) -> Option<&'static str> {
    match ev {
        "PostToolUse" => Some(POST_MATCHER),
        "PreToolUse" | "PostToolUseFailure" => Some("Bash"),
        _ => None,
    }
}

/// 훅이 부를 실행 파일: 루트의 정식 bin(있으면). 시험 루트처럼 없을 때만 지금 실행 중인 파일.
fn hook_bin(ctx: &Ctx) -> String {
    // WIKI_HOOK_BIN: 에이전트가 쓸 수 없는 사용자 경로의 실행 파일(절대 경로여야 한다). 없으면 아래 기본.
    if let Ok(v) = std::env::var("WIKI_HOOK_BIN") {
        if !v.is_empty() {
            if Path::new(&v).is_absolute() && !bad_line(&v) {
                return v;
            }
            skip_warn("WIKI_HOOK_BIN 은 제어 문자 없는 절대 경로여야 해서 무시함".to_string());
        }
    }
    let b = ctx.root.join(".claude/hooks/bin/wiki-game");
    if b.exists() { b.to_string_lossy().to_string() } else { ctx.script.clone() }
}

fn hook_cmd(ctx: &Ctx, sub: &str) -> String {
    // 실행 파일이 루트 밖(WIKI_HOOK_BIN)이면 루트를 환경변수로 넘긴다. 이 도구는 실행 파일 위치로 루트를 짐작하기 때문이다.
    let env_root = if std::env::var("WIKI_HOOK_BIN").is_ok_and(|v| !v.is_empty() && v == hook_bin(ctx)) {
        format!("export WIKI_GAME_ROOT={}; ", shell_quote(&ctx.root.to_string_lossy()))
    } else {
        String::new()
    };
    format!("{env_root}f={}; [ ! -x \"$f\" ] || \"$f\" {sub}", shell_quote(&hook_bin(ctx)))
}

/// 새 형식(작은따옴표)과 옛 형식(따옴표 없음) 모두 위키 훅으로 본다.
fn is_wiki_hook(c: &str, sub: &str) -> bool {
    c.contains("wiki-game") && c.trim_end().ends_with(sub)
}

/// 정식 명령과 글자까지 같은 훅이 있는 이벤트(옛 경로·잘못된 경로는 없는 것으로 본다)
fn hooks_in(ctx: &Ctx, v: &Value) -> Vec<&'static str> {
    HOOK_EVENTS
        .iter()
        .filter(|(ev, sub, _)| {
            let want = hook_cmd(ctx, sub);
            v.get("hooks").and_then(|h| h.get(*ev)).and_then(|a| a.as_array()).map_or(false, |a| {
                a.iter().any(|g| g.get("hooks").and_then(|x| x.as_array()).map_or(false, |hs| hs.iter().any(|h| h.get("command").and_then(|c| c.as_str()) == Some(want.as_str()))))
            })
        })
        .map(|(ev, _, _)| *ev)
        .collect()
}

/// 폴더에 빠진 훅 이벤트. Err = settings.json 을 JSON 으로 읽을 수 없음
fn hooks_missing(ctx: &Ctx, dir: &Path) -> Result<Vec<&'static str>, String> {
    let f = dir.join(".claude/settings.json");
    let v: Value = if f.exists() {
        match gread_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()) {
            Some(v @ Value::Object(_)) => v,
            _ => return Err(format!("{} 을 JSON 객체로 읽을 수 없다", rel_disp(&f))),
        }
    } else {
        Value::Object(Map::new())
    };
    let have = hooks_in(ctx, &v);
    Ok(HOOK_EVENTS.iter().map(|e| e.0).filter(|e| !have.contains(e)).collect())
}

/// 빠진 훅 등록을 채운다(다른 설정은 건드리지 않는다). 돌려주는 문구가 비면 이미 다 있음.
fn install_hooks(ctx: &Ctx, rel: &str) -> R<String> {
    let rp = Path::new(rel);
    if rel.is_empty() || rp.is_absolute() || rp.components().any(|c| !matches!(c, Component::Normal(_))) || rel.split('/').any(|x| x.starts_with('.')) {
        return Ok(format!("건너뜀: '{rel}' 은 루트 안의 장르[/프로젝트] 경로가 아니다"));
    }
    let dir = ctx.root.join(rel);
    let miss = match hooks_missing(ctx, &dir) {
        Ok(m) => m,
        Err(e) => return Ok(format!("건너뜀: {e} — 손으로 확인")),
    };
    let f = dir.join(".claude/settings.json");
    let mut v: Value = if f.exists() { serde_json::from_str(&read_text(&f).unwrap_or_default()).unwrap_or(Value::Null) } else { Value::Object(Map::new()) };
    if !v.is_object() {
        return Ok(format!("건너뜀: {} 을 다시 읽지 못했다 — 손으로 확인", rel_disp(&f)));
    }
    if miss.is_empty() {
        return Ok(String::new());
    }
    let obj = v.as_object_mut().ok_or("settings.json 이 객체가 아니다")?;
    let hooks = obj.entry("hooks").or_insert_with(|| Value::Object(Map::new()));
    let Some(hm) = hooks.as_object_mut() else { return Ok(format!("건너뜀: {} 의 hooks 가 객체가 아니다 — 손으로 확인", rel_disp(&f))) };
    for (ev, sub, to) in HOOK_EVENTS {
        if !miss.contains(&ev) {
            continue;
        }
        let mut g = Map::new();
        if let Some(m) = hook_matcher(ev) {
            g.insert("matcher".into(), Value::from(m));
        }
        g.insert("hooks".into(), serde_json::json!([{ "type": "command", "command": hook_cmd(ctx, sub), "timeout": to }]));
        match hm.entry(ev).or_insert_with(|| Value::Array(vec![])).as_array_mut() {
            Some(a) => {
                // 경로가 다른 옛 위키 훅은 빼고(다른 훅은 그대로) 정식 명령을 넣는다
                for grp in a.iter_mut() {
                    if let Some(hs) = grp.get_mut("hooks").and_then(|x| x.as_array_mut()) {
                        hs.retain(|h| !h.get("command").and_then(|c| c.as_str()).map_or(false, |c| is_wiki_hook(c, sub)));
                    }
                }
                a.retain(|grp| grp.get("hooks").and_then(|x| x.as_array()).map_or(true, |hs| !hs.is_empty()));
                a.push(Value::Object(g));
            }
            None => return Ok(format!("건너뜀: {} 의 hooks.{ev} 가 배열이 아니다 — 손으로 확인", rel_disp(&f))),
        }
    }
    let w = gcreate_dir_all(f.parent().unwrap()).and_then(|_| write_atomic(&f, serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"));
    if let Err(e) = w {
        return Ok(format!("건너뜀: {} 쓰기 실패({e}) — 손으로 확인", rel_disp(&f)));
    }
    Ok(format!("훅 추가: {rel}/.claude/settings.json ({})", miss.join(", ")))
}

fn cmd_hooks(ctx: &Ctx, io: &mut Io) -> R<i32> {
    let folders = game_folders(&ctx.root);
    let mut n = 0;
    for gp in &folders {
        let m = install_hooks(ctx, gp)?;
        if !m.is_empty() {
            io.p(&m);
            n += 1;
        }
    }
    io.p(&format!("게임 폴더 {}개 확인, 바꾼 곳 {}개", folders.len(), n));
    Ok(0)
}

fn lint(ctx: &Ctx, wiki: &Path, root: &Path) -> R<(Vec<String>, Vec<String>, Pages)> {
    let (pages, mut errs) = load_pages(wiki)?;
    let mut warns: Vec<String> = Vec::new();
    if !pages.contains("index") {
        errs.push("[루트] index.md 가 없다".into());
        return Ok((errs, warns, pages));
    }
    for (s, p) in pages.iter() {
        let mut miss: Vec<&str> = ["title", "type", "status", "updated", "summary"].into_iter().filter(|k| p.get(k).is_empty()).collect();
        let up = p.up();
        if s != "index" && up.is_none() {
            miss.push("up");
        }
        if !miss.is_empty() {
            errs.push(format!("[형식] {}: frontmatter 누락 {}", p.rel, miss.join(", ")));
        }
        let ty = p.get("type");
        if !ty.is_empty() && !TYPES.contains(&ty) {
            errs.push(format!("[형식] {}: type '{}' 은 허용값이 아니다 ({})", p.rel, ty, TYPES.join("|")));
        }
        let st = p.get("status");
        if !st.is_empty() && !STATUSES.contains(&st) {
            errs.push(format!("[형식] {}: status '{}' 은 허용값이 아니다 ({})", p.rel, st, STATUSES.join("|")));
        }
        let upd = p.get("updated");
        if !upd.is_empty() {
            let b = upd.as_bytes();
            let ok = b.len() == 10 && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() });
            if !ok {
                errs.push(format!("[형식] {}: updated 는 YYYY-MM-DD", p.rel));
            }
        }
        if p.get("summary").chars().count() > 120 {
            warns.push(format!("[요약] {}: summary 가 120자를 넘는다 (80자 안팎 권장)", p.rel));
        }
        if s != "log" {
            for l in &p.links {
                if !pages.contains(l) {
                    errs.push(format!("[끊긴 링크] {} → [[{}]] 없음", p.rel, l));
                }
            }
        }
        if let Some(u) = &up {
            match pages.get(u) {
                None => errs.push(format!("[줄기] {}: up [[{}]] 이 없는 페이지", p.rel, u)),
                Some(parent) => {
                    if !parent.links.iter().any(|l| l == s) {
                        errs.push(format!("[줄기] {}: 부모 {} 본문에 [[{}]] 링크가 없다", p.rel, parent.rel, s));
                    }
                }
            }
        }
        if is_dead(st) {
            let sbv = if !p.get("superseded_by").is_empty() { p.get("superseded_by") } else { p.get("refuted_by") };
            match link_re().captures(sbv) {
                None => errs.push(format!("[대체] {}: status {} 인데 superseded_by/refuted_by 링크가 없다", p.rel, st)),
                Some(c) => {
                    if !pages.contains(c[1].trim()) {
                        errs.push(format!("[대체] {}: 대체 페이지 [[{}]] 없음", p.rel, &c[1]));
                    }
                }
            }
            if !p.body.trim_start().starts_with('>') {
                warns.push(format!("[대체] {}: 본문 첫 줄에 '> 무효(날짜): 이유 → [[새 페이지]]' 를 둔다", p.rel));
            }
        } else {
            for l in &p.links {
                if let Some(t) = pages.get(l) {
                    let t_up = link_re().captures(t.get("up")).map(|c| c[1].trim().to_string());
                    let t_by = [t.get("superseded_by"), t.get("refuted_by")].iter().filter_map(|v| link_re().captures(v).map(|c| c[1].trim().to_string())).collect::<Vec<_>>();
                    let natural = (t_up.as_deref() == Some(s.as_str()) && t_by.iter().all(|b| p.links.contains(b))) || t_by.iter().any(|b| b == s); // 부모는 링크가 의무, 새 페이지는 옛 페이지를 가리키는 게 자연스럽다
                    if is_dead(t.get("status")) && up.as_deref() != Some(l.as_str()) && ty != "hub" && !natural {
                        warns.push(format!("[낡은 참조] {} → [[{}]] 은 {} — 새 페이지로 바꿀 것", p.rel, l, t.get("status")));
                    }
                }
            }
            if !upd.is_empty() && st == "active" {
                if let Some(d) = parse_iso_date(upd) {
                    let age = ctx.today_days - d;
                    if age > 180 {
                        warns.push(format!("[오래됨] {}: {}일 동안 갱신 없음 — 아직 맞는지 확인", p.rel, age));
                    }
                }
            }
        }
    }

    for (_, p) in pages.iter() {
        if let Some(w) = size_warn(p) {
            warns.push(w);
        }
    }

    // 내용 점검(모순·낡은 주장·자료 공백)은 기계로 못 하므로, 마지막 review 기록 뒤 작업 기록이 쌓이면 알린다
    if let Ok(t) = gread_to_string(wiki.join("log.md")) {
        let heads: Vec<&str> = t.lines().filter(|l| l.starts_with("## [")).collect();
        let since = heads.iter().rev().take_while(|l| !l.contains("] review |")).count();
        if since >= REVIEW_EVERY {
            warns.push(format!("[내용 점검] 마지막 내용 점검 뒤 작업 기록 {}건 — 내용을 검토한다", since));
        }
    }

    // 도달성
    let mut seen: HashSet<String> = HashSet::from(["index".to_string()]);
    let mut stack = vec!["index".to_string()];
    while let Some(cur) = stack.pop() {
        if cur == "log" {
            continue;
        }
        for l in &pages.map[&cur].links {
            if pages.contains(l) && !seen.contains(l) {
                seen.insert(l.clone());
                stack.push(l.clone());
            }
        }
    }
    let mut unreached: Vec<&String> = pages.order.iter().filter(|s| !seen.contains(*s)).collect();
    unreached.sort();
    for s in unreached {
        errs.push(format!("[고아] {}: index 에서 도달할 수 없다 — 부모 허브 본문에 [[{}]] 를 단다 (log·주석·코드 안 링크는 연결이 아니다)", pages.map[s].rel, s));
    }

    // raw 원본
    let raw = wiki.join("raw");
    if raw.exists() {
        let corpus = pages.iter().map(|(_, p)| format!("{}{}", p.body, p.get("sources"))).collect::<Vec<_>>().join("\n");
        for (parts, path) in rglob(&raw) {
            let name = parts.last().unwrap();
            if path.is_file() && !SKIP_FILES.contains(&name.as_str()) && !name.starts_with("._") {
                let rel = format!("raw/{}", parts.join("/"));
                if !corpus.contains(&rel) {
                    errs.push(format!("[고아 원본] {rel}: 어떤 페이지도 참조하지 않는다 — sources 요약 페이지에서 경로로 인용"));
                }
            }
        }
    }

    // 게임 폴더 ↔ path
    let mut bypath: Vec<(String, Vec<&Page>)> = Vec::new();
    for (_, p) in pages.iter() {
        if !p.get("path").is_empty() {
            let k = p.get("path").to_string();
            match bypath.iter_mut().find(|b| b.0 == k) {
                Some(b) => b.1.push(p),
                None => bypath.push((k, vec![p])),
            }
        }
    }
    bypath.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, ps) in &bypath {
        if ps.len() > 1 {
            errs.push(format!("[path 중복] path '{}' 가 여러 페이지에 있다: {}", path, ps.iter().map(|p| p.rel.clone()).collect::<Vec<_>>().join(", ")));
        }
        let segs: Vec<&str> = path.split('/').collect();
        let want = match segs.len() {
            1 => Some("genre"),
            2 => Some("project"),
            _ => None,
        };
        for p in ps {
            if want.is_none() || Some(p.get("type")) != want || !segs.iter().all(|s| !s.is_empty()) {
                errs.push(format!("[path 형식] {}: path '{}' 는 장르 폴더(genre) 또는 장르/프로젝트(project) 형식이어야 한다 (type {})", p.rel, path, p.get("type")));
            }
        }
    }
    let folders = game_folders(root);
    for gp in &folders {
        if !bypath.iter().any(|b| &b.0 == gp) {
            let genre = !gp.contains('/');
            errs.push(format!(
                "[폴더 미등록] {}: {} 페이지가 없다 — wiki-game new {} ... --path {}",
                gp,
                if genre { "장르" } else { "프로젝트" },
                if genre { "genre" } else { "project" },
                gp
            ));
        }
    }

    if root.join(".claude/settings.json").exists() {
        match hooks_missing(ctx, root) {
            Ok(m) if m.is_empty() => {}
            Ok(m) => warns.push(format!("[훅] 루트 .claude/settings.json: 위키 훅이 빠졌다(빠짐: {}) — `wiki-game hooks` 명령 또는 examples/claude-settings.hooks.json 을 본다", m.join(", "))),
            Err(e) => warns.push(format!("[훅] 루트: {e}")),
        }
    }
    for gp in &folders {
        match hooks_missing(ctx, &root.join(gp)) {
            Ok(m) if m.is_empty() => {}
            Ok(m) => warns.push(format!("[훅] {gp}: 이 폴더에서 연 세션에는 위키 훅이 돌지 않는다(빠짐: {}) — wiki-game hooks", m.join(", "))),
            Err(e) => warns.push(format!("[훅] {gp}: {e}")),
        }
    }

    let rf = wiki_data(root).join("recurring-mistakes.tsv");
    if rf.exists() {
        warns.extend(recurring_warns(root, &pages, &read_text(&rf)?));
    }

    // log.md append-only
    let logf = wiki.join("log.md");
    if logf.exists() && wiki == ctx.wiki.as_path() {
        let st = read_state(ctx);
        let data = gread(&logf)?;
        let n = st.get("log_len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        if n != 0 && (data.len() < n || Some(sha_hex(&data[..n]).as_str()) != st.get("log_sha").and_then(|v| v.as_str())) {
            errs.push("[로그] log.md 의 기존 내용이 바뀌었다 — log 는 끝에 추가만 한다 (정정은 새 항목으로, 이미 바뀐 것을 인정하려면 reseal <이유>)".into());
        }
    }
    for w in skip_warns() {
        warns.push(format!("[상한] {w}"));
    }
    Ok((errs, warns, pages))
}

// 진행 중(active) 페이지가 이 일수보다 오래 갱신되지 않으면 «멈춤».
const STALE_DAYS: i64 = 7;

fn stale_age(today_days: i64, status: &str, updated: &str) -> Option<i64> {
    if status != "active" {
        return None;
    }
    let age = today_days - parse_iso_date(updated)?;
    (age > STALE_DAYS).then_some(age)
}

fn wiki_data(root: &Path) -> PathBuf {
    root.join(".claude/wiki-data")
}

fn guard_path(root: &Path, g: &str) -> PathBuf {
    if g.starts_with('/') {
        PathBuf::from(g)
    } else {
        root.join(g)
    }
}

// 두 번 이상 반복된 실수는 막는 장치(guard)가 실제로 있어야 한다.
// 열: id, mistake, count, guard, evidence. guard 는 경로(루트 기준·절대) 또는 «검사 불가: <파일>»(그 파일에 id 가 적혀 있어야 함).
// evidence 는 [[페이지]] 또는 경로.
fn recurring_warns(root: &Path, pages: &Pages, text: &str) -> Vec<String> {
    let mut w = Vec::new();
    for (n, line) in split_lines(text).into_iter().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') || line.starts_with("id\t") {
            continue;
        }
        let mut cols: Vec<&str> = line.split('\t').map(|c| c.trim()).collect();
        cols.resize(5, "");
        let (id, count, guard, evid) = (cols[0], cols[2], cols[3], cols[4]);
        if id.is_empty() {
            w.push(format!("[반복 실수] {}번째 줄: id 가 비었다", n + 1));
            continue;
        }
        let c: u32 = count.parse().unwrap_or(0);
        if guard.is_empty() {
            if c >= 2 {
                w.push(format!("[반복 실수] {id}: {c}회 반복인데 막는 장치(guard)가 없다"));
            }
        } else if let Some(f) = guard.strip_prefix("검사 불가:") {
            let p = guard_path(root, f.trim());
            if !read_text(&p).map(|t| t.contains(id)).unwrap_or(false) {
                w.push(format!("[반복 실수] {id}: «검사 불가» 파일 {} 이 없거나 id 가 적혀 있지 않다", f.trim()));
            }
        } else if !guard_path(root, guard).exists() {
            w.push(format!("[반복 실수] {id}: 막는 장치 경로가 없다 {guard}"));
        }
        if let Some(c) = link_re().captures(evid) {
            if !pages.contains(&c[1]) {
                w.push(format!("[반복 실수] {id}: 근거 페이지 [[{}]] 가 없다", &c[1]));
            }
        } else if !evid.is_empty() && !guard_path(root, evid).exists() {
            w.push(format!("[반복 실수] {id}: 근거 경로가 없다 {evid}"));
        }
    }
    w
}

// 보관한 질문으로 검색 품질을 다시 잰다(모델 호출 없음, 토큰 0).
// 질문 파일 열: 질의, 기대 페이지 이름(쉼표로 여럿), 메모.
fn cmd_eval(ctx: &Ctx, io: &mut Io) -> R<i32> {
    let f = wiki_data(&ctx.root).join("eval-queries.tsv");
    if !f.exists() {
        io.p(&format!("질문 파일 없음: {}", rel_disp(&f)));
        return Ok(2);
    }
    let (pages, _) = load_pages(&ctx.wiki)?;
    let text = read_text(&f)?;
    let (mut n, mut top1, mut top3, mut bytes, mut bad) = (0usize, 0usize, 0usize, 0usize, 0usize);
    for (i, line) in split_lines(&text).into_iter().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') || line.starts_with("query\t") {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let want: Vec<&str> = cols.get(1).map(|c| c.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
        let q = cols[0].trim();
        if q.is_empty() || want.is_empty() {
            io.p(&format!("형식 오류  {}번째 줄", i + 1));
            bad += 1;
            continue;
        }
        if let Some(x) = want.iter().find(|s| !pages.contains(s)) {
            io.p(&format!("기준 오류  {q} → 없는 페이지 {x}"));
            bad += 1;
            continue;
        }
        let hits = search(ctx, q, 8, true, 1, &[], &HashSet::new(), false)?;
        bytes += hits.iter().map(|(sc, p)| format!("{:>3}  {}", sc, fmt_hit(p)).len() + 1).sum::<usize>();
        let rank = hits.iter().position(|(_, p)| want.contains(&p.stem.as_str()));
        n += 1;
        match rank {
            Some(0) => {
                top1 += 1;
                top3 += 1
            }
            Some(r) if r < 3 => top3 += 1,
            _ => {}
        }
        let tag = match rank {
            Some(r) if r < 3 => "적중",
            Some(_) => "하위",
            None => "놓침",
        };
        io.p(&format!("{tag}  {q} → {} ({})", want.join(","), rank.map(|r| format!("{}위", r + 1)).unwrap_or_else(|| "없음".into())));
    }
    if n == 0 {
        io.p("잴 질문 0건");
        return Ok(2);
    }
    io.p(&format!("질문 {n} · 1위 {top1} · 3위 안 {top3} ({}%) · 결과 평균 {}바이트{}", top3 * 100 / n, bytes / n, if bad > 0 { format!(" · 형식·기준 오류 {bad}") } else { String::new() }));
    Ok(if top3 == n && bad == 0 { 0 } else { 1 })
}

fn lint_default(ctx: &Ctx) -> R<(Vec<String>, Vec<String>, Pages)> {
    lint(ctx, &ctx.wiki, &ctx.root)
}

// ---------------------------------------------------------------- 쓰기
fn template(typ: &str, today: &str) -> String {
    let t = match typ {
        "project" => "## 지금 상태\n0. (재개점 한 줄)\n\n## 목표\n- [ ] (목표 항목, 끝나면 [x])\n\n## 다음 할 일\n- \n\n## 하지 말 것\n- \n\n## 핵심 결정\n- \n\n## 관련\n- \n\n## 이력\n- {today} 생성\n",
        "genre" => "## 프로젝트\n\n## 장르 공통 지식\n\n## 이력\n- {today} 생성\n",
        "hub" => "## 하위\n\n## 폐기·대체됨\n",
        "decision" => "## 결정\n\n## 이유\n\n## 버린 대안\n\n## 관련\n\n## 이력\n- {today} 생성\n",
        "lesson" => "## 무슨 일이 있었나\n\n## 원인\n\n## 다음부터\n\n## 관련\n\n## 이력\n- {today} 생성\n",
        "source" => "## 원본\n- \n\n## 요점\n\n## 반영한 페이지\n\n## 이력\n- {today} 생성\n",
        _ => "## 핵심\n\n## 상세\n\n## 관련\n\n## 이력\n- {today} 생성\n",
    };
    t.replace("{today}", today)
}

fn link_into_parent(ctx: &Ctx, parent: &Page, stem: &str, title: &str, summary: &str, section: Option<&str>) -> R<()> {
    let mut text = read_text(&parent.path)?;
    let line = format!("- [[{}]] — {}\n", stem, if summary.is_empty() { title } else { summary });
    let heads: Vec<&str> = match section {
        Some(s) => vec![s],
        None => vec!["## 하위", "## 프로젝트"],
    };
    let mut done = false;
    for h in heads {
        if let Some(i) = find_line(&text, &format!("{h}\n")) {
            let j = match text[i + h.len()..].find("\n## ") {
                Some(x) => i + h.len() + x + 1,
                None => text.len(),
            };
            let block = format!("{}\n{}{}", text[i..j].trim_end_matches('\n'), line, if j < text.len() { "\n" } else { "" });
            text = format!("{}{}{}", &text[..i], block, &text[j..]);
            done = true;
            break;
        }
    }
    if !done {
        text = format!("{}\n\n## 하위\n{}", text.trim_end_matches('\n'), line);
    }
    let text = updated_re().replacen(&text, 1, regex::NoExpand(&format!("updated: {}", ctx.today))).into_owned();
    write_atomic(&parent.path, text)?;
    Ok(())
}

fn cmd_new(ctx: &Ctx, args: &[String], io: &mut Io) -> R<i32> {
    if args.len() < 2 {
        print_doc(io);
        return Ok(2);
    }
    let (typ, stem) = (args[0].as_str(), args[1].as_str());
    let mut opts: HashMap<String, String> = HashMap::new();
    let mut it = args[2..].iter().peekable();
    while let Some(a) = it.next() {
        if let Some(k) = a.strip_prefix("--") {
            // 값 없는 옵션이 다음 옵션을 값으로 삼키지 않게 한다
            let v = if it.peek().is_some_and(|n| !n.starts_with("--")) { it.next().cloned().unwrap_or_default() } else { String::new() };
            opts.insert(k.to_string(), v);
        }
    }
    let opt = |k: &str| opts.get(k).map(|s| s.as_str()).unwrap_or("");
    if ["title", "summary", "aliases", "tags", "path", "up"].iter().any(|k| bad_line(opt(k))) {
        io.p("title·summary·aliases·tags·path·up 은 줄바꿈·제어 문자·`<!--` 없이 한 줄로 쓴다 (머리말이 깨진다)");
        return Ok(2);
    }
    if !TYPES.contains(&typ) {
        io.p(&format!("type 은 {}", TYPES.join("|")));
        return Ok(2);
    }
    let name_ok = !stem.is_empty()
        && stem.split('-').all(|seg| !seg.is_empty() && seg.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
    if !name_ok {
        io.p(&format!("이름 '{stem}' 은 영어 소문자 kebab-case 여야 한다 (^[a-z0-9]+(-[a-z0-9]+)*$)"));
        return Ok(2);
    }
    if opt("title").is_empty() || opt("summary").is_empty() {
        io.p("--title 과 --summary 가 필요하다");
        return Ok(2);
    }
    let path = opt("path");
    let depth = match typ {
        "genre" => Some(1),
        "project" => Some(2),
        _ => None,
    };
    if let Some(d) = depth {
        let segs: Vec<&str> = path.split('/').collect();
        let kebab = |x: &str| !x.is_empty() && x.split('-').all(|seg| !seg.is_empty() && seg.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
        let exists = ctx.root.join(path).is_dir() && guard(&ctx.root.join(path)).is_ok() && !path.starts_with('/') && !segs.iter().any(|x| x.starts_with('.')); // 엔진이 만든 이름(MyRPG 등)의 기존 폴더는 받는다
        if segs.len() != d || !segs.iter().all(|s| !s.is_empty() && (kebab(s) || exists)) {
            io.p(&format!("{typ} 는 --path {} 가 필요하다", if d == 1 { "장르" } else { "장르/프로젝트" }));
            return Ok(2);
        }
    }
    if !path.is_empty() && depth.is_none() {
        io.p("--path 는 genre·project 에만 쓴다");
        return Ok(2);
    }
    let (pages, _) = load_pages(&ctx.wiki)?;
    if let Some(p) = pages.get(stem) {
        io.p(&format!("이미 있다: {}", p.rel));
        return Ok(1);
    }
    let mut up: Option<String> = if !opt("up").is_empty() {
        Some(opt("up").to_string())
    } else {
        match typ {
            "genre" => Some("hub-genres".into()),
            "hub" | "meta" => Some("index".into()),
            _ => Some(format!("hub-{}", type_dir(typ))),
        }
    };
    if typ == "project" && opt("up").is_empty() {
        let g = path.split('/').next().unwrap_or("");
        up = pages.iter().find(|(_, p)| p.get("type") == "genre" && p.get("path") == g).map(|(s, _)| s.clone());
    }
    let up = match up {
        Some(u) if pages.contains(&u) => u,
        other => {
            io.p(&format!("부모 페이지(--up) [[{}]] 가 없다", other.unwrap_or_else(|| "None".into())));
            return Ok(1);
        }
    };
    let (title, summary) = (opt("title"), opt("summary"));
    let mut fm = vec![
        format!("title: {title}"),
        format!("type: {typ}"),
        format!("up: \"[[{up}]]\""),
        "status: active".to_string(),
        format!("updated: {}", ctx.today),
        format!("summary: {summary}"),
        format!("aliases: [{}]", opt("aliases")),
        format!("tags: [{}]", opt("tags")),
    ];
    if !path.is_empty() {
        fm.push(format!("path: {path}"));
    }
    let body = template(typ, &ctx.today);
    let dest = ctx.wiki.join("pages").join(type_dir(typ)).join(format!("{stem}.md"));
    gcreate_dir_all(dest.parent().unwrap())?;
    write_atomic(&dest, format!("---\n{}\n---\n\n# {title}\n\n{body}", fm.join("\n")))?;
    let sec = if up == "index" {
        match typ {
            "hub" => Some("## 허브"),
            "meta" => Some("## 위키 자체"),
            _ => None,
        }
    } else {
        None
    };
    let parent = pages.get(&up).unwrap();
    link_into_parent(ctx, parent, stem, title, summary, sec)?;
    io.p(&format!("생성: {}  (부모 {} 에 링크 추가)", rel_disp(&dest), parent.rel));
    if depth.is_some() {
        let m = install_hooks(ctx, path)?; // 이 폴더에서 연 세션에도 위키 훅이 돌게
        if !m.is_empty() {
            io.p(&m);
        }
    }
    Ok(0)
}

fn append_log(ctx: &Ctx, kind: &str, title: &str, lines: &[String]) -> R<()> {
    let mut entry = format!("\n## [{}] {} | {}\n", ctx.today, kind, title);
    for l in lines {
        entry.push_str(&format!("- {l}\n"));
    }
    let mut f = gopen_append(ctx.wiki.join("log.md"))?;
    f.write_all(entry.as_bytes())?;
    drop(f);
    seal_log(ctx)
}

fn cmd_log(ctx: &Ctx, args: &[String], io: &mut Io) -> R<i32> {
    if args.len() < 2 {
        io.p("log <kind> <제목> [본문 줄...]");
        return Ok(2);
    }
    append_log(ctx, &args[0], &args[1], &args[2..])?;
    io.p("log.md 에 추가");
    if args[0] == "fix" {
        let q = args[1..].join(" ");
        // 템플릿 낱말(원인·증상 등)은 모든 페이지에 들어 있어 점수를 부풀리므로 뺀다
        let lq: String = q
            .split(|c: char| c.is_whitespace() || c == ':' || c == '/' || c == ',')
            .filter(|w| !w.is_empty() && !["원인", "증상", "고친", "버그", "남은", "곳", "같은", "패턴"].contains(w))
            .collect::<Vec<_>>()
            .join(" ");
        let mut hits = search(ctx, &lq, 4, true, 4, &["hub", "genre", "lesson"], &HashSet::new(), false)?;
        // 교훈은 낱말이 덜 겹쳐도 따로 보여 준다(같은 원인을 다른 말로 적었을 수 있음). 다른 type 은 미리 빼서 교훈이 밀려나지 않게 한다.
        let others: Vec<&str> = TYPES.iter().copied().filter(|t| *t != "lesson").collect();
        let lessons: Vec<(i64, Page)> = search(ctx, &lq, 3, true, 3, &others, &HashSet::new(), false)?;
        hits.extend(lessons);
        if !hits.is_empty() {
            io.p("비슷한 기록 — 같은 원인이 이미 있으면 lesson 페이지(`new lesson …`)로 묶는다(있으면 이어 쓰기):");
            for (sc, p) in hits {
                io.p(&format!("{:>3}  {}", sc, fmt_hit(&p)));
            }
            io.p("log.md 에 추가"); // `| tail` 로 잘라 봐도 종료 훅이 기록을 알아보게 끝에도 둔다
        }
    }
    Ok(0)
}

fn cmd_reseal(ctx: &Ctx, args: &[String], io: &mut Io) -> R<i32> {
    if args.is_empty() {
        io.p("reseal <이유>");
        return Ok(2);
    }
    append_log(ctx, "reseal", &args.join(" "), &["log.md 의 기존 내용이 바뀐 것을 인정하고 현재 상태를 봉인".to_string()])?;
    io.p("log.md 봉인 + reseal 항목 추가");
    Ok(0)
}

fn cmd_ack(ctx: &Ctx, args: &[String], io: &mut Io) -> R<i32> {
    gcreate_private_dir(&ctx.state)?;
    gwrite_p(&ctx.state.join("wiki-ack"), format!("{} {}\n", iso_full(&now_local()), args.join(" ")).as_bytes(), Perm::Private)?;
    io.p("ack 기록");
    Ok(0)
}

// ---------------------------------------------------------------- 훅
// 객체가 아닌 JSON 이 오면 오류 메시지를 그대로 낸다.
fn hook_input() -> Result<Map<String, Value>, String> {
    let mut b = Vec::new();
    // 훅 입력은 16MB 까지만 읽는다(넘으면 JSON 이 잘려 빈 입력으로 처리된다)
    if std::io::stdin().take(16 << 20).read_to_end(&mut b).is_err() {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(&b) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(v) => {
            let t = match v {
                Value::Array(_) => "list",
                Value::String(_) => "str",
                Value::Bool(_) => "bool",
                Value::Null => "NoneType",
                Value::Number(ref n) => {
                    if n.is_f64() {
                        "float"
                    } else {
                        "int"
                    }
                }
                _ => "dict",
            };
            Err(format!("'{t}' object has no attribute 'get'"))
        }
        Err(_) => Ok(Map::new()),
    }
}

fn data_cwd(data: &Map<String, Value>) -> String {
    let c = vstr(data, "cwd");
    if !c.is_empty() {
        c.to_string()
    } else {
        std::env::current_dir().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()
    }
}

fn in_game(ctx: &Ctx, cwd: &str) -> bool {
    resolve(Path::new(cwd)).strip_prefix(&ctx.root).is_ok()
}

fn current_project(ctx: &Ctx, cwd: &str) -> Option<String> {
    let r = resolve(Path::new(cwd));
    let rel = r.strip_prefix(&ctx.root).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    if parts.is_empty() || parts[0].starts_with('.') {
        return None;
    }
    Some(parts.iter().take(2).cloned().collect::<Vec<_>>().join("/"))
}

fn wiki_on(ctx: &Ctx, cwd: &str) -> bool {
    in_game(ctx, cwd) && ctx.wiki.join("index.md").exists()
}

const CLAUDE_MD_WIKI_HEAD: &str = "## 게임 위키";

fn claude_md_wiki_section(ctx: &Ctx) -> String {
    let t = match read_text(&ctx.root.join("CLAUDE.md")) {
        Ok(t) => t,
        Err(_) => return String::new(),
    };
    let mut ls = 0;
    loop {
        if t[ls..].starts_with(CLAUDE_MD_WIKI_HEAD) {
            let from = ls + CLAUDE_MD_WIKI_HEAD.len();
            let mut end = t.len();
            let mut pos = from;
            while let Some(x) = t[pos..].find('\n') {
                let nl = pos + x + 1;
                if t[nl..].starts_with("## ") {
                    end = nl;
                    break;
                }
                pos = nl;
            }
            return t[ls..end].to_string();
        }
        match t[ls..].find('\n') {
            Some(x) => ls += x + 1,
            None => return String::new(),
        }
    }
}

fn hook_session(ctx: &Ctx, data: &Map<String, Value>, io: &mut Io) -> R<i32> {
    let cwd = data_cwd(data);
    if !wiki_on(ctx, &cwd) {
        return Ok(0);
    }
    if let Ok(rd) = fs::read_dir(&ctx.state) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("wiki-game-") && name["wiki-game-".len()..].contains('.') {
                let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|m| m.elapsed().ok()).map(|d| d.as_secs_f64() > 14.0 * 86400.0).unwrap_or(false);
                if old && fs::remove_file(e.path()).is_err() {
                    break;
                }
            }
        }
    }
    scan_init(ctx, &sess_id(data), &cwd)?;
    let mut out: Vec<String> = Vec::new();
    let mut shown: Vec<String> = Vec::new();
    if let Some(proj) = current_project(ctx, &cwd) {
        let (pages, _) = load_pages(&ctx.wiki)?;
        let found = pages.iter().find(|(_, p)| p.get("path") == proj).map(|(_, p)| p.clone());
        if let Some(p) = found {
            let m = resume_re().captures(&p.body).map(|c| c[1].to_string());
            let goal = goal_count(&p.body).map(|(d, t)| format!(" | 목표 잔여 {}/{}건", t - d, t)).unwrap_or_default();
            let stale = stale_age(ctx.today_days, p.get("status"), p.get("updated")).map(|a| format!(" | 멈춤 {a}일")).unwrap_or_default();
            out.push(format!("[위키] 현재 폴더 페이지: {} | 재개점: {}{}{}", p.rel, clean_prefix(m.as_deref().unwrap_or("-"), 80), goal, stale));
            shown.push(p.stem.clone());
        }
    } else {
        // 최상위·장르 폴더에서 연 세션: 오래 손대지 않은 프로젝트만 한 줄로 알린다.
        let (pages, _) = load_pages(&ctx.wiki)?;
        let mut st: Vec<(i64, String)> = pages
            .iter()
            .filter(|(_, p)| p.get("type") == "project")
            .filter_map(|(s, p)| stale_age(ctx.today_days, p.get("status"), p.get("updated")).map(|a| (a, s.to_string())))
            .collect();
        st.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        if !st.is_empty() {
            let show: Vec<String> = st.iter().take(5).map(|(a, s)| format!("{s}({a}일)")).collect();
            out.push(format!("[위키] 멈춘 프로젝트 {}건: {}{}", st.len(), show.join(" · "), if st.len() > 5 { " …" } else { "" }));
        }
    }
    let logf = ctx.wiki.join("log.md");
    if logf.exists() {
        let text = read_text(&logf)?;
        let heads: Vec<&str> = split_lines(&text).into_iter().filter(|l| l.starts_with("## [")).map(|l| l[3..].trim()).collect();
        if !heads.is_empty() {
            let last: Vec<String> = heads[heads.len().saturating_sub(3)..].iter().map(|h| clean_prefix(h, 80)).collect();
            out.push(format!("[위키] 최근 기록: {}", last.join(" / ")));
        }
    }
    let (errs, warns, _) = lint_default(ctx)?;
    if !errs.is_empty() {
        out.push(format!("[위키] 남은 오류 {}건 ({} lint)", errs.len(), ctx.script));
    }
    out.extend(warns.into_iter().filter(|w| w.starts_with("[내용 점검]")).map(|w| format!("[위키] {w}")));
    if !shown.is_empty() {
        with_sess(ctx, &sess_id(data), |st| {
            let mut set: Vec<String> = st_list(st, "shown");
            set.extend(shown);
            set.sort();
            set.dedup();
            st.insert("shown".into(), to_arr(set));
        })?;
    }
    if vstr(data, "source") == "clear" {
        out.push("[인계 이어받기] /clear 직후다. 진행 중 프로젝트 위키 페이지의 '다음 세션 첫 안건' 줄만 읽고 이어 간다.".into());
    }
    if !out.is_empty() {
        io.p(&out.join("\n"));
    }
    Ok(0)
}

fn hook_prompt(ctx: &Ctx, data: &Map<String, Value>, io: &mut Io) -> R<i32> {
    let cwd = data_cwd(data);
    if !wiki_on(ctx, &cwd) {
        return Ok(0);
    }
    let prompt = vstr(data, "prompt");
    let sid = sess_id(data);
    scan_init(ctx, &sid, &cwd)?;
    let shown: HashSet<String> = st_list(&sess_read(ctx, &sid), "shown").into_iter().collect();
    let hits = search(ctx, prompt, 3, false, 6, &["hub", "meta"], &shown, true)?;
    let mut out: Vec<String> = hits.iter().map(|(_, p)| format!("[위키] {}", fmt_hit(p))).collect();
    if let Some(pct) = ctx_pct(data) {
        if pct >= handoff_threshold() {
            out.push(handoff_msg(pct));
        }
    }
    if handoff_re().is_match(prompt) {
        out.push("[위키 인계] 작업 전환·멈춤 신호: 다른 일을 하기 전에 진행 중인 프로젝트 페이지의 '지금 상태'(0. 재개점)·'다음 할 일'과 log.md 를 갱신한다.".into());
    }
    if !hits.is_empty() {
        with_sess(ctx, &sid, |st| {
            let mut set = st_list(st, "shown");
            set.extend(hits.iter().map(|(_, p)| p.stem.clone()));
            set.sort();
            set.dedup();
            st.insert("shown".into(), to_arr(set));
        })?;
    }
    if !out.is_empty() {
        io.p(&out.join("\n"));
    }
    Ok(0)
}

fn now_ns() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

/// 셸로 고친 게임 파일 찾기: since(ns) 뒤에 바뀐 파일. 숨김·SKIP_DIRS 폴더와 링크는 건너뛴다.
fn changed_game_files(ctx: &Ctx, since: u64) -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Vec::new();
    let mut stack = vec![ctx.root.clone()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !name.starts_with('.') && !skip_dir(&name) {
                    stack.push(e.path());
                }
            } else if ft.is_file() {
                let Ok(md) = e.metadata() else { continue };
                let mt = (md.mtime() as i128) * 1_000_000_000 + md.mtime_nsec() as i128;
                if mt > since as i128 {
                    if let Some(rel) = game_rel(ctx, &e.path()) {
                        out.push(rel);
                    }
                }
            }
        }
    }
    out.sort();
    out
}

fn add_edited(st: &mut Map<String, Value>, rels: &[String]) {
    if truthy(st.get("acked")) {
        return;
    }
    let old = st_list(st, "edited");
    let mut ed = old.clone();
    for r in rels {
        if !ed.contains(r) {
            ed.push(r.clone());
        }
    }
    if ed != old {
        let n = ed.len();
        let ed: Vec<String> = if n > 200 { ed[n - 200..].to_vec() } else { ed };
        st.insert("edited".into(), to_arr(ed));
    }
}

/// 세션 시작·질문 때 셸 수정 기준 시각을 잡아 둔다(이미 있으면 그대로).
fn scan_init(ctx: &Ctx, sid: &str, cwd: &str) -> R<()> {
    if !sid.is_empty() && !sess_read(ctx, sid).contains_key("scan") {
        let pre = pre_hook_on(ctx, cwd);
        with_sess(ctx, sid, |st| {
            if !st.contains_key("scan") {
                st.insert("scan".into(), Value::from(now_ns()));
                if pre {
                    st.insert("pre".into(), Value::Bool(true)); // 셸 명령 없이 끝나도 명령 사이 시간은 훑지 않는다
                }
                // 세션 시작 때 이미 있던 오늘 이력 줄(셸 이력 알림에서 뺀다)
                st.insert("hbase".into(), Value::from(today_hist_lines(ctx)));
            }
        })?;
    }
    Ok(())
}

/// 세션 폴더(없으면 위로 올라가 처음 만나는 .claude/settings.json 이 있는 폴더, 루트까지)에 셸 직전 훅이 등록돼 있나
fn pre_hook_on(ctx: &Ctx, cwd: &str) -> bool {
    let mut d = resolve(Path::new(cwd));
    if !d.starts_with(&ctx.root) {
        return false;
    }
    loop {
        if d.join(".claude/settings.json").exists() {
            return hooks_missing(ctx, &d).map_or(false, |m| !m.contains(&"PreToolUse"));
        }
        if d == ctx.root || !d.pop() {
            return false;
        }
    }
}

/// 다른 세션이 Edit·Write 도구로 고친 게임 파일(그 세션 state 가 since 뒤에 바뀐 것만).
fn others_tooled(ctx: &Ctx, sid: &str, since: u64) -> HashSet<String> {
    use std::os::unix::fs::MetadataExt;
    let mine = format!("wiki-game-{sid}.json");
    let mut out = HashSet::new();
    let Ok(rd) = fs::read_dir(&ctx.state) else { return out };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name == mine || !name.starts_with("wiki-game-") || !name.ends_with(".json") {
            continue;
        }
        let Ok(md) = e.metadata() else { continue };
        if (md.mtime() as i128) * 1_000_000_000 + (md.mtime_nsec() as i128) <= since as i128 {
            continue;
        }
        if let Some(Value::Object(m)) = gread_to_string(e.path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            // tooled = {경로: 고친 시각(ns)}. since 뒤에 고친 것만 뺀다
            if let Some(Value::Object(t)) = m.get("tooled") {
                out.extend(t.iter().filter(|(_, v)| v.as_u64().map_or(false, |x| x > since)).map(|(k, _)| k.clone()));
            }
        }
    }
    out
}

const BG_STALE_NS: u64 = 1800 * 1_000_000_000; // 백그라운드 명령은 30분까지만 따라간다

/// 셸로 고친 게임 파일: 기준 시각 뒤 바뀐 파일을 미반영 목록에 더하고 기준 시각을 앞으로 옮긴다.
/// 다른 세션이 Edit·Write 로 고친 파일은 뺀다. finish 면 기다리는 셸 명령 하나(가장 오래된 것)를 끝난 것으로 보고,
/// bg 면 그 명령을 백그라운드 목록으로 옮긴다(시작하자마자 끝 알림이 오므로).
fn shell_scan(ctx: &Ctx, sid: &str, finish: bool, bg: bool) -> R<()> {
    if sid.is_empty() {
        return Ok(());
    }
    let start = now_ns();
    let since = sess_read(ctx, sid).get("scan").and_then(|v| v.as_u64());
    let found: Vec<String> = match since {
        Some(t) => {
            let other = others_tooled(ctx, sid, t);
            changed_game_files(ctx, t).into_iter().filter(|r| !other.contains(r)).collect()
        }
        None => Vec::new(),
    };
    with_sess(ctx, sid, |st| {
        let old = st.get("scan").and_then(|v| v.as_u64()).unwrap_or(0);
        st.insert("scan".into(), Value::from(old.max(start))); // 병렬 호출로 뒤로 가지 않게
        if !st.contains_key("hbase") {
            st.insert("hbase".into(), Value::from(today_hist_lines(ctx))); // 훅이 늦게 붙은 세션
        }
        if finish {
            let mut runs = raw_runs(st, "runs");
            if !runs.is_empty() {
                runs.remove(0);
            }
            st.insert("runs".into(), Value::from(runs));
            let mut bgs = live_bgs(st, start);
            if bg {
                bgs.push(start);
            }
            if bgs.is_empty() {
                st.remove("bgs");
            } else {
                st.insert("bgs".into(), Value::from(bgs));
            }
        }
        add_edited(st, &found);
    })?;
    Ok(())
}

/// state 의 시각 목록(오름차순). runs = 끝 알림을 기다리는 셸 명령, bgs = 백그라운드 명령
fn raw_runs(st: &Map<String, Value>, k: &str) -> Vec<u64> {
    let mut v: Vec<u64> = st.get(k).and_then(|x| x.as_array()).into_iter().flatten().filter_map(|x| x.as_u64()).collect();
    v.sort();
    v
}

fn live_bgs(st: &Map<String, Value>, now: u64) -> Vec<u64> {
    raw_runs(st, "bgs").into_iter().filter(|t| now.saturating_sub(*t) < BG_STALE_NS).collect()
}

/// 셸 명령 직전(PreToolUse): 진행 중인 명령이 없으면 기준 시각을 지금으로 당겨, 명령 사이의 시간에 다른 세션이 고친 파일이 잡히지 않게 한다.
/// 끝 알림을 못 받은 명령(중단 등)이 남아 있으면 그 구간을 먼저 훑고 비운다.
fn hook_pre(ctx: &Ctx, data: &Map<String, Value>) -> R<i32> {
    let sid = sess_id(data);
    if sid.is_empty() || vstr(data, "tool_name") != "Bash" || !wiki_on(ctx, &data_cwd(data)) {
        return Ok(0);
    }
    let now = now_ns();
    // 잠금 안에서 판단한다(동시에 온 직전 훅끼리 엇갈리지 않게).
    // 끝 알림을 못 받은 명령(중단)이나 아직 도는 병렬 명령이 있으면 기준 시각을 그대로 두고, 잠금 뒤에 지금까지 바뀐 것을 훑는다.
    // 그 명령들은 끝난 것으로 보고, 병렬 명령이 더 바꾸는 것은 다음 PostToolUse 가 기준 시각부터 훑어 잡는다.
    // 백그라운드 명령이 도는 동안에는 기준 시각을 당기지 않는다(그 명령이 바꾸는 파일을 놓치지 않게).
    let pending = with_sess(ctx, &sid, |st| {
        if !st.contains_key("hbase") {
            st.insert("hbase".into(), Value::from(today_hist_lines(ctx)));
        }
        let pending = !raw_runs(st, "runs").is_empty();
        if !pending && live_bgs(st, now).is_empty() {
            st.insert("scan".into(), Value::from(now));
        }
        st.insert("runs".into(), Value::from(vec![now]));
        st.insert("pre".into(), Value::Bool(true));
        pending
    })?;
    if pending {
        shell_scan(ctx, &sid, false, false)?;
    }
    Ok(0)
}

fn game_rel(ctx: &Ctx, p: &Path) -> Option<String> {
    let rel = p.strip_prefix(&ctx.root).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    let name = parts.last()?;
    if parts.len() < 2 || SKIP_FILES.contains(&name.as_str()) || name.starts_with("._") {
        return None;
    }
    if parts[..parts.len() - 1].iter().any(|x| x.starts_with('.') || skip_dir(x)) {
        return None;
    }
    Some(parts.join("/"))
}

fn abs_from(cwd: &str, tgt: &str) -> PathBuf {
    let t = Path::new(tgt);
    resolve(&if t.is_absolute() { t.to_path_buf() } else { Path::new(cwd).join(t) })
}

// 세션 상태의 noted 에 tag 를 처음 넣으면 true(알림은 세션당 한 번).
fn note_once(ctx: &Ctx, sid: &str, tag: &str) -> R<bool> {
    with_sess(ctx, sid, |st| {
        let mut v: Vec<Value> = st.get("noted").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        let had = v.iter().any(|x| x.as_str() == Some(tag));
        if !had {
            v.push(Value::String(tag.to_string()));
            st.insert("noted".into(), Value::Array(v));
        }
        !had
    })
}

fn hook_post_inner(ctx: &Ctx, data: &Map<String, Value>, io: &mut Io) -> R<i32> {
    let empty = Map::new();
    let ti = match data.get("tool_input") {
        Some(Value::Object(m)) => m,
        _ => &empty,
    };
    let sid = sess_id(data);
    let tn = vstr(data, "tool_name");
    let sub = if truthy(data.get("agent_id")) { "sub:" } else { "" };
    let first = |keys: &[&str]| -> String {
        keys.iter().map(|k| vstr(ti, k)).find(|s| !s.is_empty()).unwrap_or("").to_string()
    };
    if tn == "Skill" {
        if vstr(ti, "skill").ends_with("wiki-game") && ctx.skill.exists() {
            usage_rec(ctx, &sid, &format!("{sub}skill"), &read_text(&ctx.skill)?, "위키 운영 규칙(스킬) 불러옴");
        }
        return Ok(0);
    }
    if tn == "Read" || tn == "Grep" {
        let mut tgt = first(&["file_path", "path"]);
        if tgt.is_empty() {
            tgt = data_cwd(data);
        }
        let t = abs_from(&data_cwd(data), &tgt);
        let is_skill = resolve(&ctx.skill).parent().map(|d| t.parent() == Some(d) && t.extension().map(|e| e == "md").unwrap_or(false)).unwrap_or(false);
        let in_wiki = t.starts_with(&ctx.wiki);
        let covers = tn == "Grep" && t != ctx.wiki && ctx.wiki.starts_with(&t) && t.starts_with(&ctx.root);
        if is_skill || in_wiki || covers {
            let src = if is_skill { "skill-read" } else if tn == "Read" { "read" } else { "grep" };
            let mut text = resp_text(data.get("tool_response"));
            if covers && !in_wiki {
                text = split_lines(&text).into_iter().filter(|l| l.contains("docs/wiki-game")).collect::<Vec<_>>().join("\n");
            }
            let name = t.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let mut why = format!("{tn} {name}");
            if tn == "Grep" {
                // 검색 패턴 본문은 남기지 않고 글자 수만(CWE-532)
                why.push_str(&format!(" (패턴 {}자)", vstr(ti, "pattern").chars().count()));
            }
            usage_rec(ctx, &sid, &format!("{sub}{src}"), &text, &why);
        }
        return Ok(0);
    }
    let mut shell_note: Vec<String> = Vec::new();
    if tn == "Bash" && wiki_on(ctx, &data_cwd(data)) {
        let since = if sid.is_empty() { None } else { sess_read(ctx, &sid).get("scan").and_then(|v| v.as_u64()) };
        // 백그라운드 명령은 시작하자마자 끝 알림이 오므로 백그라운드 목록에 남겨, 도는 동안(30분까지) 기준 시각을 당기지 않는다
        shell_scan(ctx, &sid, true, truthy(ti.get("run_in_background")))?;
        if let Some(t) = since {
            for stem in shell_hist_pages(ctx, &sid, t).unwrap_or_default() {
                let tag = format!("hist:{stem}");
                let fresh = note_once(ctx, &sid, &tag)?;
                if fresh {
                    shell_note.push(stem);
                }
            }
        }
    }
    if tn == "Bash" {
        let cmdline = vstr(ti, "command");
        let m2 = runcmd_re().captures(cmdline);
        let m3 = if m2.is_some() { None } else { readcmd_re().captures(cmdline) };
        if m2.is_some() || m3.is_some() {
            let kind = match (&m2, &m3) {
                (Some(c), _) => c[1].to_string(),
                (_, Some(c)) => if c[1].contains("skills/wiki-game/") { "skill-cat".to_string() } else { "shell".to_string() },
                _ => unreachable!(),
            };
            usage_rec(ctx, &sid, &format!("{sub}cli:{kind}"), &resp_text(data.get("tool_response")), &format!("명령 종류 {kind}, 명령줄 {}자", cmdline.chars().count())); // 명령줄 본문은 남기지 않는다(CWE-532)
        }
        let resp = dumps(data.get("tool_response").unwrap_or(&Value::String(String::new())), false);
        let (lok, aok) = ("log.md 에 추가", "ack 기록");
        let kind: Option<String> = logcmd_re().captures(cmdline).map(|m| m[1].to_string());
        if let Some(k) = kind {
            if resp.contains(if k == "log" { lok } else { aok }) {
                sess_reflected(ctx, &sid, k == "ack")?;
            }
        }
        if !shell_note.is_empty() {
            let msg = format!("[위키 알림] hist 를 거치지 않은 오늘 이력 줄이 있다({}). 이력 줄은 `wiki-game hist <페이지> \"내용\"` 로 쓴다(updated 자동·동시 쓰기 잠금). 이번 줄은 그대로 두고 updated 만 오늘인지 확인한다", shell_note.join(", "));
            io.p(&format!("{{\"hookSpecificOutput\": {{\"hookEventName\": {}, \"additionalContext\": {}}}}}", jstr(if vstr(data, "hook_event_name") == "PostToolUseFailure" { "PostToolUseFailure" } else { "PostToolUse" }), jstr(&msg)));
        }
        return Ok(0);
    }
    let fp = first(&["file_path", "notebook_path"]);
    if fp.is_empty() {
        return Ok(0);
    }
    let p = abs_from(&data_cwd(data), &fp);
    if p.strip_prefix(&ctx.wiki).is_err() {
        if let Some(rel) = game_rel(ctx, &p) {
            with_sess(ctx, &sid, |st| {
                add_edited(st, &[rel.clone()]);
                // 이 세션이 도구로 고친 파일: 다른 세션의 셸 추적에서 뺀다
                let mut t = match st.get("tooled") {
                    Some(Value::Object(m)) => m.clone(),
                    _ => Map::new(),
                };
                t.insert(rel, Value::from(now_ns()));
                if t.len() > 200 {
                    let mut v: Vec<(String, u64)> = t.iter().map(|(k, x)| (k.clone(), x.as_u64().unwrap_or(0))).collect();
                    v.sort_by(|a, b| b.1.cmp(&a.1));
                    t = v.into_iter().take(200).map(|(k, x)| (k, Value::from(x))).collect();
                }
                st.insert("tooled".into(), Value::Object(t));
            })?;
        }
        return Ok(0);
    }
    let (errs, _, pages) = lint_default(ctx)?;
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let mine: Vec<&String> = errs.iter().filter(|e| e.split(" — ").next().unwrap_or("").contains(&stem)).collect(); // 안내 문구(— 뒤)와 우연히 맞는 것은 뺀다
    // 종료를 막지 않는 알림: 세션·페이지·종류당 한 번
    let once = |key: &str| -> R<bool> {
        if sid.is_empty() {
            return Ok(true);
        }
        let tag = format!("{key}:{stem}");
        note_once(ctx, &sid, &tag)
    };
    let me = pages.get(&stem).filter(|q| q.path == p);
    let mut notes: Vec<String> = Vec::new();
    if let Some(w) = me.and_then(size_warn) {
        if once("size")? {
            notes.push(w);
        }
    }
    // 이력 줄을 손으로 넣으면 hist 를 안내하고, 오늘 이력이 있는데 updated 가 오늘이 아니면 알린다(도구 사용을 한쪽으로 모은다).
    if let Some(q) = me.filter(|q| !is_history(q) && q.stem != "index" && q.stem != "log") {
        // 이번에 새로 들어온 줄: Edit·MultiEdit 는 new_string 중 old_string 에 없던 줄, Write 는 오늘 날짜의 생성 아닌 줄
        let mut added: Vec<String> = Vec::new();
        let mut pairs: Vec<(&str, &str)> = vec![(vstr(ti, "new_string"), vstr(ti, "old_string"))];
        pairs.extend(ti.get("edits").and_then(|e| e.as_array()).into_iter().flatten().map(|e| (e.get("new_string").and_then(|v| v.as_str()).unwrap_or(""), e.get("old_string").and_then(|v| v.as_str()).unwrap_or(""))));
        for (n, o) in pairs {
            // 날짜 줄이 늘어난 경우만 추가로 본다(기존 줄 오타·링크 수정은 예외)
            if n.lines().filter(|l| hist_date(l.trim_end()).is_some()).count() <= o.lines().filter(|l| hist_date(l.trim_end()).is_some()).count() {
                continue;
            }
            let old: HashSet<&str> = o.lines().map(str::trim_end).collect();
            added.extend(n.lines().map(str::trim_end).filter(|l| !old.contains(l)).map(String::from));
        }
        let tp = format!("- {} ", ctx.today);
        added.extend(vstr(ti, "content").lines().map(str::trim_end).filter(|l| l.starts_with(&tp) && !l.ends_with(" 생성")).map(String::from));
        let hist = split_hist(&q.body).map(|(_, h, _)| h).unwrap_or_default();
        let hlines: HashSet<&str> = hist.lines().map(str::trim_end).filter(|l| hist_date(l).is_some()).collect();
        let today_hist = hlines.iter().any(|l| l.starts_with(&tp));
        let manual = added.iter().any(|l| hlines.contains(l.as_str()));
        let first = manual && once("hist")?; // 어느 쪽 알림이든 셸 쪽과 겹치지 않게 표시, 페이지당 한 번
        if today_hist && q.get("updated") != ctx.today && once("hist-upd")? {
            notes.push(format!("오늘 이력이 있는데 updated 가 {} 이다 — 머리말 updated 를 {} 로 고친다. 다음부터는 `wiki-game hist {} \"내용\"` 이 둘을 함께 한다", q.get("updated"), ctx.today, q.stem));
        } else if first {
            notes.push(format!("이력 줄은 손으로 넣지 않고 `wiki-game hist {} \"내용\" [--summary S]` 로 쓴다(updated 자동·동시 쓰기 잠금). 이번 줄은 그대로 둔다", q.stem));
        }
    }
    // 값을 담는 페이지를 고치면, 같은 값을 옮겨 적었을 수 있는 «이 페이지를 링크한 페이지» 를 알린다.
    if let Some(q) = me.filter(|q| ["decision", "tech", "design"].contains(&q.get("type")) && !is_dead(q.get("status")) && !is_history(q)) {
        let back: Vec<String> = pages
            .iter()
            .filter(|(s2, r)| s2.as_str() != "index" && s2.as_str() != "log" && *s2 != &q.stem && r.get("type") != "hub" && !is_history(r) && !is_dead(r.get("status")) && r.links.iter().any(|l| l == &q.stem))
            .map(|(_, r)| r.rel.clone())
            .take(6)
            .collect();
        if !back.is_empty() && once("back")? {
            notes.push(format!("[연결] 이 페이지를 링크한 페이지: {} — 같은 값·결정을 옮겨 적었으면 함께 고친다", back.join(", ")));
        }
    }
    if !mine.is_empty() || !notes.is_empty() {
        let mut parts: Vec<String> = Vec::new();
        if !mine.is_empty() {
            parts.push(format!("[위키 검사] 이 페이지 관련 문제(종료 전에 고칠 것):\n{}", mine.iter().take(6).map(|s| s.as_str()).collect::<Vec<_>>().join("\n")));
        }
        for n in notes {
            parts.push(format!("[위키 알림] {n}"));
        }
        let msg = parts.join("\n");
        io.p(&format!("{{\"hookSpecificOutput\": {{\"hookEventName\": \"PostToolUse\", \"additionalContext\": {}}}}}", jstr(&msg)));
    }
    Ok(0)
}

fn hook_stop(ctx: &Ctx, data: &Map<String, Value>, io: &mut Io) -> R<i32> {
    let cwd = data_cwd(data);
    if !wiki_on(ctx, &cwd) {
        return Ok(0);
    }
    let sid = sess_id(data);
    // 직전 훅이 있는 세션은 끝 알림을 못 받은 셸 명령이나 도는 백그라운드 명령이 있을 때만 훑는다(명령 사이 시간은 보지 않는다). 없는 세션은 예전처럼 훑는다.
    let sst = sess_read(ctx, &sid);
    if !truthy(sst.get("pre")) || !raw_runs(&sst, "runs").is_empty() || !live_bgs(&sst, now_ns()).is_empty() {
        shell_scan(ctx, &sid, false, false)?;
        with_sess(ctx, &sid, |st| {
            st.remove("runs");
        })?;
    }
    let (errs, _, _) = lint_default(ctx)?;
    let stop_active = truthy(data.get("stop_hook_active"));
    // 잠금 안에서: (종료코드, stdout 에 쓸 줄, stderr 에 쓸 글, seal 필요)
    let (rc, sout, serr, seal) = with_sess(ctx, &sid, |st| {
        let pend: Vec<String> = if truthy(st.get("acked")) { vec![] } else { st_list(st, "edited") };
        if sid.is_empty() || stop_active || truthy(st.get("blocked")) {
            let mut notes: Vec<String> = Vec::new();
            if !errs.is_empty() {
                notes.push(format!("위키 오류 {}건 남음", errs.len()));
            }
            if !pend.is_empty() {
                notes.push(format!("미반영 게임 파일 {}건", pend.len()));
            }
            let note = notes.join(" · ");
            let last = st.get("last_note");
            let mut sout = String::new();
            if !note.is_empty() && last.and_then(|v| v.as_str()) != Some(note.as_str()) {
                sout = format!("{{\"systemMessage\": {}}}\n", jstr(&note));
            }
            if !sid.is_empty() && last.and_then(|v| v.as_str()).unwrap_or("") != note {
                st.insert("last_note".into(), Value::String(note));
            }
            return (0, sout, String::new(), false);
        }
        let mut msgs: Vec<String> = Vec::new();
        let seal = errs.is_empty();
        if !errs.is_empty() {
            let mut m = format!("[위키 검사 실패] 고친 뒤 끝낸다 (규칙: {})\n{}", rel_disp(&ctx.skill), errs.iter().take(10).cloned().collect::<Vec<_>>().join("\n"));
            if errs.len() > 10 {
                m.push_str(&format!("\n… 외 {}건 ({} lint)", errs.len() - 10, ctx.script));
            }
            msgs.push(m);
        }
        if !pend.is_empty() {
            msgs.push(format!(
                "[위키 미반영] 이 세션에서 바뀐 게임 파일: {}{}\n새로 정한 것·배운 것·프로젝트 상태를 위키 페이지에 반영하고 {} log <kind> \"<제목>\" 로 기록한다.\n반영할 것이 없거나 사용자가 기록하지 말라고 했으면: {} ack \"<이유>\" — ack 는 위키에 아무것도 쓰지 않고 이 세션의 종료 검사만 통과시킨다",
                pend.iter().take(5).cloned().collect::<Vec<_>>().join(", "),
                if pend.len() > 5 { "…" } else { "" },
                ctx.script,
                ctx.script
            ));
        }
        if msgs.is_empty() {
            return (0, String::new(), String::new(), seal);
        }
        st.insert("blocked".into(), Value::Bool(true));
        (2, String::new(), format!("{}\n(이 세션에서는 한 번만 막는다)\n", msgs.join("\n")), seal)
    })?;
    if seal {
        seal_log(ctx)?;
    }
    io.out.push_str(&sout);
    io.err.push_str(&serr);
    Ok(rc)
}

// ---------------------------------------------------------------- 기타 명령
fn cmd_tree(ctx: &Ctx, io: &mut Io) -> R<i32> {
    let (pages, _) = load_pages(&ctx.wiki)?;
    let mut seen: HashSet<String> = HashSet::new();
    fn walk(pages: &Pages, s: &str, depth: usize, seen: &mut HashSet<String>, io: &mut Io) {
        let p = &pages.map[s];
        io.p(&format!("{}- {} ({}, {})", "  ".repeat(depth), s, p.get("type"), p.get("status")));
        seen.insert(s.to_string());
        for l in &p.links {
            if let Some(c) = pages.get(l) {
                if !seen.contains(l) && c.up().as_deref() == Some(s) {
                    walk(pages, l, depth + 1, seen, io);
                }
            }
        }
    }
    if !pages.contains("index") {
        return Err("'index'".into());
    }
    walk(&pages, "index", 0, &mut seen, io);
    let mut rest: Vec<&String> = pages.order.iter().filter(|s| !seen.contains(*s)).collect();
    rest.sort();
    if !rest.is_empty() {
        io.p(&format!("트리 밖(부모-자식 줄기로 닿지 않음): {}", rest.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
    }
    Ok(0)
}

fn cmd_init(ctx: &Ctx, io: &mut Io) -> R<i32> {
    if rglob(&ctx.wiki).iter().any(|(parts, _)| parts.last().unwrap().ends_with(".md")) {
        io.p("위키에 이미 페이지가 있어 init 하지 않는다");
        return Ok(1);
    }
    for (parts, path) in rglob(&ctx.seed) {
        if parts.last().unwrap().ends_with(".md") && fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
            let d = ctx.wiki.join(parts.join("/"));
            gcreate_dir_all(d.parent().unwrap())?;
            gcopy(&path, &d)?;
        }
    }
    gcreate_dir_all(ctx.wiki.join("raw"))?;
    for sub in PAGE_DIRS {
        gcreate_dir_all(ctx.wiki.join("pages").join(sub))?;
    }
    seal_log(ctx)?;
    io.p(&format!("init 완료: {}", rel_disp(&ctx.wiki)));
    Ok(0)
}

fn cmd_selftest(ctx: &Ctx, io: &mut Io) -> R<i32> {
    let td = std::env::temp_dir().join(format!("wiki-game-selftest-{}-{}", std::process::id(), now_local().us));
    fs::create_dir_all(&td)?;
    allow_root(&td);
    let r = selftest_inner(ctx, &td, io);
    let _ = fs::remove_dir_all(&td);
    r
}

fn selftest_inner(ctx: &Ctx, td: &Path, io: &mut Io) -> R<i32> {
    let (w, r) = (td.join("wiki"), td.join("root"));
    let mut ok = true;
    let today = ctx.today.clone();
    let base = |ty: &str, st: &str| -> Vec<(String, String)> {
        vec![("type".into(), ty.into()), ("status".into(), st.into()), ("updated".into(), today.clone()), ("summary".into(), "s".into())]
    };
    let fresh = || -> R<()> {
        let _ = fs::remove_dir_all(&w);
        let _ = fs::remove_dir_all(&r);
        fs::create_dir_all(w.join("pages/hubs"))?;
        fs::create_dir_all(w.join("raw"))?;
        fs::create_dir_all(r.join("puzzle/p1"))?;
        Ok(())
    };
    let page = |fpath: &str, title: &str, up: Option<&str>, path: Option<&str>, body: &str, rest: Vec<(String, String)>| -> R<()> {
        let mut kv: Vec<(String, String)> = vec![("title".into(), title.into())];
        if let Some(u) = up {
            kv.push(("up".into(), u.into()));
        }
        if let Some(p) = path {
            kv.push(("path".into(), p.into()));
        }
        kv.extend(rest);
        let fm = kv.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n");
        let f = w.join(fpath);
        fs::create_dir_all(f.parent().unwrap())?;
        fs::write(f, format!("---\n{fm}\n---\n{body}\n"))?;
        Ok(())
    };
    let normal = || -> R<()> {
        page("index.md", "i", None, None, "[[hub-a]] [[log]]", base("hub", "active"))?;
        page("log.md", "log", Some("\"[[index]]\""), None, "## [2026-01-01] update | x\n- [[hub-a]] [[gone-in-log]]", base("meta", "active"))?;
        page("pages/hubs/hub-a.md", "a", Some("\"[[index]]\""), None, "[[genre-p]]", base("hub", "active"))?;
        page("pages/hubs/genre-p.md", "p", Some("\"[[hub-a]]\""), Some("puzzle"), "[[proj-p1]]", base("genre", "active"))?;
        page("pages/hubs/proj-p1.md", "p1", Some("\"[[genre-p]]\""), Some("puzzle/p1"), "", base("project", "active"))?;
        Ok(())
    };
    let mut check = |io: &mut Io, errs: &[String], expect: &[(&str, &str)]| {
        for (tag, needle) in expect {
            let hit = errs.iter().any(|e| e.starts_with(tag) && e.contains(needle));
            io.p(&format!("{}  {} {}", if hit { "통과" } else { "실패" }, tag, needle));
            ok &= hit;
        }
    };
    // 1) 기본 오류들
    fresh()?;
    normal()?;
    page("pages/hubs/hub-a.md", "a", Some("\"[[index]]\""), None, "[[genre-p]] [[x-gone]]", base("hub", "active"))?;
    page("pages/hubs/island.md", "섬", Some("\"[[hub-a]]\""), None, "", base("hub", "active"))?;
    page("pages/hubs/old.md", "o", Some("\"[[index]]\""), None, "", base("hub", "superseded"))?;
    page("misc/stray.md", "s", Some("\"[[hub-a]]\""), None, "", base("hub", "active"))?;
    page("pages/hubs/p-dup.md", "d", Some("\"[[hub-a]]\""), Some("puzzle/p1"), "", base("project", "active"))?;
    page("pages/hubs/p-bad.md", "b", Some("\"[[hub-a]]\""), Some("puzzle/p1/deep"), "", base("project", "active"))?;
    fs::write(w.join("raw/note.txt"), "x")?;
    fs::write(w.join("pages/hubs/a.md.bak"), "x")?;
    fs::create_dir_all(r.join("puzzle/p2"))?;
    let (errs, _, _) = lint(ctx, &w, &r)?;
    check(
        io,
        &errs,
        &[
            ("[끊긴 링크]", "x-gone"), ("[고아]", "island"), ("[줄기]", "island"), ("[대체]", "old"), ("[고아 원본]", "note.txt"),
            ("[폴더 미등록]", "puzzle/p2"), ("[파일]", "a.md.bak"), ("[위치]", "misc/stray.md"), ("[path 중복]", "puzzle/p1"), ("[path 형식]", "p-bad"),
        ],
    );
    // 2) log·주석·코드 블록·인라인 코드 안 링크는 연결이 아니다
    fresh()?;
    normal()?;
    for s in ["only-log", "only-cmt", "only-fence", "only-inline"] {
        page(&format!("pages/hubs/{s}.md"), s, Some("\"[[hub-a]]\""), None, "", base("hub", "active"))?;
    }
    page("log.md", "log", Some("\"[[index]]\""), None, "- [[only-log]]", base("meta", "active"))?;
    page("pages/hubs/hub-a.md", "a", Some("\"[[index]]\""), None, "[[genre-p]]\n<!-- [[only-cmt]] -->\n```\n[[only-fence]]\n```\n`[[only-inline]]`", base("hub", "active"))?;
    let (errs, _, _) = lint(ctx, &w, &r)?;
    check(io, &errs, &[("[고아]", "only-log"), ("[줄기]", "only-log")]);
    for s in ["only-cmt", "only-fence", "only-inline"] {
        check(io, &errs, &[("[고아]", s), ("[줄기]", s)]);
    }
    // 3) 정상 위키는 오류 0
    fresh()?;
    normal()?;
    let (errs, _, _) = lint(ctx, &w, &r)?;
    let first3: Vec<&String> = errs.iter().take(3).collect();
    io.p(&format!("{}  정상 위키 오류 0 {}", if errs.is_empty() { "통과" } else { "실패" }, if errs.is_empty() { String::new() } else { format!("{:?}", first3) }));
    ok &= errs.is_empty();
    // 4) 영어 별칭은 단어 경계로만
    let hit = name_hit("action", "reaction 시간") || !name_hit("action", "an action game") || !name_hit("퍼즐", "퍼즐을");
    io.p(&format!("{}  영어 별칭 단어 경계", if hit { "실패" } else { "통과" }));
    ok &= !hit;
    // 5) 크기 경고: 이력 41줄이면 경고, 이력 페이지·lesson 은 제외
    let mk = |ty: &str, extra: &str| Page {
        path: PathBuf::new(),
        rel: "x".into(),
        stem: "x".into(),
        meta: HashMap::from([("type".to_string(), ty.to_string()), ("history_of".to_string(), extra.to_string())]),
        body: format!("## 지금 상태\n0. a\n\n## 이력\n{}\n## 하위\n", "- 2026-01-01 a\n".repeat(41)),
        links: vec![],
    };
    let good = size_warn(&mk("project", "")).is_some() && size_warn(&mk("project", "[[y]]")).is_none() && size_warn(&mk("lesson", "")).is_none();
    io.p(&format!("{}  크기 경고 대상", if good { "통과" } else { "실패" }));
    ok &= good;
    // 6) hist: 이력 위치별 추가, 거부 입력, 이력 페이지·이력 절 없음
    fresh()?;
    normal()?;
    let hc = Ctx { root: r.clone(), wiki: w.clone(), state: td.join("st"), skill: ctx.skill.clone(), script: ctx.script.clone(), seed: ctx.seed.clone(), today: "2099-01-02".into(), today_days: ctx.today_days, env_root: true };
    page("pages/hubs/h-last.md", "l", Some("\"[[hub-a]]\""), None, "## 이력\n- 2026-01-01 a", base("hub", "active"))?;
    page("pages/hubs/h-mid.md", "m", Some("\"[[hub-a]]\""), None, "## 이력\n- 2026-01-01 a\n\n## 관련\n- [[hub-a]]", base("hub", "active"))?;
    page("pages/hubs/h-none.md", "n", Some("\"[[hub-a]]\""), None, "본문", base("hub", "active"))?;
    let mut hk = base("hub", "active");
    hk.push(("history_of".into(), "\"[[h-last]]\"".into()));
    page("pages/hubs/h-last-history.md", "h", Some("\"[[h-last]]\""), None, "## 이력\n- 2025-01-01 a", hk)?;
    let run = |args: &[&str]| -> R<i32> { let v: Vec<String> = args.iter().map(|x| x.to_string()).collect(); cmd_hist(&hc, &v, &mut Io::default()) };
    let rd = |f: &str| read_text(&w.join(f)).unwrap_or_default();
    let r1 = run(&["h-last", "추가1", "--summary", "새 요약"])? == 0 && rd("pages/hubs/h-last.md").contains("- 2026-01-01 a\n- 2099-01-02 추가1\n") && rd("pages/hubs/h-last.md").contains("updated: 2099-01-02") && rd("pages/hubs/h-last.md").contains("summary: \"새 요약\"");
    let r2 = run(&["h-mid", "추가2"])? == 0 && rd("pages/hubs/h-mid.md").contains("- 2026-01-01 a\n- 2099-01-02 추가2\n\n## 관련");
    let before = rd("pages/hubs/h-mid.md");
    let rej = [vec!["h-mid", ""], vec!["h-mid", "a\nb"], vec!["h-mid", "a\u{2028}b"], vec!["h-mid", "[[no-page]]"], vec!["h-mid", "x", "--summary"], vec!["h-mid", "x", "--summary", "a\nb"], vec!["h-mid", "a", "b"]];
    let mut r3 = true;
    for a in &rej { r3 &= run(a)? != 0; }
    r3 &= rd("pages/hubs/h-mid.md") == before;
    let r4 = run(&["h-mid", "`[[no-page]]` 코드 안"])? == 0;
    page("pages/hubs/h-noup.md", "u", Some("\"[[hub-a]]\""), None, "## 이력\n- 2026-01-01 a", vec![("type".into(), "hub".into()), ("status".into(), "active".into())])?;
    r3 &= run(&["h-mid", "a <!-- b"])? != 0;
    let r5 = run(&["h-last-history", "x"])? != 0 && run(&["h-none", "x"])? != 0 && run(&["h-noup", "x"])? != 0;
    for (g, n) in [(r1, "hist 마지막 이력 절·updated·summary"), (r2, "hist 중간 이력 절"), (r3, "hist 거부 입력(빈 내용·줄바꿈·없는 링크·요약 값 없음)"), (r4, "hist 코드 안 링크는 검사 안 함"), (r5, "hist 이력 페이지·이력 절 없음·updated 없음 거부")] {
        io.p(&format!("{}  {n}", if g { "통과" } else { "실패" }));
        ok &= g;
    }
    // 6b) 이력 손 편집 알림: 이력 절에 새로 들어온 날짜 줄만, 본문 날짜 줄·기존 줄 재기입은 무시, 오늘 이력인데 updated 옛값이면 알림
    page("pages/hubs/n1.md", "n1", Some("\"[[hub-a]]\""), None, "[[hub-a]]\n## 메모\n- 2026-03-03 본문\n\n## 이력\n- 2026-01-01 a\n- 2026-02-02 손", base("hub", "active"))?;
    page("pages/hubs/n2.md", "n2", Some("\"[[hub-a]]\""), None, "[[hub-a]]\n## 이력\n- 2099-01-02 오늘 손", base("hub", "active"))?;
    page("pages/hubs/hub-a.md", "a", Some("\"[[index]]\""), None, "[[genre-p]] [[h-last]] [[h-mid]] [[h-none]] [[h-noup]] [[n1]] [[n2]]", base("hub", "active"))?;
    let pc = Ctx { root: resolve(&r), wiki: resolve(&w), state: td.join("st"), skill: ctx.skill.clone(), script: ctx.script.clone(), seed: ctx.seed.clone(), today: "2099-01-02".into(), today_days: ctx.today_days, env_root: true }; // 훅은 경로를 실제 경로로 바꿔 비교한다
    let post = |stem: &str, old: &str, new: &str| -> R<String> {
        let mut d = Map::new();
        d.insert("tool_name".into(), Value::String("Edit".into()));
        d.insert("tool_input".into(), serde_json::json!({"file_path": w.join(format!("pages/hubs/{stem}.md")).to_string_lossy(), "old_string": old, "new_string": new}));
        let mut o = Io::default();
        hook_post(&pc, &d, &mut o)?;
        Ok(o.out)
    };
    let hn = "손으로 넣지 않고";
    let n1 = post("n1", "- 2026-01-01 a", "- 2026-01-01 a\n- 2026-02-02 손")?.contains(hn)
        && !post("n1", "x", "- 2026-03-03 본문")?.contains(hn)
        && !post("n1", "- 2026-01-01 a", "- 2026-01-01 a")?.contains(hn)
        && !post("n1", "- 2026-02-02 손x", "- 2026-02-02 손")?.contains(hn)
        && post("n2", "x", "- 2099-01-02 오늘 손")?.contains("updated 가");
    io.p(&format!("{}  이력 손 편집 알림(새 이력 줄만·updated 어긋남)", if n1 { "통과" } else { "실패" }));
    ok &= n1;
    // 6c) 셸로 넣은 이력 줄: hist 가 쓴 줄은 빼고 남은 오늘 줄만
    let s1 = shell_hist_pages(&pc, "", 0)? == vec!["n2".to_string()];
    hist_mark(&pc, "n2", "- 2099-01-02 오늘 손");
    let s2 = shell_hist_pages(&pc, "", 0)?.is_empty();
    io.p(&format!("{}  셸 이력 알림(hist 기록 줄 제외)", if s1 && s2 { "통과" } else { "실패" }));
    ok &= s1 && s2;
    // 7) 게임 폴더 훅: 다른 설정 보존, 두 번 실행해도 그대로, JSON 오류 폴더는 건드리지 않음
    let hr = td.join("hk");
    fs::create_dir_all(hr.join("g1/p1/.claude"))?;
    fs::create_dir_all(hr.join("g1/p2/.claude"))?;
    fs::write(hr.join("g1/p1/.claude/settings.json"), "{\"model\": \"x\", \"hooks\": {\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"echo mine\"}]}]}}")?;
    fs::write(hr.join("g1/p2/.claude/settings.json"), "{ 깨짐")?;
    let kc = Ctx { root: hr.clone(), wiki: hr.join(".claude/docs/wiki-game"), state: hr.join(".claude/state"), skill: ctx.skill.clone(), script: ctx.script.clone(), seed: ctx.seed.clone(), today: ctx.today.clone(), today_days: ctx.today_days, env_root: true };
    let a1 = install_hooks(&kc, "g1")?;
    let a2 = install_hooks(&kc, "g1/p1")?;
    let a3 = install_hooks(&kc, "g1/p1")?;
    let a4 = install_hooks(&kc, "g1/p2")?;
    let p1 = read_text(&hr.join("g1/p1/.claude/settings.json"))?;
    let k1 = !a1.is_empty() && hooks_missing(&kc, &hr.join("g1")).map_or(false, |m| m.is_empty());
    fs::create_dir_all(hr.join("g1/p3/.claude"))?;
    fs::write(hr.join("g1/p3/.claude/settings.json"), "{\"hooks\": {\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"/old/wiki-game hook-stop\"}, {\"type\": \"command\", \"command\": \"echo keep\"}]}]}}")?;
    let _ = install_hooks(&kc, "g1/p3")?;
    let p3 = read_text(&hr.join("g1/p3/.claude/settings.json"))?;
    let k4 = !p3.contains("/old/wiki-game") && p3.contains("echo keep") && p3.matches("hook-stop").count() == 1 && install_hooks(&kc, "..")?.starts_with("건너뜀") && install_hooks(&kc, "g1/../..")?.starts_with("건너뜀") && !td.join(".claude").exists();
    let k2 = !a2.is_empty() && a3.is_empty() && p1.contains("\"model\": \"x\"") && p1.contains("echo mine") && p1.matches("hook-stop").count() == 1 && p1.contains(POST_MATCHER);
    let k3 = a4.starts_with("건너뜀") && read_text(&hr.join("g1/p2/.claude/settings.json"))? == "{ 깨짐";
    for (g, n) in [(k1, "훅 새로 넣기"), (k2, "훅 덧붙이기: 기존 설정·훅 보존, 두 번째는 그대로"), (k3, "훅: JSON 오류 파일은 건드리지 않음"), (k4, "훅: 옛 경로 교체(다른 훅 보존)·루트 밖 경로 거부")] {
        io.p(&format!("{}  {n}", if g { "통과" } else { "실패" }));
        ok &= g;
    }
    let g1 = goal_count("## 목표\n- [ ] (목표 항목, 끝나면 [x])\n  - [ ] 하위\n\n## 다음 할 일\n- [ ] 남의 절\n") == None;
    let g2 = goal_count("## 지금 상태\n0. a\n\n## 목표\n- [x] 스테이지 1\n- [ ] 스테이지 2\n* [X] 보스\n- [ ] \n\n## 다음 할 일\n- [ ] x\n") == Some((2, 3));
    for (g, n) in [(g1, "목표: 템플릿 자리 줄·하위 항목·다른 절은 세지 않음"), (g2, "목표: 끝난 2/전체 3")] {
        io.p(&format!("{}  {n}", if g { "통과" } else { "실패" }));
        ok &= g;
    }
    // 8) 멈춤 표시·반복 실수 표
    let t = ctx.today_days;
    let iso = |d: i64| { let (y, m, dd) = civil_from_days(d); format!("{y:04}-{m:02}-{dd:02}") };
    let s1 = stale_age(t, "active", &iso(t - 7)).is_none() && stale_age(t, "active", &iso(t - 8)) == Some(8) && stale_age(t, "done", &iso(t - 30)).is_none() && stale_age(t, "active", "엉터리").is_none();
    fresh()?;
    normal()?;
    let (pg, _) = load_pages(&w)?;
    fs::write(r.join("guard.sh"), "x")?;
    fs::write(r.join("limits.md"), "- m-doc: 검사 못 함")?;
    let tsv = "id\tmistake\tcount\tguard\tevidence\nm-ok\ta\t3\tguard.sh\t[[hub-a]]\nm-none\tb\t2\t\t\nm-once\tc\t1\t\t\nm-path\td\t2\tno/such.sh\t[[gone]]\nm-doc\te\t2\t검사 불가: limits.md\t\nm-doc2\tf\t2\t검사 불가: limits.md\t\n";
    let rw = recurring_warns(&r, &pg, tsv);
    let has = |id: &str| rw.iter().any(|x| x.contains(&format!(" {id}:")));
    let s2 = !has("m-ok") && has("m-none") && !has("m-once") && rw.iter().filter(|x| x.contains(" m-path:")).count() == 2 && !has("m-doc") && has("m-doc2");
    for (g, n) in [(s1, "멈춤: active 이고 7일 초과만"), (s2, "반복 실수: 2회 이상 guard 필수·경로·검사 불가 파일·근거 페이지")] {
        io.p(&format!("{}  {n}", if g { "통과" } else { "실패" }));
        ok &= g;
    }
    io.p(&format!("selftest: {}", if ok { "통과" } else { "실패" }));
    Ok(if ok { 0 } else { 1 })
}

fn print_doc(io: &mut Io) {
    io.out.push_str(DOC);
    io.out.push('\n');
}

fn run_hook(ctx: &Ctx, c: &str, io: &mut Io) -> R<i32> {
    let data = hook_input()?;
    let mut hio = Io::default();
    let rc = match c {
        "hook-session" => hook_session(ctx, &data, &mut hio)?,
        "hook-prompt" => hook_prompt(ctx, &data, &mut hio)?,
        "hook-post" => hook_post(ctx, &data, &mut hio)?,
        "hook-pre" => hook_pre(ctx, &data)?,
        "hook-stop" => hook_stop(ctx, &data, &mut hio)?,
        _ => return Err(format!("'{c}'").into()),
    };
    io.out.push_str(&hio.out);
    io.err.push_str(&hio.err);
    let why = match c {
        "hook-session" => "세션 시작 안내(현재 폴더 재개점·목표 잔여·최근 기록·남은 오류)",
        "hook-prompt" => "질문 속 이름과 맞는 페이지 안내",
        "hook-post" => "방금 고친 위키 페이지의 검사 결과",
        _ => {
            if rc == 2 {
                "종료 차단 사유"
            } else {
                "종료 알림"
            }
        }
    };
    if c != "hook-stop" || rc == 2 {
        usage_rec(ctx, &sess_id(&data), c, if rc == 2 { &hio.err } else { &hio.out }, why);
    }
    if c == "hook-session" && wiki_on(ctx, &data_cwd(&data)) {
        let sec = claude_md_wiki_section(ctx);
        usage_rec(ctx, &sess_id(&data), "claude-md", &sec, "CLAUDE.md 위키 절(세션마다 고정으로 실림)");
    }
    Ok(rc)
}

fn real_main(io: &mut Io) -> i32 {
    let ctx = Ctx::new();
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.is_empty() {
        print_doc(io);
        return 0;
    }
    let c = a[0].as_str();
    if c.starts_with("hook-") {
        if ctx.held() {
            return 0;
        }
        return match run_hook(&ctx, c, io) {
            Ok(rc) => rc,
            Err(e) => {
                io.out.clear();
                io.err.clear();
                io.err.push_str(&format!("wiki-game {c} 오류: {e}\n"));
                0
            }
        };
    }
    if ["new", "log", "init", "ack", "reseal", "archive", "hist", "hooks"].contains(&c) && ctx.held() {
        io.p("보류 중: ACTIVE=false 이면 위키에 쓰지 않는다 (src/main.rs 의 ACTIVE, 시험은 WIKI_GAME_ROOT)");
        return 1;
    }
    let rest = &a[1..];
    let res: R<i32> = (|| match c {
        "search" => {
            let q = rest.join(" ");
            let hits = search(&ctx, &q, 8, true, 1, &[], &HashSet::new(), false)?;
            // 원본(raw)은 페이지로 옮기기 전 자료라 결과가 있어도 함께 본다. 결과가 없으면 작업 기록(log)까지 본다.
            let extra = search_fallback(&ctx, &q, hits.is_empty());
            if hits.is_empty() {
                for l in extra {
                    io.p(&l);
                }
                return Ok(0);
            }
            let pages = load_pages(&ctx.wiki)?.0;
            for (i, (sc, p)) in hits.into_iter().enumerate() {
                io.p(&format!("{:>3}  {}", sc, fmt_hit(&p)));
                if i < 3 {
                    for l in hit_extras(&ctx, &pages, &p) {
                        io.p(&l);
                    }
                }
            }
            for l in extra {
                io.p(&l);
            }
            Ok(0)
        }
        "lint" => {
            let (errs, warns, pages) = lint_default(&ctx)?;
            for e in &errs {
                io.p(&format!("오류  {e}"));
            }
            if a.iter().any(|x| x == "--all") {
                for w in &warns {
                    io.p(&format!("경고  {w}"));
                }
            }
            io.p(&format!("페이지 {} · 오류 {} · 경고 {}", pages.len(), errs.len(), warns.len()));
            if errs.is_empty() && !ctx.held() {
                seal_log(&ctx)?;
            }
            Ok(if errs.is_empty() { 0 } else { 1 })
        }
        "tree" => cmd_tree(&ctx, io),
        "new" => { let _lk = wiki_lock(&ctx)?; cmd_new(&ctx, rest, io) }
        "log" => { let _lk = wiki_lock(&ctx)?; cmd_log(&ctx, rest, io) }
        "reseal" => { let _lk = wiki_lock(&ctx)?; cmd_reseal(&ctx, rest, io) }
        "archive" => { let _lk = wiki_lock(&ctx)?; cmd_archive(&ctx, rest, io) }
        "hist" => { let _lk = wiki_lock(&ctx)?; cmd_hist(&ctx, rest, io) }
        "ack" => cmd_ack(&ctx, rest, io),
        "hooks" => cmd_hooks(&ctx, io),
        "init" => cmd_init(&ctx, io),
        "selftest" => cmd_selftest(&ctx, io),
        "usage" => cmd_usage(&ctx, rest, io),
        "eval" => cmd_eval(&ctx, io),
        _ => {
            print_doc(io);
            Ok(2)
        }
    })();
    match res {
        Ok(rc) => rc,
        Err(e) => {
            io.err.push_str(&format!("wiki-game: 오류: {e}\n"));
            1
        }
    }
}

fn main() {
    let mut io = Io::default();
    let rc = real_main(&mut io);
    let _ = std::io::stdout().write_all(io.out.as_bytes());
    let _ = std::io::stderr().write_all(io.err.as_bytes());
    let _ = std::io::stdout().flush();
    std::process::exit(rc);
}

// ---- 컨텍스트 인계 경고 ----
/// 마지막 compact_boundary 이후 마지막 assistant usage 합(토큰)과 그 응답의 모델 이름. 파일 끝에서 청크 단위로 거슬러 읽는다.
fn ctx_tokens(transcript: &str) -> Option<(u64, String)> {
    use std::io::{Seek, SeekFrom};
    // 일반 파일만 받는다(FIFO·장치 파일은 열기 전에 거른다). 끝부분 최대 3MB 만 본다.
    if !fs::metadata(transcript).ok()?.is_file() {
        return None;
    }
    let mut f = fs::File::open(transcript).ok()?;
    let md = f.metadata().ok()?;
    if !md.is_file() {
        return None;
    }
    let size = md.len();
    let min_start = size.saturating_sub(3_000_000);
    let mut end = size;
    let mut tail: Vec<u8> = Vec::new(); // end 위치부터 이미 읽은 뒤쪽 조각(줄 중간에서 시작할 수 있음)
    const CH: u64 = 1 << 20;
    loop {
        let start = end.saturating_sub(CH).max(min_start);
        let mut buf = vec![0u8; (end - start) as usize];
        f.seek(SeekFrom::Start(start)).ok()?;
        f.read_exact(&mut buf).ok()?;
        buf.extend_from_slice(&tail);
        let (lines_part, rest): (&[u8], Vec<u8>) = if start == 0 {
            (&buf[..], Vec::new())
        } else {
            match buf.iter().position(|&b| b == b'\n') {
                Some(i) => (&buf[i + 1..], buf[..=i].to_vec()),
                None => (&buf[..0], buf.clone()),
            }
        };
        let text = String::from_utf8_lossy(lines_part).to_string();
        for l in text.lines().rev() {
            let l = l.trim();
            if l.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
            if v.get("isSidechain").and_then(|x| x.as_bool()).unwrap_or(false) {
                continue;
            }
            if v.get("subtype").and_then(|x| x.as_str()) == Some("compact_boundary") {
                return Some((0, String::new()));
            }
            if v.get("type").and_then(|x| x.as_str()) == Some("assistant") {
                let u = v.pointer("/message/usage");
                let g = |k: &str| u.and_then(|u| u.get(k)).and_then(|x| x.as_u64()).unwrap_or(0);
                let n = g("input_tokens") + g("cache_read_input_tokens") + g("cache_creation_input_tokens");
                if n > 0 {
                    let m = v.pointer("/message/model").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    return Some((n, m));
                }
            }
        }
        if start == 0 || start <= min_start {
            return None;
        }
        // 줄 앞쪽 조각은 다음 청크와 이어 붙인다.
        tail = rest;
        end = start;
    }
}

/// 모델 이름으로 컨텍스트 창 크기를 정한다. 1M 표시가 있거나 아래 목록의 접두사로 시작하면 100만, 그 밖(옛 모델·모름)은 20만. 모델이 바뀌면 목록을 고친다.
fn model_window(model: &str) -> u64 {
    let m = model.to_ascii_lowercase();
    let five = ["claude-opus-5", "claude-sonnet-5"].iter().any(|p| m.starts_with(p));
    if m.contains("[1m]") || m.ends_with("-1m") || five {
        1_000_000
    } else {
        200_000
    }
}

/// 사용률(%) — 변환 실패면 None. 창 크기는 모델로 판단한다(상태 줄과 맞춤).
fn ctx_pct(data: &Map<String, Value>) -> Option<u64> {
    let tp = vstr(data, "transcript_path");
    if tp.is_empty() {
        return None;
    }
    let (tok, model) = ctx_tokens(tp)?;
    let win = model_window(&model);
    Some(tok * 100 / win)
}

fn handoff_threshold() -> u64 {
    std::env::var("WIKI_HANDOFF_PCT").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(30)
}

fn handoff_msg(pct: u64) -> String {
    format!("[인계 경고] 컨텍스트 {pct}% — 진행 중 프로젝트 위키 페이지의 '지금 상태'·'다음 할 일'(다음 세션 첫 안건)과 log 를 갱신한 뒤, 사용자에게 /clear 를 요청한다.")
}

fn hook_post(ctx: &Ctx, data: &Map<String, Value>, io: &mut Io) -> R<i32> {
    let r = hook_post_inner(ctx, data, io)?;
    if !io.out.is_empty() || !wiki_on(ctx, &data_cwd(data)) {
        return Ok(r);
    }
    let sid = sess_id(data);
    if sid.is_empty() {
        return Ok(r);
    }
    if let Some(pct) = ctx_pct(data) {
        if pct >= handoff_threshold() {
            let band = (pct / 5) as i64;
            let last = sess_read(ctx, &sid).get("handoff_band").and_then(|v| v.as_i64()).unwrap_or(-1);
            if band > last {
                with_sess(ctx, &sid, |st| { st.insert("handoff_band".into(), Value::from(band)); })?;
                io.p(&format!("{{\"hookSpecificOutput\": {{\"hookEventName\": \"PostToolUse\", \"additionalContext\": {}}}}}", jstr(&handoff_msg(pct))));
            }
        }
    }
    Ok(r)
}
