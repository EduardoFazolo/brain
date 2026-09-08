// brain — local plain-file knowledge store for agents and humans.
// Zero dependencies. Storage is markdown files in category folders.
//
// Time is first-class: every entry carries created/updated timestamps,
// ages are shown everywhere, recency boosts search ranking, and every
// destructive write snapshots the old version into .trash/ for history/restore.
//
// Scopes:
//   global : ~/.brain (override with BRAIN_HOME)
//   local  : <repo-root>/<local-dir> (default ".brain", configurable, git-ignored)

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::exit;
use std::time::{SystemTime, UNIX_EPOCH};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_CATEGORIES: [&str; 5] = ["memories", "skills", "apis", "knowledge", "mcps"];
const TRASH_KEEP: usize = 10;

fn die(msg: &str) -> ! {
    eprintln!("brain: {msg}");
    exit(1);
}

// ---------------------------------------------------------------- options

struct Opts {
    positionals: Vec<String>,
    global: bool,
    local: bool,
    json: bool,
    help: bool,
    version: bool,
    file: Option<String>,
    desc: Option<String>,
    tags: Vec<String>,
    category: Option<String>,
    limit: usize,
    scan: bool,
    all: bool,
    sync: bool,
    paths: bool,
    at: Option<String>,
}

fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        positionals: vec![],
        global: false,
        local: false,
        json: false,
        help: false,
        version: false,
        file: None,
        desc: None,
        tags: vec![],
        category: None,
        limit: 10,
        scan: false,
        all: false,
        sync: false,
        paths: false,
        at: None,
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--" => {
                o.positionals.extend(args[i + 1..].iter().cloned());
                break;
            }
            "--global" | "-g" => o.global = true,
            "--local" | "-l" => o.local = true,
            "--json" | "-j" => o.json = true,
            "--help" | "-h" => o.help = true,
            "--version" | "-V" => o.version = true,
            "--scan" | "--rescan" => o.scan = true,
            "--all" | "-a" => o.all = true,
            "--sync" => o.sync = true,
            "--paths" | "-p" => o.paths = true,
            "--at" => {
                i += 1;
                o.at = Some(args.get(i).ok_or("--at needs a path")?.clone());
            }
            "--file" | "-f" => {
                i += 1;
                o.file = Some(args.get(i).ok_or("--file needs a value")?.clone());
            }
            "--desc" | "-d" => {
                i += 1;
                o.desc = Some(args.get(i).ok_or("--desc needs a value")?.clone());
            }
            "--tags" | "-t" => {
                i += 1;
                o.tags = args
                    .get(i)
                    .ok_or("--tags needs a value")?
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "--category" | "-c" => {
                i += 1;
                o.category = Some(args.get(i).ok_or("--category needs a value")?.clone());
            }
            "--limit" | "-n" => {
                i += 1;
                o.limit = args
                    .get(i)
                    .ok_or("--limit needs a value")?
                    .parse()
                    .map_err(|_| "--limit must be a number".to_string())?;
            }
            _ => {
                // unknown flags must not silently become names/content
                // real flags have no whitespace; quoted content like "-5 degrees" passes
                if a.starts_with('-')
                    && a.len() > 1
                    && !a.contains(char::is_whitespace)
                    && a.parse::<f64>().is_err()
                {
                    return Err(format!(
                        "unknown flag '{a}' — pass `--` first if it is literal content"
                    ));
                }
                o.positionals.push(args[i].clone());
            }
        }
        i += 1;
    }
    Ok(o)
}

// ---------------------------------------------------------------- time

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn mtime_unix(p: &Path) -> u64 {
    fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// Howard Hinnant's civil-date algorithms (public domain).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn iso_format(ts: u64) -> String {
    let days = (ts / 86400) as i64;
    let rem = ts % 86400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn iso_parse(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.len() < 10 {
        return None;
    }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let m: u32 = s.get(5..7)?.parse().ok()?;
    let d: u32 = s.get(8..10)?.parse().ok()?;
    let (hh, mm, ss): (u64, u64, u64) = if s.len() >= 19 {
        (
            s.get(11..13)?.parse().ok()?,
            s.get(14..16)?.parse().ok()?,
            s.get(17..19)?.parse().ok()?,
        )
    } else {
        (0, 0, 0)
    };
    let days = days_from_civil(y, m, d);
    if days < 0 || m == 0 || m > 12 || d == 0 || d > 31 || hh > 23 || mm > 59 || ss > 59 {
        return None;
    }
    Some(days as u64 * 86400 + hh * 3600 + mm * 60 + ss)
}

fn age_str(now: u64, then: u64) -> String {
    if then == 0 {
        return "?".to_string();
    }
    if then >= now {
        return "now".to_string();
    }
    let d = now - then;
    if d < 60 {
        "now".to_string()
    } else if d < 3600 {
        format!("{}m", d / 60)
    } else if d < 86400 {
        format!("{}h", d / 3600)
    } else if d < 604800 {
        format!("{}d", d / 86400)
    } else if d < 5_184_000 {
        format!("{}w", d / 604800)
    } else if d < 63_072_000 {
        format!("{}mo", d / 2_592_000)
    } else {
        format!("{}y", d / 31_536_000)
    }
}

fn recency_bonus(now: u64, updated: u64) -> u32 {
    if updated == 0 || updated > now {
        return 0;
    }
    let d = now - updated;
    if d <= 86400 {
        6
    } else if d <= 604800 {
        4
    } else if d <= 2_592_000 {
        2
    } else if d <= 15_552_000 {
        1
    } else {
        0
    }
}

// ---------------------------------------------------------------- paths & config

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| die("cannot determine home directory"))
}

fn global_root() -> PathBuf {
    if let Some(p) = env::var_os("BRAIN_HOME") {
        return PathBuf::from(p);
    }
    home_dir().join(".brain")
}

fn config_path() -> PathBuf {
    global_root().join("config")
}

fn config_get(key: &str) -> Option<String> {
    let s = fs::read_to_string(config_path()).ok()?;
    for line in s.lines() {
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == key {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

fn config_set(key: &str, val: &str) {
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let cur = fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = cur
        .lines()
        .filter(|l| l.split_once('=').map(|(k, _)| k.trim() != key).unwrap_or(true))
        .map(String::from)
        .collect();
    lines.push(format!("{key}={val}"));
    let joined = lines.join("\n") + "\n";
    fs::write(&path, joined).unwrap_or_else(|e| die(&format!("cannot write config: {e}")));
}

fn local_dir_name() -> String {
    config_get("local-dir").unwrap_or_else(|| ".brain".to_string())
}

fn find_git_root() -> Option<PathBuf> {
    let mut d = env::current_dir().ok()?;
    loop {
        if d.join(".git").exists() {
            return Some(d);
        }
        if !d.pop() {
            return None;
        }
    }
}

fn find_local_brain() -> Option<PathBuf> {
    let name = local_dir_name();
    let global = global_root();
    let mut d = env::current_dir().ok()?;
    loop {
        let candidate = d.join(&name);
        if candidate.is_dir() && candidate != global {
            return Some(candidate);
        }
        if !d.pop() {
            return None;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Local,
    Global,
}

impl Scope {
    fn label(self) -> &'static str {
        match self {
            Scope::Local => "local",
            Scope::Global => "global",
        }
    }
}

/// Readable scopes in priority order: local first (wins), then global.
fn read_scopes() -> Vec<(Scope, PathBuf)> {
    let mut v = vec![];
    if let Some(l) = find_local_brain() {
        v.push((Scope::Local, l));
    }
    let g = global_root();
    if g.is_dir() {
        v.push((Scope::Global, g));
    }
    v
}

fn scopes_filtered(o: &Opts) -> Vec<(Scope, PathBuf)> {
    read_scopes()
        .into_iter()
        .filter(|(s, _)| {
            (!o.global || *s == Scope::Global) && (!o.local || *s == Scope::Local)
        })
        .collect()
}

fn resolve_write(o: &Opts) -> (Scope, PathBuf) {
    if o.global {
        let r = global_root();
        fs::create_dir_all(&r).unwrap_or_else(|e| die(&format!("cannot create {}: {e}", r.display())));
        return (Scope::Global, r);
    }
    if let Some(l) = find_local_brain() {
        return (Scope::Local, l);
    }
    if o.local {
        die("no local brain found — run `brain init` in the project first");
    }
    let r = global_root();
    fs::create_dir_all(&r).unwrap_or_else(|e| die(&format!("cannot create {}: {e}", r.display())));
    (Scope::Global, r)
}

// ---------------------------------------------------------------- entries

struct Front {
    desc: String,
    tags: Vec<String>,
    created: Option<u64>,
    updated: Option<u64>,
    body: String,
}

struct Entry {
    scope: Scope,
    category: String,
    name: String,
    path: PathBuf,
    desc: String,
    tags: Vec<String>,
    created: u64, // 0 = unknown
    updated: u64, // falls back to file mtime
    body: String,
}

fn parse_front(content: &str) -> Front {
    let empty = |body: &str| Front {
        desc: String::new(),
        tags: vec![],
        created: None,
        updated: None,
        body: body.to_string(),
    };
    let mut lines = content.lines();
    if lines.next().map(|l| l.trim_end()) != Some("---") {
        return empty(content);
    }
    let mut f = empty("");
    let mut consumed = 1usize;
    let mut closed = false;
    for line in lines {
        consumed += 1;
        let lt = line.trim_end();
        if lt == "---" {
            closed = true;
            break;
        }
        if let Some(v) = lt.strip_prefix("description:") {
            f.desc = v.trim().to_string();
        } else if let Some(v) = lt.strip_prefix("tags:") {
            f.tags = v
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        } else if let Some(v) = lt.strip_prefix("created:") {
            f.created = iso_parse(v);
        } else if let Some(v) = lt.strip_prefix("updated:") {
            f.updated = iso_parse(v);
        }
    }
    if !closed {
        return empty(content);
    }
    let body: String = content.lines().skip(consumed).collect::<Vec<_>>().join("\n");
    f.body = body.trim_start_matches('\n').to_string();
    f
}

fn subcategories(root: &Path) -> Vec<(String, PathBuf)> {
    let mut v = vec![];
    if let Ok(rd) = fs::read_dir(root) {
        for d in rd.flatten() {
            let p = d.path();
            let n = d.file_name().to_string_lossy().to_string();
            if p.is_dir() && !n.starts_with('.') {
                v.push((n, p));
            }
        }
    }
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn md_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|d| d.path())
                .filter(|p| p.extension().map(|e| e == "md").unwrap_or(false))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

fn load_entry(scope: Scope, category: &str, path: PathBuf) -> Option<Entry> {
    let raw = fs::read_to_string(&path).ok()?;
    let f = parse_front(&raw);
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string())?;
    let updated = f.updated.unwrap_or_else(|| mtime_unix(&path));
    Some(Entry {
        scope,
        category: category.to_string(),
        name,
        path,
        desc: f.desc,
        tags: f.tags,
        created: f.created.unwrap_or(0),
        updated,
        body: f.body,
    })
}

fn collect_entries(category: Option<&str>) -> Vec<Entry> {
    let mut out = Vec::new();
    for (scope, root) in read_scopes() {
        let cat_dirs: Vec<(String, PathBuf)> = match category {
            Some(c) => vec![(c.to_string(), root.join(c))],
            None => subcategories(&root),
        };
        for (cat, dir) in cat_dirs {
            if !dir.is_dir() {
                continue;
            }
            for path in md_files(&dir) {
                if let Some(e) = load_entry(scope, &cat, path) {
                    out.push(e);
                }
            }
        }
    }
    out
}

fn all_category_names() -> Vec<String> {
    let mut set: Vec<String> = DEFAULT_CATEGORIES.iter().map(|s| s.to_string()).collect();
    for (_, root) in read_scopes() {
        for (n, _) in subcategories(&root) {
            if !set.contains(&n) {
                set.push(n);
            }
        }
    }
    set
}

// ---------------------------------------------------------------- text helpers

fn slugify(s: &str) -> String {
    let mut out = String::new();
    for ch in s.to_lowercase().chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
        } else if matches!(ch, ' ' | '-' | '_' | '/' | '.' | ':') && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn auto_name(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().take(6).collect();
    let s = slugify(&words.join(" "));
    let s: String = s.chars().take(48).collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        "memory".to_string()
    } else {
        s
    }
}

fn first_line_trunc(s: &str, max: usize) -> String {
    let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max {
        out.push('…');
    }
    out
}

fn tokens(args: &[String]) -> Vec<String> {
    args.join(" ")
        .to_lowercase()
        .split_whitespace()
        .map(String::from)
        .collect()
}

fn stdin_content() -> Option<String> {
    if io::stdin().is_terminal() {
        return None;
    }
    let mut s = String::new();
    io::stdin().read_to_string(&mut s).ok()?;
    if s.trim().is_empty() {
        None
    } else {
        Some(s)
    }
}

// ---------------------------------------------------------------- json

fn jstr(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn entry_json(e: &Entry, now: u64, score: Option<u32>, with_body: bool) -> String {
    let mut fields = vec![
        format!("\"scope\":{}", jstr(e.scope.label())),
        format!("\"category\":{}", jstr(&e.category)),
        format!("\"name\":{}", jstr(&e.name)),
        format!("\"description\":{}", jstr(&e.desc)),
        format!(
            "\"tags\":[{}]",
            e.tags.iter().map(|t| jstr(t)).collect::<Vec<_>>().join(",")
        ),
        format!(
            "\"created\":{}",
            if e.created > 0 { jstr(&iso_format(e.created)) } else { "null".to_string() }
        ),
        format!(
            "\"updated\":{}",
            if e.updated > 0 { jstr(&iso_format(e.updated)) } else { "null".to_string() }
        ),
        format!("\"age\":{}", jstr(&age_str(now, e.updated))),
        format!("\"path\":{}", jstr(&e.path.to_string_lossy())),
    ];
    if let Some(s) = score {
        fields.push(format!("\"score\":{s}"));
    }
    if with_body {
        fields.push(format!("\"body\":{}", jstr(&e.body)));
    }
    format!("{{{}}}", fields.join(","))
}

// ---------------------------------------------------------------- trash (history)

struct Version {
    ts: u64,
    path: PathBuf,
}

fn versions_for(root: &Path, category: &str, name: &str) -> Vec<Version> {
    let dir = root.join(".trash").join(category);
    let prefix = format!("{name}.");
    let mut v = vec![];
    if let Ok(rd) = fs::read_dir(&dir) {
        for e in rd.flatten() {
            let f = e.file_name().to_string_lossy().to_string();
            if let Some(rest) = f.strip_prefix(&prefix) {
                if let Some(tss) = rest.strip_suffix(".md") {
                    if let Ok(ts) = tss.parse::<u64>() {
                        v.push(Version { ts, path: e.path() });
                    }
                }
            }
        }
    }
    v.sort_by(|a, b| b.ts.cmp(&a.ts));
    v
}

/// Snapshot the live file into .trash before it is overwritten or removed.
fn backup_to_trash(root: &Path, category: &str, name: &str, live: &Path) {
    let dir = root.join(".trash").join(category);
    fs::create_dir_all(&dir).unwrap_or_else(|e| die(&format!("cannot create trash: {e}")));
    // bump ts on collision so two snapshots in the same second both survive
    let mut ts = now_unix();
    let mut dest = dir.join(format!("{name}.{ts}.md"));
    while dest.exists() {
        ts += 1;
        dest = dir.join(format!("{name}.{ts}.md"));
    }
    fs::copy(live, &dest).unwrap_or_else(|e| die(&format!("cannot backup entry: {e}")));
    for old in versions_for(root, category, name).iter().skip(TRASH_KEEP) {
        let _ = fs::remove_file(&old.path);
    }
}

// ---------------------------------------------------------------- write

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let mut p = dir.join(format!("{name}.md"));
    let mut i = 2;
    while p.exists() {
        p = dir.join(format!("{name}-{i}.md"));
        i += 1;
    }
    p
}

fn write_entry(
    root: &Path,
    scope: Scope,
    category: &str,
    name: &str,
    content: &str,
    desc: &str,
    tags: &[String],
    unique: bool,
) {
    let dir = root.join(category);
    fs::create_dir_all(&dir).unwrap_or_else(|e| die(&format!("cannot create {}: {e}", dir.display())));
    let path = if unique {
        unique_path(&dir, name)
    } else {
        dir.join(format!("{name}.md"))
    };
    let final_name = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();

    let now = now_unix();
    let mut created = now;
    let mut desc = desc.to_string();
    let mut tags = tags.to_vec();
    let existed = path.exists();
    if existed {
        if let Ok(old_raw) = fs::read_to_string(&path) {
            let old = parse_front(&old_raw);
            created = old.created.unwrap_or_else(|| {
                let m = mtime_unix(&path);
                if m > 0 { m } else { now }
            });
            // inherit metadata not re-specified, so updates don't erase it
            if desc.is_empty() {
                desc = old.desc;
            }
            if tags.is_empty() {
                tags = old.tags;
            }
        }
        backup_to_trash(root, category, &final_name, &path);
    }

    let mut out = String::from("---\n");
    if !desc.is_empty() {
        out.push_str(&format!("description: {desc}\n"));
    }
    if !tags.is_empty() {
        out.push_str(&format!("tags: {}\n", tags.join(", ")));
    }
    out.push_str(&format!("created: {}\n", iso_format(created)));
    out.push_str(&format!("updated: {}\n", iso_format(now)));
    out.push_str("---\n\n");
    out.push_str(content.trim_end());
    out.push('\n');
    fs::write(&path, out).unwrap_or_else(|e| die(&format!("cannot write {}: {e}", path.display())));
    println!(
        "{} [{}] {}/{}",
        if existed { "updated (previous version kept — `brain history`)" } else { "saved" },
        scope.label(),
        category,
        final_name
    );
}

// ---------------------------------------------------------------- search

fn score_entry(e: &Entry, terms: &[String], now: u64) -> u32 {
    let name = e.name.to_lowercase();
    let cat = e.category.to_lowercase();
    let desc = e.desc.to_lowercase();
    let body = e.body.to_lowercase();
    let mut total = 0u32;
    let mut hits = 0usize;
    for t in terms {
        let mut s = 0u32;
        if name.contains(t.as_str()) {
            s += 10;
        }
        if cat.contains(t.as_str()) {
            s += 3;
        }
        if e.tags.iter().any(|tag| tag.to_lowercase().contains(t.as_str())) {
            s += 6;
        }
        if desc.contains(t.as_str()) {
            s += 5;
        }
        s += (body.matches(t.as_str()).count().min(5) as u32) * 2;
        if s > 0 {
            hits += 1;
        }
        total += s;
    }
    if hits == 0 {
        return 0;
    }
    if hits == terms.len() {
        total += 10;
    }
    if e.scope == Scope::Local {
        total += 1;
    }
    total + recency_bonus(now, e.updated)
}

fn snippet(e: &Entry, terms: &[String]) -> String {
    for line in e.body.lines() {
        let l = line.to_lowercase();
        if terms.iter().any(|t| l.contains(t.as_str())) {
            let t = line.trim();
            let mut s: String = t.chars().take(140).collect();
            if t.chars().count() > 140 {
                s.push('…');
            }
            return s;
        }
    }
    String::new()
}

fn print_hit(e: &Entry, now: u64) {
    if e.desc.is_empty() {
        println!("[{}] {}/{} ({})", e.scope.label(), e.category, e.name, age_str(now, e.updated));
    } else {
        println!(
            "[{}] {}/{} — {} ({})",
            e.scope.label(),
            e.category,
            e.name,
            e.desc,
            age_str(now, e.updated)
        );
    }
}

fn run_search(terms: &[String], category: Option<&str>, limit: usize, json: bool) {
    let now = now_unix();
    let entries = collect_entries(category);
    if entries.is_empty() {
        if json {
            println!("[]");
        } else {
            println!(
                "brain is empty{} — nothing to search. add with `brain add` or `brain remember`.",
                category.map(|c| format!(" in category '{c}'")).unwrap_or_default()
            );
        }
        return;
    }
    let mut scored: Vec<(u32, &Entry)> = entries
        .iter()
        .map(|e| (score_entry(e, terms, now), e))
        .filter(|(s, _)| *s > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.updated.cmp(&a.1.updated)));
    if json {
        let items: Vec<String> = scored
            .iter()
            .take(limit)
            .map(|(s, e)| entry_json(e, now, Some(*s), false))
            .collect();
        println!("[{}]", items.join(","));
        return;
    }
    if scored.is_empty() {
        println!(
            "no matches for '{}'{}",
            terms.join(" "),
            category.map(|c| format!(" in {c}/")).unwrap_or_default()
        );
        return;
    }
    for (_, e) in scored.iter().take(limit) {
        print_hit(e, now);
        let sn = snippet(e, terms);
        if !sn.is_empty() && sn != e.desc {
            println!("    {sn}");
        }
        println!("    → brain get {} {}", e.category, e.name);
    }
    if scored.len() > limit {
        println!("({} more — raise with -n)", scored.len() - limit);
    }
}

// ---------------------------------------------------------------- commands

fn make_brain(root: &Path) {
    for c in DEFAULT_CATEGORIES {
        fs::create_dir_all(root.join(c))
            .unwrap_or_else(|e| die(&format!("cannot create {}: {e}", root.display())));
    }
    let readme = root.join("README.md");
    if !readme.exists() {
        let _ = fs::write(
            &readme,
            "# brain\n\nKnowledge store managed by the `brain` CLI. Run `brain usage` for the manual.\nFolders are categories; entries are markdown files with frontmatter\n(`description:`, `tags:`, `created:`, `updated:`).\n`.trash/` holds previous versions of overwritten/removed entries.\n",
        );
    }
}

fn ensure_gitignore(repo: &Path, name: &str) -> bool {
    let gi = repo.join(".gitignore");
    let cur = fs::read_to_string(&gi).unwrap_or_default();
    let entry = format!("{name}/");
    let has = cur.lines().any(|l| {
        let t = l.trim();
        t == name || t == entry
    });
    if has {
        return false;
    }
    let mut s = cur;
    if !s.is_empty() && !s.ends_with('\n') {
        s.push('\n');
    }
    s.push_str(&entry);
    s.push('\n');
    fs::write(&gi, s).unwrap_or_else(|e| die(&format!("cannot write .gitignore: {e}")));
    true
}

fn cmd_init(o: &Opts) {
    if o.global {
        let root = global_root();
        make_brain(&root);
        println!("global brain ready: {}", root.display());
        return;
    }
    let name = local_dir_name();
    let git_root = find_git_root();
    let base = git_root
        .clone()
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| die("cannot read cwd")));
    let root = base.join(&name);
    make_brain(&root);
    if let Some(g) = git_root {
        if ensure_gitignore(&g, &name) {
            println!("added {name}/ to .gitignore");
        }
    }
    println!("local brain ready: {}", root.display());
}

fn cmd_add(o: &Opts) {
    if o.positionals.len() < 3 {
        die("usage: brain add <category> <name> [content] [--file f] [--desc d] [--tags a,b] [--global]");
    }
    let category = slugify(&o.positionals[1]);
    let name = slugify(&o.positionals[2]);
    if category.is_empty() || name.is_empty() {
        die("category and name must contain letters or digits");
    }
    let content = if let Some(f) = &o.file {
        fs::read_to_string(f).unwrap_or_else(|e| die(&format!("cannot read {f}: {e}")))
    } else if o.positionals.len() > 3 {
        o.positionals[3..].join(" ")
    } else if let Some(s) = stdin_content() {
        s
    } else {
        die("no content — pass it inline, via --file, or pipe stdin")
    };
    let (scope, root) = resolve_write(o);
    write_entry(
        &root,
        scope,
        &category,
        &name,
        &content,
        o.desc.as_deref().unwrap_or(""),
        &o.tags,
        false,
    );
}

fn output_entry(e: &Entry, json: bool) {
    if json {
        println!("{}", entry_json(e, now_unix(), None, true));
        return;
    }
    eprintln!(
        "[{}] {}/{} ({}, updated {})",
        e.scope.label(),
        e.category,
        e.name,
        e.path.display(),
        age_str(now_unix(), e.updated)
    );
    let raw = fs::read_to_string(&e.path)
        .unwrap_or_else(|err| die(&format!("cannot read {}: {err}", e.path.display())));
    print!("{raw}");
}

fn print_entry_fuzzy(cat: Option<&str>, name: &str, json: bool) {
    let entries = collect_entries(cat);
    if entries.is_empty() {
        die("nothing stored yet — run `brain init` / `brain add` first");
    }
    let nl = name.to_lowercase();
    if let Some(e) = entries.iter().find(|e| e.name == nl) {
        output_entry(e, json);
        return;
    }
    let matches: Vec<&Entry> = entries.iter().filter(|e| e.name.contains(&nl)).collect();
    match matches.len() {
        0 => die(&format!(
            "no entry matching '{name}'{} — try `brain search {name}`",
            cat.map(|c| format!(" in {c}/")).unwrap_or_default()
        )),
        1 => output_entry(matches[0], json),
        _ => {
            eprintln!("brain: '{name}' is ambiguous:");
            for e in matches {
                eprintln!("  brain get {} {}", e.category, e.name);
            }
            exit(1);
        }
    }
}

fn cmd_get(o: &Opts) {
    let args = &o.positionals[1..];
    match args.len() {
        1 => print_entry_fuzzy(None, &args[0], o.json),
        2 => print_entry_fuzzy(Some(args[0].as_str()), &args[1], o.json),
        _ => die("usage: brain get [category] <name>"),
    }
}

fn cmd_get_skill(o: &Opts) {
    let name = o
        .positionals
        .get(1)
        .unwrap_or_else(|| die("usage: brain get-skill <name>"));
    print_entry_fuzzy(Some("skills"), name, o.json);
}

fn cmd_rm(o: &Opts) {
    if o.positionals.len() != 3 {
        die("usage: brain rm <category> <name> [--local|--global]");
    }
    let cat = &o.positionals[1];
    let name = &o.positionals[2];
    let entries = collect_entries(Some(cat));
    let mut found: Vec<&Entry> = entries.iter().filter(|e| &e.name == name).collect();
    if o.global {
        found.retain(|e| e.scope == Scope::Global);
    }
    if o.local {
        found.retain(|e| e.scope == Scope::Local);
    }
    match found.len() {
        0 => die(&format!("no entry {cat}/{name}")),
        1 => {
            let e = found[0];
            let root = e
                .path
                .ancestors()
                .nth(2)
                .unwrap_or_else(|| die("bad entry path"));
            backup_to_trash(root, &e.category, &e.name, &e.path);
            fs::remove_file(&e.path)
                .unwrap_or_else(|err| die(&format!("cannot remove {}: {err}", e.path.display())));
            println!(
                "removed [{}] {}/{} (recoverable — `brain restore {} {}`)",
                e.scope.label(),
                e.category,
                e.name,
                e.category,
                e.name
            );
        }
        _ => die(&format!(
            "{cat}/{name} exists in both scopes — pass --local or --global"
        )),
    }
}

fn cmd_history(o: &Opts) {
    if o.positionals.len() != 3 {
        die("usage: brain history <category> <name>");
    }
    let cat = &o.positionals[1];
    let name = &o.positionals[2];
    let now = now_unix();
    let mut any = false;
    for (scope, root) in scopes_filtered(o) {
        let vs = versions_for(&root, cat, name);
        if vs.is_empty() {
            continue;
        }
        any = true;
        let live = root.join(cat).join(format!("{name}.md"));
        println!(
            "[{}] {}/{} — {} saved version(s){}",
            scope.label(),
            cat,
            name,
            vs.len(),
            if live.exists() || cat == "claude-skills" { "" } else { " (entry currently deleted)" }
        );
        for v in &vs {
            let raw = fs::read_to_string(&v.path).unwrap_or_default();
            let f = parse_front(&raw);
            let hint = if f.desc.is_empty() {
                first_line_trunc(&f.body, 60)
            } else {
                f.desc
            };
            println!("  {} ({})  ts={}  {}", iso_format(v.ts), age_str(now, v.ts), v.ts, hint);
        }
        println!("restore: brain restore {cat} {name} [ts]");
    }
    if !any {
        die(&format!("no saved versions for {cat}/{name}"));
    }
}

fn cmd_restore(o: &Opts) {
    if o.positionals.len() < 3 || o.positionals.len() > 4 {
        die("usage: brain restore <category> <name> [ts] [--local|--global]");
    }
    let cat = &o.positionals[1];
    let name = &o.positionals[2];
    let want_ts: Option<u64> = o.positionals.get(3).map(|s| {
        s.parse()
            .unwrap_or_else(|_| die("ts must be the unix timestamp shown by `brain history`"))
    });
    let candidates: Vec<(Scope, PathBuf, Vec<Version>)> = scopes_filtered(o)
        .into_iter()
        .map(|(s, r)| {
            let vs = versions_for(&r, cat, name);
            (s, r, vs)
        })
        .filter(|(_, _, vs)| !vs.is_empty())
        .collect();
    match candidates.len() {
        0 => die(&format!("no saved versions for {cat}/{name}")),
        1 => {}
        _ => die(&format!(
            "{cat}/{name} has versions in both scopes — pass --local or --global"
        )),
    }
    let (scope, root, versions) = &candidates[0];
    let version = match want_ts {
        Some(ts) => versions
            .iter()
            .find(|v| v.ts == ts)
            .unwrap_or_else(|| die(&format!("no version ts={ts} — see `brain history {cat} {name}`"))),
        None => &versions[0],
    };
    let live = root.join(cat).join(format!("{name}.md"));
    if live.exists() {
        backup_to_trash(root, cat, name, &live);
    }
    if let Some(parent) = live.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::copy(&version.path, &live)
        .unwrap_or_else(|e| die(&format!("cannot restore: {e}")));
    println!(
        "restored [{}] {}/{} from {} ({})",
        scope.label(),
        cat,
        name,
        iso_format(version.ts),
        age_str(now_unix(), version.ts)
    );
}

fn list_print(cat: Option<&str>, json: bool) {
    if json {
        let now = now_unix();
        let items: Vec<String> = collect_entries(cat)
            .iter()
            .map(|e| entry_json(e, now, None, false))
            .collect();
        println!("[{}]", items.join(","));
        return;
    }
    let scopes = read_scopes();
    if scopes.is_empty() {
        println!("no brain found — run `brain init` (project) or `brain init --global` (machine)");
        return;
    }
    let now = now_unix();
    for (scope, root) in &scopes {
        println!("[{}] {}", scope.label(), root.display());
        let cats: Vec<(String, PathBuf)> = match cat {
            Some(c) => vec![(c.to_string(), root.join(c))],
            None => subcategories(root),
        };
        for (c, dir) in cats {
            if !dir.is_dir() {
                continue;
            }
            let files = md_files(&dir);
            if files.is_empty() {
                println!("  {c}/ (empty)");
                continue;
            }
            println!("  {c}/");
            for path in files {
                if let Some(e) = load_entry(*scope, &c, path) {
                    let hint = if e.desc.is_empty() {
                        first_line_trunc(&e.body, 80)
                    } else {
                        e.desc.clone()
                    };
                    if hint.is_empty() {
                        println!("    {} ({})", e.name, age_str(now, e.updated));
                    } else {
                        println!("    {} — {} ({})", e.name, hint, age_str(now, e.updated));
                    }
                }
            }
        }
        println!();
    }
}

fn cmd_list(o: &Opts) {
    list_print(o.positionals.get(1).map(|s| s.as_str()), o.json);
}

fn print_recent(cat: Option<&str>, limit: usize, json: bool) {
    let now = now_unix();
    let mut entries = collect_entries(cat);
    entries.sort_by(|a, b| b.updated.cmp(&a.updated));
    if json {
        let items: Vec<String> = entries
            .iter()
            .take(limit)
            .map(|e| entry_json(e, now, None, false))
            .collect();
        println!("[{}]", items.join(","));
        return;
    }
    if entries.is_empty() {
        println!("nothing stored yet");
        return;
    }
    for e in entries.iter().take(limit) {
        print_hit(e, now);
        println!("    → brain get {} {}", e.category, e.name);
    }
}

fn cmd_recent(o: &Opts) {
    print_recent(o.positionals.get(1).map(|s| s.as_str()), o.limit, o.json);
}

fn cmd_search(o: &Opts) {
    let terms = tokens(&o.positionals[1..]);
    if terms.is_empty() {
        die("usage: brain search <terms> [--category c] [-n N] [--json]");
    }
    run_search(&terms, o.category.as_deref(), o.limit, o.json);
}

fn cmd_remember(o: &Opts, skip: usize) {
    let args = &o.positionals[skip..];
    let stdin = stdin_content();
    // auto = name derived from content → uniquify instead of overwriting
    let (name, content, auto) = if args.is_empty() {
        match stdin {
            Some(s) => (auto_name(&s), s, true),
            None => die("nothing to remember — pass text or pipe stdin"),
        }
    } else if args.len() == 1 {
        match stdin {
            Some(s) => (slugify(&args[0]), s, false),
            None => (auto_name(&args[0]), args[0].clone(), true),
        }
    } else if is_slug(&args[0]) {
        (args[0].clone(), args[1..].join(" "), false)
    } else {
        // multiple free-text args: all of it is content, never silently a name
        let joined = args.join(" ");
        (auto_name(&joined), joined, true)
    };
    if name.is_empty() {
        die("memory name came out empty — use letters or digits");
    }
    let desc = o
        .desc
        .clone()
        .unwrap_or_else(|| first_line_trunc(&content, 100));
    let (scope, root) = resolve_write(o);
    write_entry(&root, scope, "memories", &name, &content, &desc, &o.tags, auto);
}

fn cmd_recall(o: &Opts, skip: usize) {
    let terms = tokens(&o.positionals[skip..]);
    if terms.is_empty() {
        // no query → freshest memories first
        print_recent(Some("memories"), o.limit, o.json);
    } else {
        run_search(&terms, Some("memories"), o.limit, o.json);
    }
}

fn cmd_memory(o: &Opts) {
    match o.positionals.get(1).map(|s| s.as_str()) {
        Some("save") => cmd_remember(o, 2),
        Some("query") | Some("search") => cmd_recall(o, 2),
        Some("list") | None => print_recent(Some("memories"), o.limit, o.json),
        Some(other) => die(&format!("unknown memory subcommand '{other}' — save | query | list")),
    }
}

fn cmd_category(o: &Opts, name: &str) {
    let cats = all_category_names();
    if !cats.iter().any(|c| c == name) {
        die(&format!(
            "unknown command or category '{name}' — see `brain help` or `brain list`"
        ));
    }
    let terms = tokens(&o.positionals[1..]);
    if terms.is_empty() {
        list_print(Some(name), o.json);
    } else {
        run_search(&terms, Some(name), o.limit, o.json);
    }
}

fn cmd_path(o: &Opts) {
    let args = &o.positionals[1..];
    if args.len() == 2 {
        let entries = collect_entries(Some(&args[0]));
        let found: Vec<&Entry> = entries.iter().filter(|e| e.name == args[1]).collect();
        if found.is_empty() {
            die(&format!("no entry {}/{}", args[0], args[1]));
        }
        for e in found {
            println!("{}", e.path.display());
        }
        return;
    }
    match find_local_brain() {
        Some(l) => println!("local : {}", l.display()),
        None => println!("local : none (run `brain init` in a project)"),
    }
    let g = global_root();
    println!(
        "global: {}{}",
        g.display(),
        if g.is_dir() { "" } else { " (not created — run `brain init --global`)" }
    );
}

fn cmd_config(o: &Opts) {
    const KEYS: [&str; 3] = ["local-dir", "skills-dir", "skill-roots"];
    match o.positionals.get(1).map(|s| s.as_str()) {
        Some("get") => {
            let key = o.positionals.get(2).unwrap_or_else(|| die("usage: brain config get <key>"));
            match key.as_str() {
                "local-dir" => println!("{}", local_dir_name()),
                "skills-dir" => println!("{}", skills_dir_name()),
                "skill-roots" => println!("{}", skill_roots_display()),
                _ => die(&format!("unknown key '{key}' — known: {}", KEYS.join(", "))),
            }
        }
        Some("set") => {
            let key = o.positionals.get(2).unwrap_or_else(|| die("usage: brain config set <key> <value>"));
            let val = o.positionals.get(3).unwrap_or_else(|| die("usage: brain config set <key> <value>"));
            match key.as_str() {
                "local-dir" => {
                    if val.is_empty() || val.contains('/') || val.contains('\\') {
                        die("local-dir must be a plain folder name (no path separators)");
                    }
                    config_set(key, val);
                    println!("local-dir = {val} (new `brain init` runs will use this folder name)");
                }
                "skills-dir" => {
                    if val.is_empty()
                        || val.starts_with('/')
                        || val.contains('\\')
                        || val.contains("..")
                    {
                        die("skills-dir must be a relative path like .claude/skills (no \\, .., or leading /)");
                    }
                    config_set(key, val.trim_end_matches('/'));
                    println!("skills-dir = {} (used by install-skill/uninstall-skill)", val.trim_end_matches('/'));
                }
                "skill-roots" => {
                    let roots: Vec<String> = val
                        .split(',')
                        .map(|r| r.trim().trim_end_matches('/').to_string())
                        .filter(|r| !r.is_empty())
                        .collect();
                    if roots.is_empty() {
                        die("skill-roots must be a comma-separated list of directories (~ allowed)");
                    }
                    for r in &roots {
                        if !expand_tilde(r).is_dir() {
                            die(&format!("skill-roots: '{r}' is not a directory"));
                        }
                    }
                    config_set(key, &roots.join(","));
                    println!("skill-roots = {} (run `brain scan-skills` to rebuild the index)", roots.join(","));
                }
                _ => die(&format!("unknown key '{key}' — known: {}", KEYS.join(", "))),
            }
        }
        Some("list") | None => {
            println!("local-dir = {}", local_dir_name());
            println!("skills-dir = {}", skills_dir_name());
            println!("skill-roots = {}", skill_roots_display());
        }
        Some(other) => die(&format!("unknown config subcommand '{other}' — get | set | list")),
    }
}

// ---------------------------------------------------------------- agent skills (install/uninstall)

// Agent skills are NOT brain entries: they live where the agent harness reads
// them (default: .claude/skills/<name>/SKILL.md, Claude Code's layout). brain
// only scaffolds/removes them correctly; backups still go to the brain trash
// under the pseudo-category "claude-skills".

fn skills_dir_name() -> String {
    config_get("skills-dir").unwrap_or_else(|| ".claude/skills".to_string())
}

fn copy_dir(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)?.flatten() {
        let p = e.path();
        let d = dst.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &d)?;
        } else {
            fs::copy(&p, &d)?;
        }
    }
    Ok(())
}

const SKILL_DESC_TODO: &str =
    "TODO — lead with expected triggers (user phrases, task types), then any broader use";

fn cmd_install_skill(o: &Opts) {
    let raw_name = o.positionals.get(1).unwrap_or_else(|| {
        die("usage: brain install-skill <name> [content] [--file f] [--desc d] [--global|--local]")
    });
    let name = slugify(raw_name);
    if name.is_empty() {
        die("skill name must contain letters or digits");
    }
    let sd = skills_dir_name();
    let git_root = find_git_root();
    let (scope, base) = if o.global {
        (Scope::Global, home_dir())
    } else if o.local || git_root.is_some() {
        let b = git_root
            .clone()
            .or_else(|| env::current_dir().ok())
            .unwrap_or_else(|| die("cannot read cwd"));
        (Scope::Local, b)
    } else {
        // not in a repo, no flag → machine-wide is the sane default
        (Scope::Global, home_dir())
    };
    let dir = base.join(&sd).join(&name);
    fs::create_dir_all(&dir)
        .unwrap_or_else(|e| die(&format!("cannot create {}: {e}", dir.display())));
    let skill_md = dir.join("SKILL.md");
    let existed = skill_md.exists();
    if existed {
        backup_to_trash(&global_root(), "claude-skills", &name, &skill_md);
    }

    let content = if let Some(f) = &o.file {
        fs::read_to_string(f).unwrap_or_else(|e| die(&format!("cannot read {f}: {e}")))
    } else if o.positionals.len() > 2 {
        o.positionals[2..].join(" ")
    } else {
        stdin_content().unwrap_or_default()
    };
    let desc = o.desc.clone().unwrap_or_default();
    let todo_desc = desc.is_empty();
    let todo_body = content.trim().is_empty();

    let mut out = String::from("---\n");
    out.push_str(&format!("name: {name}\n"));
    out.push_str(&format!(
        "description: {}\n",
        if todo_desc { SKILL_DESC_TODO } else { &desc }
    ));
    out.push_str("---\n\n");
    if todo_body {
        out.push_str(
            "TODO — replace this body with the skill instructions.\n\
             The body is what the agent reads and follows when the skill is invoked.\n",
        );
    } else {
        out.push_str(content.trim_end());
        out.push('\n');
    }
    fs::write(&skill_md, out)
        .unwrap_or_else(|e| die(&format!("cannot write {}: {e}", skill_md.display())));
    index_add(&skill_md);

    println!(
        "skill {} [{}] {}",
        if existed {
            "updated (previous version kept — `brain history claude-skills`)"
        } else {
            "scaffolded"
        },
        scope.label(),
        skill_md.display()
    );
    if scope == Scope::Local {
        if let Some(g) = &git_root {
            let rel = format!("{sd}/{name}");
            if ensure_gitignore(g, &rel) {
                println!("added {rel}/ to .gitignore");
            }
        }
    }
    println!();
    println!("skill format — SKILL.md is what the agent harness reads:");
    println!("  description: (frontmatter) decides WHEN the agent loads this skill.");
    println!("    It must contain, first and foremost, the expected ways to trigger the");
    println!("    skill (user phrases, task types, keywords) — but the skill is not");
    println!("    uniquely limited to them; after the triggers, state broader situations");
    println!("    where it also applies.");
    println!("  body: the instructions the agent follows once the skill is invoked.");
    println!("  helper files (scripts, references) can sit next to SKILL.md;");
    println!("    reference them by relative path from the skill folder.");
    if todo_desc || todo_body {
        println!();
        println!("finish it — edit {} and replace:", skill_md.display());
        if todo_desc {
            println!("  - the TODO description line");
        }
        if todo_body {
            println!("  - the TODO body with the actual instructions");
        }
    }
    println!();
    println!("invoke: /{name} (or auto-loaded when the description matches the task)");
    println!("remove: brain uninstall-skill {name}{}", if scope == Scope::Global { " --global" } else { "" });
}

fn cmd_uninstall_skill(o: &Opts) {
    let raw_name = o.positionals.get(1).unwrap_or_else(|| {
        die("usage: brain uninstall-skill <name> [--local|--global]")
    });
    let name = slugify(raw_name);
    let sd = skills_dir_name();
    let global_dir = home_dir().join(&sd).join(&name);
    let mut found: Vec<(Scope, PathBuf)> = vec![];
    if let Some(b) = find_git_root().or_else(|| env::current_dir().ok()) {
        let d = b.join(&sd).join(&name);
        if d.is_dir() && d != global_dir {
            found.push((Scope::Local, d));
        }
    }
    if global_dir.is_dir() {
        found.push((Scope::Global, global_dir));
    }
    if o.global {
        found.retain(|(s, _)| *s == Scope::Global);
    }
    if o.local {
        found.retain(|(s, _)| *s == Scope::Local);
    }
    match found.len() {
        0 => die(&format!("no installed skill '{name}' (looked in {sd}/)")),
        1 => {}
        _ => die(&format!(
            "skill '{name}' installed in both scopes — pass --local or --global"
        )),
    }
    let (scope, dir) = &found[0];
    let skill_md = dir.join("SKILL.md");
    if skill_md.is_file() {
        backup_to_trash(&global_root(), "claude-skills", &name, &skill_md);
    }
    let extra_files = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_name().to_string_lossy() != "SKILL.md")
                .count()
        })
        .unwrap_or(0);
    if extra_files > 0 {
        let dest = global_root()
            .join(".trash")
            .join("claude-skills")
            .join(format!("{}.{}.files", name, now_unix()));
        if let Err(e) = copy_dir(dir, &dest) {
            die(&format!("cannot backup skill folder before removal: {e}"));
        }
        println!(
            "{extra_files} helper file(s) backed up to {}",
            dest.display()
        );
    }
    fs::remove_dir_all(dir)
        .unwrap_or_else(|e| die(&format!("cannot remove {}: {e}", dir.display())));
    index_remove(&skill_md);
    println!(
        "uninstalled skill [{}] {name} — content recoverable via `brain history claude-skills {name}`",
        scope.label()
    );
}

// ---------------------------------------------------------------- skill index (find-skill / update-skill / scan-skills)

// A "skill source" is any SKILL.md on the machine: harness dirs (~/.claude,
// ~/.codex, ~/.agents, ~/.cursor), per-repo copies, plugin caches. Copies of
// the same skill drift. The index at <global-brain>/skills.index is a plain
// list of sources built by a bounded, pruned walk of `skill-roots`
// (default: home). Lookups read the index and stat a few paths — they never
// walk the filesystem. Known harness dirs are always probed directly, so a
// fresh install is found before any rescan. A miss triggers one rescan.

const INDEX_FILE: &str = "skills.index";
const SCAN_MAX_DEPTH: usize = 8;
const SCAN_PRUNE: &[&str] = &[
    ".git", "node_modules", "target", "dist", "build", "out", ".next", ".turbo", ".cache",
    ".venv", "venv", "__pycache__", "coverage", "vendor", "Pods", "DerivedData", ".gradle",
    ".idea", ".cargo", ".rustup", ".npm", ".nvm", ".pyenv", ".local", ".docker", ".vscode",
    ".Trash", "Library", "Applications", "Movies", "Music", "Pictures", ".bun", ".deno",
    ".yarn", ".pnpm-store", ".ollama", ".conda", ".m2", ".gem", ".go", "go", ".zsh", ".oh-my-zsh",
    ".tmp", ".lupe", ".iframer", ".Spotlight-V100", ".DocumentRevisions-V100",
];
// harness skill dirs relative to home (and to a repo root) — probed on every lookup
const HARNESS_DIRS: &[&str] = &[".claude/skills", ".codex/skills", ".agents/skills", ".cursor/skills"];

fn index_path() -> PathBuf {
    global_root().join(INDEX_FILE)
}

fn expand_tilde(p: &str) -> PathBuf {
    if p == "~" {
        home_dir()
    } else if let Some(rest) = p.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        PathBuf::from(p)
    }
}

fn tilde_display(p: &Path) -> String {
    let s = p.to_string_lossy().to_string();
    let h = home_dir().to_string_lossy().to_string();
    match s.strip_prefix(&h) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\') => format!("~{rest}"),
        _ => s,
    }
}

fn skill_roots_display() -> String {
    config_get("skill-roots").unwrap_or_else(|| "~".to_string())
}

fn skill_roots() -> Vec<PathBuf> {
    let home = home_dir();
    let mut v: Vec<PathBuf> = skill_roots_display()
        .split(',')
        .map(|r| expand_tilde(r.trim()))
        .filter(|p| p.is_dir())
        .collect();
    // harness + plugin dirs are covered even when roots are narrowed
    let mut extra: Vec<PathBuf> = HARNESS_DIRS.iter().map(|d| home.join(d)).collect();
    extra.push(home.join(skills_dir_name()));
    extra.push(home.join(".claude").join("plugins"));
    extra.push(home.join(".cursor"));
    for e in extra {
        if e.is_dir() && !v.iter().any(|r| e.starts_with(r)) {
            v.push(e);
        }
    }
    v
}

/// One line of the index / one located SKILL.md.
#[derive(Clone)]
struct SkillRef {
    folder: String, // parent folder name — what harnesses use as the skill name
    fname: String,  // frontmatter `name:` (may differ from folder, may be empty)
    path: PathBuf,
}

fn front_name(raw: &str) -> String {
    let mut lines = raw.lines();
    if lines.next().map(|l| l.trim_end()) != Some("---") {
        return String::new();
    }
    for l in lines {
        if l.trim_end() == "---" {
            break;
        }
        if let Some(v) = l.strip_prefix("name:") {
            return v.trim().trim_matches('"').trim_matches('\'').to_string();
        }
    }
    String::new()
}

fn skill_ref(path: PathBuf) -> SkillRef {
    let folder = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    // read only the head: name: sits in the first few lines
    let fname = fs::File::open(&path)
        .ok()
        .and_then(|mut f| {
            let mut buf = [0u8; 2048];
            let n = f.read(&mut buf).ok()?;
            Some(String::from_utf8_lossy(&buf[..n]).to_string())
        })
        .map(|s| front_name(&s))
        .unwrap_or_default();
    SkillRef { folder, fname, path }
}

/// Bounded, pruned walk. Follows symlinked dirs once (canonical set stops loops).
fn walk_skills(root: &Path, out: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>, dirs: &mut usize) {
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let canon = match fs::canonicalize(&dir) {
            Ok(c) => c,
            Err(_) => continue,
        };
        if !seen.insert(canon) {
            continue;
        }
        let rd = match fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => continue,
        };
        *dirs += 1;
        for e in rd.flatten() {
            let ft = match e.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            let name = e.file_name();
            let n = name.to_string_lossy();
            let p = e.path();
            if n == "SKILL.md" {
                if ft.is_file() || (ft.is_symlink() && p.is_file()) {
                    out.push(p);
                }
                continue;
            }
            let is_dir = ft.is_dir() || (ft.is_symlink() && p.is_dir());
            if is_dir && depth < SCAN_MAX_DEPTH && !SCAN_PRUNE.contains(&n.as_ref()) {
                stack.push((p, depth + 1));
            }
        }
    }
}

fn write_index(refs: &[SkillRef]) {
    let path = index_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut s = String::new();
    for r in refs {
        s.push_str(&format!("{}\t{}\t{}\n", r.folder, r.fname, r.path.display()));
    }
    let tmp = path.with_extension("index.tmp");
    fs::write(&tmp, s).unwrap_or_else(|e| die(&format!("cannot write index: {e}")));
    fs::rename(&tmp, &path).unwrap_or_else(|e| die(&format!("cannot write index: {e}")));
}

fn read_index() -> Option<Vec<SkillRef>> {
    let s = fs::read_to_string(index_path()).ok()?;
    let mut v = vec![];
    for line in s.lines() {
        let mut it = line.splitn(3, '\t');
        let (Some(folder), Some(fname), Some(path)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        v.push(SkillRef {
            folder: folder.to_string(),
            fname: fname.to_string(),
            path: PathBuf::from(path),
        });
    }
    Some(v)
}

/// Full rebuild. Returns (refs, dirs visited, millis).
fn scan_skills() -> (Vec<SkillRef>, usize, u128) {
    let t0 = std::time::Instant::now();
    let mut paths = vec![];
    let mut seen = HashSet::new();
    let mut dirs = 0usize;
    for root in skill_roots() {
        walk_skills(&root, &mut paths, &mut seen, &mut dirs);
    }
    paths.sort();
    paths.dedup();
    let refs: Vec<SkillRef> = paths.into_iter().map(skill_ref).collect();
    write_index(&refs);
    (refs, dirs, t0.elapsed().as_millis())
}

fn index_add(path: &Path) {
    let Some(mut refs) = read_index() else { return };
    if refs.iter().any(|r| r.path == path) {
        return;
    }
    refs.push(skill_ref(path.to_path_buf()));
    refs.sort_by(|a, b| a.path.cmp(&b.path));
    write_index(&refs);
}

fn index_remove(path: &Path) {
    let Some(mut refs) = read_index() else { return };
    let before = refs.len();
    refs.retain(|r| r.path != path);
    if refs.len() != before {
        write_index(&refs);
    }
}

fn name_matches(r: &SkillRef, q: &str) -> bool {
    r.folder.eq_ignore_ascii_case(q) || (!r.fname.is_empty() && r.fname.eq_ignore_ascii_case(q))
}

/// Fixed places a skill named `q` would sit, whether indexed or not.
fn harness_candidates(q: &str) -> Vec<PathBuf> {
    let home = home_dir();
    let mut bases = vec![home.clone()];
    if let Some(g) = find_git_root() {
        if g != home {
            bases.push(g);
        }
    }
    let mut dirs: Vec<String> = HARNESS_DIRS.iter().map(|s| s.to_string()).collect();
    let sd = skills_dir_name();
    if !dirs.contains(&sd) {
        dirs.push(sd);
    }
    let mut v = vec![];
    for b in bases {
        for d in &dirs {
            let p = b.join(d).join(q).join("SKILL.md");
            if p.is_file() {
                v.push(p);
            }
        }
    }
    v
}

/// A located skill source with what a caller needs to compare copies.
struct SkillSrc {
    name: String,
    path: PathBuf,
    canonical: PathBuf,
    desc: String,
    mtime: u64,
    hash: u64,
    raw: String,
}

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn load_skill_src(r: &SkillRef) -> Option<SkillSrc> {
    let raw = fs::read_to_string(&r.path).ok()?;
    let f = parse_front(&raw);
    Some(SkillSrc {
        name: if r.folder.is_empty() { r.fname.clone() } else { r.folder.clone() },
        canonical: fs::canonicalize(&r.path).unwrap_or_else(|_| r.path.clone()),
        path: r.path.clone(),
        desc: f.desc,
        mtime: mtime_unix(&r.path),
        hash: fnv1a(&raw),
        raw,
    })
}

/// Exact-name lookup: index + harness probes, dead lines pruned, one auto-rescan on miss.
fn find_sources(q: &str, force_scan: bool, quiet: bool) -> Vec<SkillSrc> {
    let mut scanned = force_scan || read_index().is_none();
    let mut refs = if scanned {
        let (r, dirs, ms) = scan_skills();
        if !quiet {
            eprintln!("indexed {} skill source(s) from {dirs} dirs in {ms}ms", r.len());
        }
        r
    } else {
        read_index().unwrap_or_default()
    };
    loop {
        let mut hits: Vec<SkillRef> = refs.iter().filter(|r| name_matches(r, q)).cloned().collect();
        // prune dead index lines
        let dead: Vec<PathBuf> = hits.iter().filter(|r| !r.path.is_file()).map(|r| r.path.clone()).collect();
        if !dead.is_empty() {
            hits.retain(|r| r.path.is_file());
            refs.retain(|r| !dead.contains(&r.path));
            write_index(&refs);
        }
        // harness dirs, regardless of index freshness
        let mut added = false;
        for p in harness_candidates(q) {
            if !hits.iter().any(|h| h.path == p) {
                hits.push(skill_ref(p));
                added = true;
            }
        }
        if added {
            for h in &hits {
                if !refs.iter().any(|r| r.path == h.path) {
                    refs.push(h.clone());
                }
            }
            refs.sort_by(|a, b| a.path.cmp(&b.path));
            write_index(&refs);
        }
        if hits.is_empty() && !scanned {
            let (r, dirs, ms) = scan_skills();
            if !quiet {
                eprintln!("not in index — rescanned {dirs} dirs in {ms}ms");
            }
            refs = r;
            scanned = true;
            continue;
        }
        hits.sort_by(|a, b| a.path.cmp(&b.path));
        let mut out: Vec<SkillSrc> = hits.iter().filter_map(load_skill_src).collect();
        // harness dirs first, then everything else; stable within group
        out.sort_by_key(|s| location_label(&s.path).rank);
        return out;
    }
}

struct Loc {
    rank: u8,
    label: String,
}

fn location_label(p: &Path) -> Loc {
    let home = home_dir();
    let rel = p.strip_prefix(&home).ok();
    let seg = |i: usize| rel.and_then(|r| r.iter().nth(i)).map(|s| s.to_string_lossy().to_string());
    let first = seg(0).unwrap_or_default();
    if let Some(r) = rel {
        for d in HARNESS_DIRS {
            if r.starts_with(d) {
                return Loc { rank: 0, label: first.trim_start_matches('.').to_string() };
            }
        }
        if r.starts_with(skills_dir_name()) {
            return Loc { rank: 0, label: "global".to_string() };
        }
        if r.starts_with(".claude/plugins") {
            return Loc { rank: 2, label: "claude plugin".to_string() };
        }
        if first == ".cursor" {
            return Loc { rank: 0, label: "cursor".to_string() };
        }
    }
    // nearest enclosing git repo
    let cwd_root = find_git_root();
    let mut d = p.parent();
    while let Some(dir) = d {
        if dir == home {
            break;
        }
        if dir.join(".git").exists() {
            let name = dir.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let here = cwd_root.as_deref() == Some(dir);
            return Loc {
                rank: 1,
                label: if here { format!("repo {name} (here)") } else { format!("repo {name}") },
            };
        }
        d = dir.parent();
    }
    Loc { rank: 3, label: "loose".to_string() }
}

fn skill_src_json(s: &SkillSrc, now: u64, same_as_first: bool) -> String {
    let loc = location_label(&s.path);
    format!(
        "{{\"name\":{},\"path\":{},\"canonical\":{},\"location\":{},\"description\":{},\"updated\":{},\"age\":{},\"hash\":{},\"same_as_first\":{}}}",
        jstr(&s.name),
        jstr(&s.path.to_string_lossy()),
        jstr(&s.canonical.to_string_lossy()),
        jstr(&loc.label),
        jstr(&s.desc),
        if s.mtime > 0 { jstr(&iso_format(s.mtime)) } else { "null".to_string() },
        jstr(&age_str(now, s.mtime)),
        jstr(&format!("{:016x}", s.hash)),
        same_as_first
    )
}

fn print_sources(name: &str, srcs: &[SkillSrc], o: &Opts) {
    let now = now_unix();
    if o.paths {
        for s in srcs {
            println!("{}", s.path.display());
        }
        return;
    }
    if o.json {
        let items: Vec<String> = srcs
            .iter()
            .map(|s| skill_src_json(s, now, s.hash == srcs[0].hash))
            .collect();
        println!("[{}]", items.join(","));
        return;
    }
    let distinct: HashSet<u64> = srcs.iter().map(|s| s.hash).collect();
    println!(
        "{name} — {} source(s){}",
        srcs.len(),
        if srcs.len() > 1 {
            if distinct.len() == 1 { ", all identical".to_string() } else { format!(", {} distinct version(s)", distinct.len()) }
        } else {
            String::new()
        }
    );
    let newest = srcs.iter().map(|s| s.mtime).max().unwrap_or(0);
    for (i, s) in srcs.iter().enumerate() {
        let loc = location_label(&s.path);
        let mut marks = vec![];
        if s.canonical != s.path {
            marks.push(format!("→ {}", tilde_display(&s.canonical)));
        }
        if srcs.len() > 1 {
            if i > 0 {
                marks.push(if s.hash == srcs[0].hash { "= #1".to_string() } else { "≠ #1".to_string() });
            }
            if s.mtime == newest && distinct.len() > 1 {
                marks.push("newest".to_string());
            }
        }
        println!(
            "  {}. [{}] {} ({}){}",
            i + 1,
            loc.label,
            tilde_display(&s.path),
            age_str(now, s.mtime),
            if marks.is_empty() { String::new() } else { format!("  {}", marks.join("  ")) }
        );
        if !s.desc.is_empty() {
            println!("       {}", first_line_trunc(&s.desc, 110));
        }
    }
}

fn cmd_find_skill(o: &Opts) {
    let q = o.positionals.get(1).map(|s| s.as_str());
    let Some(q) = q else {
        // no name: every indexed skill, grouped by name with copy counts
        let refs = if o.scan || read_index().is_none() {
            let (r, dirs, ms) = scan_skills();
            eprintln!("indexed {} skill source(s) from {dirs} dirs in {ms}ms", r.len());
            r
        } else {
            read_index().unwrap_or_default()
        };
        let mut names: Vec<(String, Vec<&SkillRef>)> = vec![];
        for r in &refs {
            let key = if r.folder.is_empty() { r.fname.clone() } else { r.folder.clone() };
            match names.iter_mut().find(|(n, _)| *n == key) {
                Some((_, v)) => v.push(r),
                None => names.push((key, vec![r])),
            }
        }
        names.sort_by(|a, b| a.0.cmp(&b.0));
        if o.json {
            let items: Vec<String> = names
                .iter()
                .map(|(n, v)| {
                    format!(
                        "{{\"name\":{},\"count\":{},\"paths\":[{}]}}",
                        jstr(n),
                        v.len(),
                        v.iter().map(|r| jstr(&r.path.to_string_lossy())).collect::<Vec<_>>().join(",")
                    )
                })
                .collect();
            println!("[{}]", items.join(","));
            return;
        }
        if o.paths {
            for r in &refs {
                println!("{}", r.path.display());
            }
            return;
        }
        for (n, v) in &names {
            if v.len() == 1 {
                println!("{n}  {}", tilde_display(&v[0].path));
            } else {
                println!("{n}  ({} copies)", v.len());
                for r in v {
                    println!("    {}", tilde_display(&r.path));
                }
            }
        }
        eprintln!("{} skill(s), {} source(s) — `brain find-skill <name>` for detail", names.len(), refs.len());
        return;
    };
    let srcs = find_sources(q, o.scan, o.json || o.paths);
    if srcs.is_empty() {
        // partial matches as a hint
        let refs = read_index().unwrap_or_default();
        let ql = q.to_lowercase();
        let mut near: Vec<String> = refs
            .iter()
            .filter(|r| r.folder.to_lowercase().contains(&ql) || r.fname.to_lowercase().contains(&ql))
            .map(|r| if r.folder.is_empty() { r.fname.clone() } else { r.folder.clone() })
            .collect();
        near.sort();
        near.dedup();
        if o.json {
            println!("[]");
            exit(1);
        }
        if near.is_empty() {
            die(&format!("no skill named '{q}' under {} — `brain scan-skills` after adding roots", skill_roots_display()));
        }
        eprintln!("brain: no skill named '{q}'. similar:");
        for n in near.iter().take(15) {
            eprintln!("  brain find-skill {n}");
        }
        exit(1);
    }
    print_sources(q, &srcs, o);
    if !o.json && !o.paths {
        // brain entry with the same name is a different thing — mention it
        if collect_entries(Some("skills")).iter().any(|e| e.name == q) {
            println!("  (also a brain entry: `brain get-skill {q}`)");
        }
    }
}

fn cmd_scan_skills(o: &Opts) {
    let (refs, dirs, ms) = scan_skills();
    if o.json {
        println!(
            "{{\"sources\":{},\"dirs\":{dirs},\"ms\":{ms},\"index\":{},\"roots\":[{}]}}",
            refs.len(),
            jstr(&index_path().to_string_lossy()),
            skill_roots().iter().map(|r| jstr(&r.to_string_lossy())).collect::<Vec<_>>().join(",")
        );
        return;
    }
    let names: HashSet<&str> = refs.iter().map(|r| r.folder.as_str()).collect();
    println!(
        "indexed {} skill source(s), {} distinct name(s), {dirs} dirs walked in {ms}ms",
        refs.len(),
        names.len()
    );
    println!("roots: {}", skill_roots().iter().map(|r| tilde_display(r)).collect::<Vec<_>>().join(", "));
    println!("index: {}", tilde_display(&index_path()));
}

/// Split a SKILL.md into (frontmatter block incl. both `---` lines, body). None if no frontmatter.
fn split_front(raw: &str) -> Option<(String, String)> {
    let mut lines = raw.lines();
    if lines.next().map(|l| l.trim_end()) != Some("---") {
        return None;
    }
    let mut n = 1;
    let mut closed = false;
    for l in lines {
        n += 1;
        if l.trim_end() == "---" {
            closed = true;
            break;
        }
    }
    if !closed {
        return None;
    }
    let all: Vec<&str> = raw.lines().collect();
    let front = all[..n].join("\n") + "\n";
    let body = all[n..].join("\n");
    Some((front, body.trim_start_matches('\n').to_string()))
}

/// Replace (or insert) `description:` in a frontmatter block; drops YAML continuation lines.
fn front_set_desc(front: &str, desc: &str) -> String {
    let lines: Vec<&str> = front.lines().collect();
    let mut out: Vec<String> = vec![];
    let mut i = 0;
    let mut done = false;
    while i < lines.len() {
        let l = lines[i];
        if !done && l.starts_with("description:") {
            out.push(format!("description: {desc}"));
            done = true;
            i += 1;
            while i < lines.len() && (lines[i].starts_with(' ') || lines[i].starts_with('\t')) {
                i += 1;
            }
            continue;
        }
        out.push(l.to_string());
        i += 1;
    }
    if !done {
        // insert after name: if present, else right after the opening ---
        let pos = out.iter().position(|l| l.starts_with("name:")).map(|p| p + 1).unwrap_or(1);
        out.insert(pos, format!("description: {desc}"));
    }
    out.join("\n") + "\n"
}

fn cmd_update_skill(o: &Opts) {
    let raw_name = o.positionals.get(1).unwrap_or_else(|| {
        die("usage: brain update-skill <name> [content] [--file f] [--desc d] [--all|--at p|--global|--local|--sync]")
    });
    let name = raw_name.as_str();
    let srcs = find_sources(name, o.scan, true);
    if srcs.is_empty() {
        die(&format!("no skill named '{name}' — `brain find-skill` / `brain install-skill {name}`"));
    }

    // --- what to write
    let content: Option<String> = if o.sync {
        None
    } else if let Some(f) = &o.file {
        Some(fs::read_to_string(f).unwrap_or_else(|e| die(&format!("cannot read {f}: {e}"))))
    } else if o.positionals.len() > 2 {
        Some(o.positionals[2..].join(" "))
    } else {
        stdin_content()
    };
    let sync_src: Option<&SkillSrc> = if o.sync {
        if let Some(at) = &o.at {
            let c = fs::canonicalize(expand_tilde(at)).unwrap_or_else(|_| PathBuf::from(at));
            Some(srcs.iter().find(|s| s.canonical == c || s.path == c).unwrap_or_else(|| {
                die(&format!("--at {at} is not a source of '{name}' — see `brain find-skill {name}`"))
            }))
        } else {
            srcs.iter().max_by_key(|s| s.mtime)
        }
    } else {
        None
    };
    if content.is_none() && o.desc.is_none() && sync_src.is_none() {
        die("nothing to write — pass content, --file, stdin, --desc, or --sync");
    }

    // --- where to write
    let home = home_dir();
    let repo = find_git_root().or_else(|| env::current_dir().ok());
    let mut targets: Vec<&SkillSrc> = if let (Some(at), false) = (&o.at, o.sync) {
        let c = fs::canonicalize(expand_tilde(at)).unwrap_or_else(|_| PathBuf::from(at));
        let t: Vec<&SkillSrc> = srcs.iter().filter(|s| s.canonical == c || s.path == c).collect();
        if t.is_empty() {
            die(&format!("--at {at} is not a source of '{name}' — see `brain find-skill {name}`"));
        }
        t
    } else if o.global {
        srcs.iter().filter(|s| s.path.starts_with(&home) && location_label(&s.path).rank == 0).collect()
    } else if o.local {
        let r = repo.clone().unwrap_or_else(|| die("cannot read cwd"));
        srcs.iter().filter(|s| s.path.starts_with(&r)).collect()
    } else if o.all || o.sync {
        srcs.iter().collect()
    } else if srcs.len() == 1 {
        vec![&srcs[0]]
    } else {
        eprintln!("brain: '{name}' has {} sources — choose:", srcs.len());
        for s in &srcs {
            eprintln!("  --at {}", tilde_display(&s.path));
        }
        eprintln!("  --all      every source above");
        eprintln!("  --global   harness dirs under ~   --local   this repo   --sync   newest → all");
        exit(1);
    };
    if let Some(src) = sync_src {
        targets.retain(|t| t.canonical != src.canonical);
    }
    // symlinked copies resolve to one file — write it once
    let mut seen = HashSet::new();
    targets.retain(|t| seen.insert(t.canonical.clone()));
    if targets.is_empty() {
        if let Some(src) = sync_src {
            println!("nothing to sync — {} is the only copy", tilde_display(&src.path));
        } else {
            die("no matching source for that scope");
        }
        return;
    }

    let full_file = content.as_deref().map(|c| c.trim_start().starts_with("---\n")).unwrap_or(false);
    let mut written = 0;
    for t in targets {
        let new_raw = if let Some(src) = sync_src {
            if src.hash == t.hash {
                println!("in sync   {}", tilde_display(&t.path));
                continue;
            }
            src.raw.clone()
        } else if full_file {
            let mut c = content.clone().unwrap();
            if let Some(d) = &o.desc {
                if let Some((f, b)) = split_front(&c) {
                    c = format!("{}\n{}", front_set_desc(&f, d), b);
                }
            }
            c
        } else {
            let (mut front, old_body) = split_front(&t.raw).unwrap_or_else(|| {
                (format!("---\nname: {name}\n---\n"), t.raw.clone())
            });
            if let Some(d) = &o.desc {
                front = front_set_desc(&front, d);
            }
            let body = content.as_deref().unwrap_or(&old_body).trim_end();
            format!("{front}\n{body}\n")
        };
        if new_raw == t.raw {
            println!("unchanged {}", tilde_display(&t.path));
            continue;
        }
        backup_to_trash(&global_root(), "claude-skills", name, &t.canonical);
        fs::write(&t.canonical, &new_raw)
            .unwrap_or_else(|e| die(&format!("cannot write {}: {e}", t.path.display())));
        println!("updated   [{}] {}", location_label(&t.path).label, tilde_display(&t.path));
        written += 1;
    }
    if written > 0 {
        println!("{written} file(s) written — previous versions: `brain history claude-skills {name}`");
    }
}

// ---------------------------------------------------------------- help texts

fn print_help() {
    println!(
        "brain {VERSION} — local knowledge store for agents and humans

usage: brain <command> [args] [--global|-g] [--local|-l] [--json]

  init [--global]              create a brain: local (default, git-ignored) or machine-wide
  remember [name] \"<text>\"     save a memory (name optional — derived from text)
  recall [terms]               search memories; no terms = freshest first
  recent [category]            newest entries across the brain
  search <terms>               ranked search across everything (--category, -n)
  get [category] <name>        print one entry (partial names OK if unique)
  get-skill <name>             print a skill entry
  install-skill <name>         scaffold an agent skill (.claude/skills/<name>/SKILL.md)
  uninstall-skill <name>       remove an agent skill (backup kept in brain trash)
  find-skill [name]            every SKILL.md copy of a skill on this machine (--paths, --json)
  update-skill <name>          rewrite one/all copies (--all, --at p, --global, --local, --sync)
  scan-skills                  rebuild the skill index (auto on first use / miss)
  add <cat> <name> [content]   store an entry (--file, --desc, --tags, or pipe stdin)
  list [category]              list everything in both scopes
  rm <category> <name>         delete an entry (previous version kept)
  history <category> <name>    list saved versions of an entry
  restore <category> <name>    bring back the latest (or `ts`) saved version
  apis|skills|mcps|... [terms] list or search a single category
  path [category name]         show brain locations or an entry's file path
  config get|set|list          tool settings (local-dir, skills-dir, skill-roots)
  usage                        full agent-oriented manual

every entry carries created/updated timestamps; ages show as (2h), (3d), (5mo).
run `brain usage` for the full manual."
    );
}

fn print_usage() {
    println!(
        "brain {VERSION} — plain-file knowledge store for agents and humans

PURPOSE
  One place for skills, API notes, memories, MCP notes, and any project or
  machine knowledge. Nothing is injected automatically — you (the agent) call
  this tool explicitly when told to, or when a task likely has stored context.
  Think of it as a local, personalized RAG queried on demand.

TIME IS FIRST-CLASS
  Every entry carries `created:` and `updated:` timestamps (ISO 8601 UTC),
  written automatically. Ages appear everywhere as (2h), (3d), (5mo) — use them
  to judge staleness before trusting a memory. Recent entries rank higher in
  search. `brain recall` with no terms returns the freshest memories first.
  Nothing is ever lost silently: overwriting or removing an entry snapshots the
  old version into `.trash/` (last {TRASH_KEEP} versions kept per entry).
  Inspect with `brain history`, roll back with `brain restore`.

SCOPES
  global   ~/.brain                 machine-wide (override root with $BRAIN_HOME)
  local    <repo-root>/.brain       per project; folder name configurable via
                                    `brain config set local-dir <name>`; added to
                                    .gitignore automatically on `brain init`
  Reads merge both scopes; local wins ties and ranks slightly higher in search.
  Writes go to the local brain when one exists, else global. Force a scope with
  --local / --global.

LAYOUT
  <brain>/<category>/<name>.md
  Categories are plain folders. Defaults: memories/ skills/ apis/ knowledge/ mcps/
  Any new category is created on first `brain add <category> ...`.
  Entries are markdown with frontmatter:
    ---
    description: one-liner shown in lists and search results
    tags: comma, separated
    created: 2026-08-03T14:22:07Z
    updated: 2026-08-03T14:22:07Z
    ---
    body...

AGENT CHEATSHEET
  Save a fact              brain remember \"deploys are blue-green on fly.io\"
  Save a named fact        brain remember deploy-strategy \"blue-green on fly.io\"
  Update a fact            brain remember deploy-strategy \"now canary\"   (old version kept)
  Recall facts             brain recall deploy        (no terms = freshest first)
  What changed lately      brain recent [category]
  API usage notes          brain apis stripe refunds
  Load a skill into prompt brain get-skill release-checklist
  Search everything        brain search \"stripe webhook\" [-c apis] [-n 20]
  See what exists          brain list [category]
  Read one entry           brain get apis stripe
  Store knowledge          brain add apis stripe --desc \"payment API notes\" --file notes.md
                           echo \"notes here\" | brain add knowledge k8s-context
  Undo a bad save          brain history apis stripe && brain restore apis stripe [ts]
  Create a harness skill   brain install-skill pr-review --desc \"use when reviewing PRs\" --file body.md
  Remove a harness skill   brain uninstall-skill pr-review   (backup kept in trash)
  Where is a skill?        brain find-skill pr-review        (every copy, drift marked)
  Update every copy        brain update-skill pr-review --all --file body.md
  Sync copies              brain update-skill pr-review --sync   (newest → all)
  Machine output           add --json to search/recall/recent/list/get
  Multi-line content       prefer --file or stdin; inline args are joined with spaces

COMMANDS
  init [--global]                  create a brain (local default; git-ignores the folder)
  add <category> <name> [content]  store/update an entry (--file, --desc, --tags, stdin);
                                   update keeps created:, inherits desc/tags, snapshots old version
  get [category] <name>            print entry; fuzzy partial names OK if unique
  get-skill <name>                 shortcut for `get skills <name>`
  rm <category> <name>             delete (recoverable via restore; --local/--global if in both)
  history <category> <name>        list saved versions (timestamps + ts= handles)
  restore <category> <name> [ts]   bring back latest or specific version (current one is kept too)
  install-skill <name> [content]   scaffold an agent skill folder + SKILL.md (--desc, --file, stdin)
  uninstall-skill <name>           remove an agent skill (SKILL.md backed up to brain trash)
  find-skill [name]                locate every SKILL.md copy (--paths | --json; no name = all)
  update-skill <name> [content]    rewrite copies: --all | --at <path> | --global | --local | --sync
  scan-skills                      rebuild the skill index over skill-roots
  list [category]                  list entries in both scopes, with ages
  recent [category]                newest entries first (-n for more)
  search <terms...>                ranked search (name > tags > description > body; recency boosts)
  memory save|query|list           memories helpers
  remember / recall                aliases for memory save / memory query
  <category> [terms]               e.g. `brain apis stripe` — list or search one category
  path [category name]             brain locations, or one entry's file path
  config get|set|list              settings; keys: local-dir, skills-dir, skill-roots
  usage | help | version

AGENT SKILLS (install-skill / uninstall-skill)
  These manage harness skills — NOT brain entries. A harness skill lives where
  the agent runtime discovers it (default layout: Claude Code):
    local    <repo-root>/.claude/skills/<name>/SKILL.md   (git-ignored by default)
    global   ~/.claude/skills/<name>/SKILL.md
  `brain install-skill <name>` creates the folder and a valid SKILL.md
  (frontmatter `name:` + `description:`) so you never mis-build the layout.
  Pass the body inline, via --file, or stdin; pass --desc for the description.
  Without content it scaffolds TODO placeholders and prints what to fill in:
  the description decides WHEN the skill loads — lead it with expected
  triggers (user phrases, task types), then broader uses; the body is what
  the agent follows. Default scope: local when inside a git repo, else global; force
  with --local / --global. Local installs are added to .gitignore.
  `brain uninstall-skill <name>` removes the folder; SKILL.md (and helper
  files) are backed up to the brain trash first — recover with
  `brain history claude-skills <name>`, then reinstall via
  `brain install-skill <name> --file <trash-file>`.
  Different harness? `brain config set skills-dir <relative/path>`.

SKILL SOURCES (find-skill / update-skill / scan-skills)
  The same skill often exists as several SKILL.md copies: ~/.claude/skills,
  ~/.codex/skills, ~/.agents/skills, ~/.cursor/skills, per-repo copies, the
  repo that authored it, plugin caches. They drift. brain keeps a plain-text
  index of every SKILL.md under `skill-roots` (default: home) at
  <global-brain>/skills.index — built by a pruned, depth-limited walk that
  skips .git/node_modules/target/caches. Lookups read the index and stat a
  few paths (~ms); they never walk. Standard harness dirs are probed directly
  on every lookup, so a fresh install is found before any rescan; a miss
  triggers one automatic rescan.
  brain find-skill <name>        every copy: location label, age, `= #1`/`≠ #1`
                                 (identical / drifted vs the first), `newest`,
                                 symlink targets. --paths for bare paths, --json
                                 (hash field groups identical copies). Matches the
                                 folder name or the frontmatter `name:`.
  brain find-skill               all indexed skills with copy counts.
  brain update-skill <name> ...  content via inline / --file / stdin; --desc for the
                                 description. Body content keeps each copy's own
                                 frontmatter; a full file (starts with ---) replaces
                                 it. Targets: --all, --at <path>, --global (harness
                                 dirs under ~), --local (this repo). --sync pushes the
                                 newest copy (or --at <path>) to every other copy.
                                 With several copies and no target flag it lists them
                                 and stops. Every overwrite is backed up to brain
                                 trash: `brain history claude-skills <name>`.
  brain scan-skills              rebuild the index (prints sources, dirs, ms).
  brain config set skill-roots ~/code,~/work   narrow the walk (harness dirs stay in).

NAMING RULE (remember)
  `brain remember <first-arg> ...` treats the first arg as the entry name ONLY
  if it is slug-like (lowercase letters, digits, - _). Otherwise everything is
  content and the name is auto-derived — free text is never silently split.

CONVENTIONS FOR AGENTS
  - When the user says \"remember X\", save it: `brain remember ...`.
  - Before asking the user for context, check the brain: `brain recall` / `brain search`.
  - Check the age shown on results — old entries may be stale; confirm before acting on them.
  - Update entries in place (same name) instead of adding near-duplicates; history keeps the old one.
  - Keep entries small and single-topic; many small entries beat one big one.
  - Fetch only what the task needs — do not bulk-load the whole store.
  - Exit code 1 + stderr message means not found / error; stdout is clean entry
    content on `get`, safe to inject into a prompt. --json for structured output."
    );
}

// ---------------------------------------------------------------- main

#[cfg(unix)]
fn reset_sigpipe() {
    // `brain ... | head` must not panic: restore default SIGPIPE (Rust ignores it at startup)
    extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
    }
    unsafe {
        signal(13, 0);
    }
}
#[cfg(not(unix))]
fn reset_sigpipe() {}

fn main() {
    reset_sigpipe();
    let raw: Vec<String> = env::args().skip(1).collect();
    let o = match parse_opts(&raw) {
        Ok(o) => o,
        Err(e) => die(&e),
    };
    if o.help {
        print_help();
        return;
    }
    if o.version {
        println!("brain {VERSION}");
        return;
    }
    if o.positionals.is_empty() {
        print_help();
        return;
    }
    match o.positionals[0].as_str() {
        "help" => print_help(),
        "usage" => print_usage(),
        "version" => println!("brain {VERSION}"),
        "init" => cmd_init(&o),
        "add" => cmd_add(&o),
        "get" => cmd_get(&o),
        "get-skill" | "skill" => cmd_get_skill(&o),
        "install-skill" | "skill-install" => cmd_install_skill(&o),
        "uninstall-skill" | "skill-uninstall" | "remove-skill" => cmd_uninstall_skill(&o),
        "find-skill" | "skill-find" | "where-skill" => cmd_find_skill(&o),
        "update-skill" | "skill-update" => cmd_update_skill(&o),
        "scan-skills" | "index-skills" | "skills-scan" => cmd_scan_skills(&o),
        "rm" | "remove" | "delete" => cmd_rm(&o),
        "history" | "versions" => cmd_history(&o),
        "restore" => cmd_restore(&o),
        "list" | "ls" => cmd_list(&o),
        "recent" => cmd_recent(&o),
        "search" | "query" | "q" => cmd_search(&o),
        "memory" => cmd_memory(&o),
        "remember" => cmd_remember(&o, 1),
        "recall" => cmd_recall(&o, 1),
        "path" => cmd_path(&o),
        "config" => cmd_config(&o),
        other => cmd_category(&o, other),
    }
}
